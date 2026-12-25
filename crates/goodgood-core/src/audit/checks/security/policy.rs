//! Items decided by machine-wide registry settings and one service.

use super::super::super::context::{Context, ServiceState};
use super::super::super::registry::{self, Read};
use super::super::super::{Fact, FactValue, Finding, Status};
use super::{flag, holds, number, undecided, verdict};

const LSA: &str = r"SYSTEM\CurrentControlSet\Control\Lsa";
const POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const SERVER_SERVICE: &str = r"SYSTEM\CurrentControlSet\Services\LanManServer\Parameters";
const NETLOGON: &str = r"SYSTEM\CurrentControlSet\Services\Netlogon\Parameters";
const TCPIP: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters";
const NETBT: &str = r"SYSTEM\CurrentControlSet\Services\NetBT\Parameters";

/// Some documented defaults differ between Windows Server and clients.
/// `None` when the product type could not be read.
fn server_windows() -> Option<bool> {
    match registry::text(
        r"SYSTEM\CurrentControlSet\Control\ProductOptions",
        "ProductType",
    ) {
        Read::Value(product) => Some(!product.eq_ignore_ascii_case("WinNT")),
        _ => None,
    }
}

/// A 0/1 policy whose default depends on the kind of Windows.
fn switch(
    id: &'static str,
    key: &'static str,
    read: Read<u32>,
    server: Option<bool>,
    default: impl FnOnce(bool) -> u32,
    good: impl FnOnce(u32) -> bool,
) -> Finding {
    let finding = match (&read, server) {
        (Read::Missing, None) => Finding::new(id, Status::Manual).because("defaultUnknown"),
        _ => {
            let default = default(server.unwrap_or(false));
            verdict(id, &[holds(&read, default, |value| good(*value))])
        }
    };
    number(finding, key, &read)
}

pub(super) fn remote_registry(context: &Context) -> Finding {
    judge_remote_registry(context.service("RemoteRegistry"))
}

fn judge_remote_registry(state: ServiceState) -> Finding {
    let (running, disabled) = match state {
        ServiceState::Running => (Some(true), Some(false)),
        ServiceState::Stopped { disabled } => (Some(false), Some(disabled)),
        ServiceState::Absent => (Some(false), None),
        ServiceState::Unreadable => (None, None),
    };
    let finding = verdict("W-44", &[running.map(|running| !running)]);
    let finding = flag(finding, "remoteRegistryRunning", running);
    flag(finding, "remoteRegistryDisabled", disabled)
}

pub(super) fn shutdown_without_logon() -> Finding {
    judge_shutdown(
        registry::number(POLICIES, "ShutdownWithoutLogon"),
        server_windows(),
    )
}

fn judge_shutdown(read: Read<u32>, server: Option<bool>) -> Finding {
    switch(
        "W-48",
        "shutdownWithoutLogon",
        read,
        server,
        |server| u32::from(!server),
        |value| value == 0,
    )
}

pub(super) fn crash_on_audit_fail() -> Finding {
    judge_crash_on_audit_fail(registry::number(LSA, "CrashOnAuditFail"))
}

fn judge_crash_on_audit_fail(read: Read<u32>) -> Finding {
    let finding = verdict("W-50", &[holds(&read, 0, |value| *value == 0)]);
    number(finding, "crashOnAuditFail", &read)
}

pub(super) fn anonymous_enumeration() -> Finding {
    judge_anonymous(
        registry::number(LSA, "RestrictAnonymous"),
        registry::number(LSA, "RestrictAnonymousSAM"),
    )
}

/// The criterion names the "SAM accounts and shares" policy; the guide's remedy
/// also turns on the SAM-only one, so that one being off is left to a person.
fn judge_anonymous(shares: Read<u32>, sam: Read<u32>) -> Finding {
    let on = |value: &u32| *value != 0;
    let restricted = holds(&shares, 0, on);
    let sam_restricted = holds(&sam, 1, on);
    let mut finding = verdict("W-51", &[restricted]);
    if finding.status == Status::Good {
        finding = match sam_restricted {
            Some(true) => finding,
            Some(false) => undecided(finding, "samEnumerationAllowed"),
            None => verdict("W-51", &[restricted, sam_restricted]),
        };
    }
    let finding = number(finding, "restrictAnonymous", &shares);
    number(finding, "restrictAnonymousSam", &sam)
}

pub(super) fn auto_logon(id: &'static str) -> Finding {
    judge_auto_logon(
        id,
        registry::number(WINLOGON, "AutoAdminLogon"),
        registry::present(WINLOGON, "DefaultPassword"),
    )
}

/// W-52 also asks to remove a stored password; PC-12 only asks about logon.
fn judge_auto_logon(id: &'static str, enabled: Read<u32>, password: Read<()>) -> Finding {
    let stored = match password {
        Read::Value(()) => Some(true),
        Read::Missing => Some(false),
        Read::Failed(_) => None,
    };
    let off = holds(&enabled, 0, |value| *value == 0);
    let finding = if id != "W-52" {
        verdict(id, &[off])
    } else {
        match (off, stored) {
            (Some(true), Some(true)) => {
                Finding::new(id, Status::Manual).because("defaultPasswordStored")
            }
            (Some(true), None) => verdict(id, &[off, None]),
            _ => verdict(id, &[off]),
        }
    };
    let finding = number(finding, "autoAdminLogon", &enabled);
    flag(finding, "defaultPasswordStored", stored)
}

pub(super) fn removable_media() -> Finding {
    judge_removable_media(registry::number(WINLOGON, "AllocateDASD"))
}

/// 0 is Administrators; 1 adds Power Users and 2 interactive users. Where
/// Windows Server keeps the setting is unconfirmed, so absence decides nothing.
fn judge_removable_media(read: Read<u32>) -> Finding {
    let finding = match read {
        Read::Value(0) => Finding::new("W-53", Status::Good),
        Read::Value(1 | 2) => Finding::new("W-53", Status::Vulnerable),
        Read::Value(_) => Finding::new("W-53", Status::Manual).because("unknownValue"),
        Read::Missing => Finding::new("W-53", Status::Manual).because("locationUnverified"),
        Read::Failed(_) => Finding::new("W-53", Status::Unreadable),
    };
    number(finding, "allocateDasd", &read)
}

struct Dos {
    syn_attack_protect: Read<u32>,
    dead_gateway_detect: Read<u32>,
    keep_alive_time: Read<u32>,
    no_name_release: Read<u32>,
    /// Where Windows documents the value; the guide names the TCP/IP key.
    no_name_release_netbt: Read<u32>,
}

pub(super) fn dos_defense() -> Finding {
    judge_dos(Dos {
        syn_attack_protect: registry::number(TCPIP, "SynAttackProtect"),
        dead_gateway_detect: registry::number(TCPIP, "EnableDeadGWDetect"),
        keep_alive_time: registry::number(TCPIP, "KeepAliveTime"),
        no_name_release: registry::number(TCPIP, "NoNameReleaseOnDemand"),
        no_name_release_netbt: registry::number(NETBT, "NoNameReleaseOnDemand"),
    })
}

/// The guide counts an unset value as vulnerable.
fn judge_dos(dos: Dos) -> Finding {
    let set = |read: &Read<u32>, good: fn(u32) -> bool| match read {
        Read::Value(value) => Some(good(*value)),
        Read::Missing => Some(false),
        Read::Failed(_) => None,
    };
    let names = [&dos.no_name_release, &dos.no_name_release_netbt];
    let no_release = if names.iter().any(|read| **read == Read::Value(1)) {
        Some(true)
    } else if names.iter().any(|read| matches!(read, Read::Failed(_))) {
        None
    } else {
        Some(false)
    };
    let finding = verdict(
        "W-54",
        &[
            set(&dos.syn_attack_protect, |value| value >= 1),
            set(&dos.dead_gateway_detect, |value| value == 0),
            // A shorter time is stricter than the guide's five minutes.
            set(&dos.keep_alive_time, |value| (1..=300_000).contains(&value)),
            no_release,
        ],
    )
    .because("mayHaveNoEffect");
    let finding = number(finding, "synAttackProtect", &dos.syn_attack_protect);
    let finding = number(finding, "enableDeadGwDetect", &dos.dead_gateway_detect);
    let finding = number(finding, "keepAliveTime", &dos.keep_alive_time);
    let finding = number(finding, "noNameReleaseOnDemand", &dos.no_name_release);
    number(
        finding,
        "noNameReleaseOnDemandNetBt",
        &dos.no_name_release_netbt,
    )
}

pub(super) fn printer_drivers() -> Finding {
    judge_printer_drivers(
        registry::number(
            r"SYSTEM\CurrentControlSet\Control\Print\Providers\LanMan Print Services\Servers",
            "AddPrinterDrivers",
        ),
        server_windows(),
    )
}

fn judge_printer_drivers(read: Read<u32>, server: Option<bool>) -> Finding {
    switch(
        "W-55",
        "addPrinterDrivers",
        read,
        server,
        u32::from,
        |value| value == 1,
    )
}

pub(super) fn smb_sessions() -> Finding {
    judge_smb(
        registry::number(SERVER_SERVICE, "EnableForcedLogOff"),
        registry::number(SERVER_SERVICE, "AutoDisconnect"),
    )
}

/// Both are on by default, with 15 minutes. "Never" is stored as all ones.
fn judge_smb(forced: Read<u32>, minutes: Read<u32>) -> Finding {
    let finding = verdict(
        "W-56",
        &[
            holds(&forced, 1, |value| *value != 0),
            holds(&minutes, 15, |value| *value <= 15),
        ],
    );
    let finding = number(finding, "forcedLogOff", &forced);
    number(finding, "autoDisconnectMinutes", &minutes)
}

pub(super) fn legal_notice() -> Finding {
    let lines = |path, name| registry::list(path, name);
    judge_legal_notice(
        [
            lines(POLICIES, "LegalNoticeCaption"),
            lines(WINLOGON, "LegalNoticeCaption"),
        ],
        [
            lines(POLICIES, "LegalNoticeText"),
            lines(WINLOGON, "LegalNoticeText"),
        ],
    )
}

/// Windows shows the policy's text, or Winlogon's when the policy has none.
fn written(places: &[Read<Vec<String>>]) -> Option<bool> {
    let text = |read: &Read<Vec<String>>| matches!(read, Read::Value(lines) if lines.iter().any(|line| !line.trim().is_empty()));
    if places.iter().any(text) {
        Some(true)
    } else if places.iter().any(|read| matches!(read, Read::Failed(_))) {
        None
    } else {
        Some(false)
    }
}

fn judge_legal_notice(caption: [Read<Vec<String>>; 2], body: [Read<Vec<String>>; 2]) -> Finding {
    let caption = written(&caption);
    let body = written(&body);
    let finding = verdict("W-57", &[caption, body]);
    let finding = flag(finding, "legalNoticeCaptionSet", caption);
    flag(finding, "legalNoticeTextSet", body)
}

pub(super) fn lan_manager(context: &Context) -> Finding {
    judge_lan_manager(
        registry::number(LSA, "LmCompatibilityLevel"),
        context.os.build,
    )
}

/// Level 3 sends NTLMv2 only; 4 and 5 also refuse older responses. Unset means
/// level 3 since Windows 7 (build 7600).
fn judge_lan_manager(read: Read<u32>, build: u32) -> Finding {
    let finding = match read {
        Read::Missing if build >= 7600 => {
            Finding::new("W-59", Status::Good).because("defaultValue")
        }
        Read::Missing => Finding::new("W-59", Status::Manual).because("defaultUnknown"),
        Read::Value(level) => verdict("W-59", &[Some(level >= 3)]),
        Read::Failed(_) => Finding::new("W-59", Status::Unreadable),
    };
    number(finding, "lmCompatibilityLevel", &read)
}

pub(super) fn secure_channel() -> Finding {
    judge_secure_channel(
        [
            "RequireSignOrSeal",
            "SealSecureChannel",
            "SignSecureChannel",
        ]
        .map(|name| registry::number(NETLOGON, name)),
    )
}

/// All three are on by default.
fn judge_secure_channel(values: [Read<u32>; 3]) -> Finding {
    let finding = verdict(
        "W-60",
        &values
            .each_ref()
            .map(|read| holds(read, 1, |value| *value != 0)),
    );
    [
        "requireSignOrSeal",
        "sealSecureChannel",
        "signSecureChannel",
    ]
    .into_iter()
    .zip(&values)
    .fold(finding, |finding, (key, read)| number(finding, key, read))
}

struct Assistance {
    /// Group policy, which overrides the system setting.
    solicited_policy: Read<u32>,
    solicited_setting: Read<u32>,
    /// Offering help uninvited is only ever set by policy.
    unsolicited_policy: Read<u32>,
}

pub(super) fn remote_assistance() -> Finding {
    let policy = r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services";
    judge_assistance(Assistance {
        solicited_policy: registry::number(policy, "fAllowToGetHelp"),
        solicited_setting: registry::number(
            r"SYSTEM\CurrentControlSet\Control\Remote Assistance",
            "fAllowToGetHelp",
        ),
        unsolicited_policy: registry::number(policy, "fAllowUnsolicited"),
    })
}

fn judge_assistance(assistance: Assistance) -> Finding {
    let solicited = match assistance.solicited_policy {
        Read::Missing => assistance.solicited_setting.clone(),
        ref policy => policy.clone(),
    };
    let unsolicited = holds(&assistance.unsolicited_policy, 0, |value| *value == 0);
    let finding = match solicited {
        // Neither place says, and the default differs between editions.
        Read::Missing if unsolicited == Some(true) => {
            Finding::new("PC-18", Status::Manual).because("defaultUnknown")
        }
        Read::Missing => verdict("PC-18", &[unsolicited]),
        Read::Value(value) => verdict("PC-18", &[Some(value == 0), unsolicited]),
        Read::Failed(_) => verdict("PC-18", &[None, unsolicited]),
    };
    let finding = match solicited {
        Read::Value(value) => finding.fact(Fact::new(
            "solicitedAssistanceAllowed",
            FactValue::Flag(value != 0),
        )),
        _ => finding,
    };
    flag(
        finding,
        "unsolicitedAssistanceAllowed",
        unsolicited.map(|off| !off),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNREAD: Read<u32> = Read::Failed(5);

    fn value(value: u32) -> Read<u32> {
        Read::Value(value)
    }

    #[test]
    fn w44_needs_a_stopped_service() {
        let status = |state| judge_remote_registry(state).status;
        assert_eq!(status(ServiceState::Running), Status::Vulnerable);
        assert_eq!(
            status(ServiceState::Stopped { disabled: false }),
            Status::Good
        );
        assert_eq!(status(ServiceState::Absent), Status::Good);
        assert_eq!(status(ServiceState::Unreadable), Status::Unreadable);
    }

    #[test]
    fn w48_and_w55_defaults_follow_the_kind_of_windows() {
        let shutdown = |read, server| judge_shutdown(read, server).status;
        assert_eq!(shutdown(value(0), Some(false)), Status::Good);
        assert_eq!(shutdown(value(1), Some(true)), Status::Vulnerable);
        assert_eq!(shutdown(Read::Missing, Some(true)), Status::Good);
        assert_eq!(shutdown(Read::Missing, Some(false)), Status::Vulnerable);
        assert_eq!(shutdown(Read::Missing, None), Status::Manual);
        assert_eq!(shutdown(UNREAD, Some(true)), Status::Unreadable);
        let printer = |read, server| judge_printer_drivers(read, server).status;
        assert_eq!(printer(value(1), Some(false)), Status::Good);
        assert_eq!(printer(value(0), Some(true)), Status::Vulnerable);
        assert_eq!(printer(Read::Missing, Some(true)), Status::Good);
        assert_eq!(printer(Read::Missing, Some(false)), Status::Vulnerable);
    }

    #[test]
    fn w50_is_off_unless_set() {
        let status = |read| judge_crash_on_audit_fail(read).status;
        assert_eq!(status(Read::Missing), Status::Good);
        assert_eq!(status(value(0)), Status::Good);
        assert_eq!(status(value(1)), Status::Vulnerable);
        assert_eq!(status(value(2)), Status::Vulnerable);
        assert_eq!(status(UNREAD), Status::Unreadable);
    }

    #[test]
    fn w51_leaves_the_sam_only_policy_to_a_person() {
        let status = |shares, sam| judge_anonymous(shares, sam).status;
        assert_eq!(status(value(1), value(1)), Status::Good);
        assert_eq!(status(value(1), Read::Missing), Status::Good);
        assert_eq!(status(Read::Missing, value(1)), Status::Vulnerable);
        assert_eq!(status(value(0), value(0)), Status::Vulnerable);
        assert_eq!(status(value(1), value(0)), Status::Manual);
        assert_eq!(status(value(1), UNREAD), Status::Unreadable);
        assert_eq!(status(UNREAD, value(1)), Status::Unreadable);
    }

    #[test]
    fn auto_logon_and_a_stored_password() {
        let status = |id, enabled, password| judge_auto_logon(id, enabled, password).status;
        for id in ["W-52", "PC-12"] {
            assert_eq!(status(id, Read::Missing, Read::Missing), Status::Good);
            assert_eq!(status(id, value(0), Read::Missing), Status::Good);
            assert_eq!(status(id, value(1), Read::Value(())), Status::Vulnerable);
            assert_eq!(status(id, UNREAD, Read::Missing), Status::Unreadable);
        }
        assert_eq!(status("W-52", value(0), Read::Value(())), Status::Manual);
        assert_eq!(status("PC-12", value(0), Read::Value(())), Status::Good);
        assert_eq!(
            status("W-52", value(0), Read::Failed(5)),
            Status::Unreadable
        );
    }

    #[test]
    fn w53_decides_only_from_a_present_value() {
        let status = |read| judge_removable_media(read).status;
        assert_eq!(status(value(0)), Status::Good);
        assert_eq!(status(value(1)), Status::Vulnerable);
        assert_eq!(status(value(2)), Status::Vulnerable);
        assert_eq!(status(value(3)), Status::Manual);
        assert_eq!(status(Read::Missing), Status::Manual);
        assert_eq!(status(UNREAD), Status::Unreadable);
    }

    #[test]
    fn w54_boundaries() {
        let dos = || Dos {
            syn_attack_protect: value(1),
            dead_gateway_detect: value(0),
            keep_alive_time: value(300_000),
            no_name_release: value(1),
            no_name_release_netbt: Read::Missing,
        };
        assert_eq!(judge_dos(dos()).status, Status::Good);
        let cases = [
            Dos {
                syn_attack_protect: value(0),
                ..dos()
            },
            Dos {
                dead_gateway_detect: value(1),
                ..dos()
            },
            Dos {
                keep_alive_time: value(300_001),
                ..dos()
            },
            Dos {
                keep_alive_time: value(0),
                ..dos()
            },
            Dos {
                syn_attack_protect: Read::Missing,
                ..dos()
            },
            Dos {
                no_name_release: value(0),
                ..dos()
            },
        ];
        for case in cases {
            assert_eq!(judge_dos(case).status, Status::Vulnerable);
        }
        let netbt = Dos {
            no_name_release: Read::Missing,
            no_name_release_netbt: value(1),
            ..dos()
        };
        assert_eq!(judge_dos(netbt).status, Status::Good);
        let unread = Dos {
            keep_alive_time: UNREAD,
            ..dos()
        };
        assert_eq!(judge_dos(unread).status, Status::Unreadable);
    }

    #[test]
    fn w56_needs_logoff_and_at_most_fifteen_minutes() {
        let status = |forced, minutes| judge_smb(forced, minutes).status;
        assert_eq!(status(Read::Missing, Read::Missing), Status::Good);
        assert_eq!(status(value(1), value(15)), Status::Good);
        assert_eq!(status(value(1), value(16)), Status::Vulnerable);
        assert_eq!(status(value(1), value(u32::MAX)), Status::Vulnerable);
        assert_eq!(status(value(0), value(15)), Status::Vulnerable);
        assert_eq!(status(UNREAD, value(15)), Status::Unreadable);
    }

    #[test]
    fn w57_needs_a_caption_and_a_text_from_either_place() {
        let text = |text: &str| Read::Value(vec![text.to_owned()]);
        let status = |caption, body| judge_legal_notice(caption, body).status;
        let missing = || [Read::Missing, Read::Missing];
        assert_eq!(
            status([text("a"), Read::Missing], [Read::Missing, text("b")]),
            Status::Good
        );
        assert_eq!(
            status([text("a"), Read::Missing], missing()),
            Status::Vulnerable
        );
        assert_eq!(
            status([text(" "), Read::Missing], [text("b"), Read::Missing]),
            Status::Vulnerable
        );
        assert_eq!(
            status([Read::Failed(5), Read::Missing], [text("b"), Read::Missing]),
            Status::Unreadable
        );
    }

    #[test]
    fn w59_needs_level_three_or_more() {
        let status = |read, build| judge_lan_manager(read, build).status;
        assert_eq!(status(value(3), 26100), Status::Good);
        assert_eq!(status(value(5), 26100), Status::Good);
        assert_eq!(status(value(2), 26100), Status::Vulnerable);
        assert_eq!(status(value(0), 26100), Status::Vulnerable);
        assert_eq!(status(Read::Missing, 7600), Status::Good);
        assert_eq!(status(Read::Missing, 0), Status::Manual);
        assert_eq!(status(UNREAD, 26100), Status::Unreadable);
    }

    #[test]
    fn w60_needs_all_three() {
        let status = |values| judge_secure_channel(values).status;
        assert_eq!(status([value(1), Read::Missing, value(1)]), Status::Good);
        assert_eq!(status([value(1), value(1), value(0)]), Status::Vulnerable);
        assert_eq!(status([value(1), UNREAD, value(1)]), Status::Unreadable);
        assert_eq!(status([value(0), UNREAD, value(1)]), Status::Vulnerable);
    }

    #[test]
    fn pc18_needs_both_kinds_of_assistance_off() {
        let status = |solicited_policy, solicited_setting, unsolicited_policy| {
            judge_assistance(Assistance {
                solicited_policy,
                solicited_setting,
                unsolicited_policy,
            })
            .status
        };
        assert_eq!(status(Read::Missing, value(0), Read::Missing), Status::Good);
        assert_eq!(status(value(0), value(1), value(0)), Status::Good);
        assert_eq!(
            status(Read::Missing, value(1), value(0)),
            Status::Vulnerable
        );
        assert_eq!(status(value(1), value(0), value(0)), Status::Vulnerable);
        assert_eq!(status(value(0), value(0), value(1)), Status::Vulnerable);
        assert_eq!(
            status(Read::Missing, Read::Missing, value(0)),
            Status::Manual
        );
        assert_eq!(status(UNREAD, value(0), value(0)), Status::Unreadable);
    }
}
