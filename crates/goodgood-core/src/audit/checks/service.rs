//! W-15 to W-37 except the server roles, and PC-04 to PC-09: services, shares and remote access.

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GAA_FLAG_SKIP_UNICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, GetAce, GetSecurityDescriptorDacl, IsWellKnownSid,
    PSECURITY_DESCRIPTOR, PSID, WinAnonymousSid, WinWorldSid,
};
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
    NetShareEnum, QueryDosDeviceW, SHARE_INFO_1, SHARE_INFO_502, STYPE_DISKTREE, STYPE_MASK,
    STYPE_SPECIAL,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TASK_ENUM_HIDDEN, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, PCWSTR, PWSTR};

use super::super::context::{Context, ServiceState};
use super::super::registry::{self, Read};
use super::super::{Fact, FactValue, Finding, Status};
use crate::util::{AlignedBuf, from_wide, wide};

pub(super) fn server(context: &Context) -> Vec<Finding> {
    let shares = shares();
    let server_off = service_off(context.service("LanmanServer"));
    let rdp = read_rdp(context);
    vec![
        judge_key_protection(
            context.os.build,
            registry::number(
                r"SOFTWARE\Policies\Microsoft\Cryptography",
                "ForceKeyProtection",
            ),
        ),
        judge_everyone_shares(&shares, server_off),
        judge_default_shares(
            &shares,
            registry::number(LANMAN_PARAMETERS, "AutoShareServer"),
        ),
        judge_unnecessary_services("W-18", &service_states(context)),
        judge_netbios(netbios_adapters()),
        judge_rds(context.os.build),
        judge_build(
            context.os.build,
            context.os.revision,
            last_cumulative_update(),
        ),
        judge_encryption(rdp, read_encryption_level()),
        judge_data_sources(data_sources()),
        judge_idle_timeout(rdp, &read_timeout()),
        judge_tasks(scheduled_tasks(), context.elevated),
    ]
}

pub(super) fn pc(context: &Context) -> Vec<Finding> {
    let shares = shares();
    let server_off = service_off(context.service("LanmanServer"));
    vec![
        judge_pc_shares(
            &shares,
            server_off,
            registry::number(LANMAN_PARAMETERS, "AutoShareWks"),
        ),
        judge_unnecessary_services("PC-05", &service_states(context)),
        judge_messengers(installed_messengers(), messenger_blocked()),
        judge_volumes(&fixed_volumes()),
        judge_boot_entries(
            registry::list(BOOT_DISPLAY_ORDER, "Element"),
            context.elevated,
        ),
        judge_browser_cache(&read_browser_cache()),
    ]
}

fn count(key: &'static str, value: usize) -> Fact {
    Fact::new(key, FactValue::Number(value as i64))
}

fn flag(key: &'static str, value: bool) -> Fact {
    Fact::new(key, FactValue::Flag(value))
}

fn hidden_list(key: &'static str, values: Vec<String>) -> Fact {
    Fact::sensitive(key, FactValue::List(values))
}

/// A registry number as evidence; a failed read leaves no fact.
fn setting(finding: Finding, key: &'static str, read: &Read<u32>) -> Finding {
    match read {
        Read::Value(value) => finding.fact(Fact::new(key, FactValue::Number(i64::from(*value)))),
        Read::Missing => finding.fact(Fact::new(key, FactValue::Missing)),
        Read::Failed(_) => finding,
    }
}

pub(super) fn service_off(state: ServiceState) -> bool {
    matches!(
        state,
        ServiceState::Absent | ServiceState::Stopped { disabled: true }
    )
}

// ----- W-15: strong protection for user keys -----

fn judge_key_protection(build: u32, value: Read<u32>) -> Finding {
    // The guide targets Windows Server 2016 (build 14393) and later.
    if build != 0 && build < 14393 {
        return Finding::new("W-15", Status::NotApplicable).because("notTargetOs");
    }
    // 2 asks for the password every time; not defined means no prompt.
    let status = match value {
        Read::Value(2) => Status::Good,
        Read::Value(_) | Read::Missing => Status::Vulnerable,
        Read::Failed(_) => {
            return Finding::new("W-15", Status::Unreadable).because("registryUnreadable");
        }
    };
    setting(Finding::new("W-15", status), "keyProtection", &value)
}

// ----- W-16, W-17, PC-04: shares -----

const LANMAN_PARAMETERS: &str = r"SYSTEM\CurrentControlSet\Services\LanmanServer\Parameters";
const MAX_SHARES: usize = 1000;
const NERR_SERVER_NOT_STARTED: u32 = 2114;

/// Whom a DACL lets in, as far as these checks care.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Grants {
    pub everyone: bool,
    pub anonymous: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Permissions {
    Known(Grants),
    /// The share carries no descriptor of its own.
    Unspecified,
    /// Only the names could be listed.
    NotRead,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Share {
    pub name: String,
    pub kind: u32,
    pub permissions: Permissions,
}

impl Share {
    /// A share somebody made, as opposed to the administrative ones and IPC$.
    pub fn general(&self) -> bool {
        self.kind & STYPE_MASK.0 == STYPE_DISKTREE.0 && self.kind & STYPE_SPECIAL.0 == 0
    }

    /// C$, D$, ... and ADMIN$.
    fn administrative(&self) -> bool {
        let drive = self.name.len() == 2
            && self.name.ends_with('$')
            && self.name.starts_with(|c: char| c.is_ascii_alphabetic());
        self.kind & STYPE_SPECIAL.0 != 0 && (drive || self.name.eq_ignore_ascii_case("ADMIN$"))
    }

    /// Created by Windows itself for printing or a domain controller.
    fn windows_made(&self) -> bool {
        ["print$", "SYSVOL", "NETLOGON"]
            .iter()
            .any(|name| self.name.eq_ignore_ascii_case(name))
    }

    fn open_to_everyone(&self) -> bool {
        matches!(self.permissions, Permissions::Known(grants) if grants.everyone)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Shares {
    Read {
        shares: Vec<Share>,
        truncated: bool,
    },
    /// The Server service is not running, so nothing is shared now.
    NotServed,
    Failed,
}

/// Share permissions need level 502; without the right only names are listed.
pub(super) fn shares() -> Shares {
    match enumerate(502) {
        Shares::Failed => enumerate(1),
        read => read,
    }
}

fn enumerate(level: u32) -> Shares {
    let mut shares = Vec::new();
    let mut resume = 0u32;
    loop {
        let mut buffer = std::ptr::null_mut::<u8>();
        let (mut read, mut total) = (0u32, 0u32);
        // u32::MAX is MAX_PREFERRED_LENGTH.
        let code = unsafe {
            NetShareEnum(
                PCWSTR::null(),
                level,
                &mut buffer,
                u32::MAX,
                &mut read,
                &mut total,
                Some(&mut resume),
            )
        };
        let more = code == ERROR_MORE_DATA.0;
        if (code == 0 || more) && !buffer.is_null() {
            for index in 0..read as usize {
                // SAFETY: the buffer holds `read` entries of the requested level.
                shares.push(unsafe {
                    if level == 502 {
                        share_502(&*buffer.cast::<SHARE_INFO_502>().add(index))
                    } else {
                        share_1(&*buffer.cast::<SHARE_INFO_1>().add(index))
                    }
                });
            }
        }
        if !buffer.is_null() {
            unsafe {
                NetApiBufferFree(Some(buffer.cast()));
            }
        }
        if code == NERR_SERVER_NOT_STARTED {
            return Shares::NotServed;
        }
        if code != 0 && !more {
            return Shares::Failed;
        }
        if !more || read == 0 || shares.len() >= MAX_SHARES {
            return Shares::Read {
                shares,
                truncated: more,
            };
        }
    }
}

unsafe fn text(pointer: PWSTR) -> String {
    if pointer.is_null() {
        return String::new();
    }
    String::from_utf16_lossy(unsafe { pointer.as_wide() })
}

// Neither conversion copies the share password field.
unsafe fn share_502(info: &SHARE_INFO_502) -> Share {
    let descriptor = info.shi502_security_descriptor;
    Share {
        name: unsafe { text(info.shi502_netname) },
        kind: info.shi502_type.0,
        permissions: if descriptor.0.is_null() {
            Permissions::Unspecified
        } else {
            unsafe { grants(descriptor) }.map_or(Permissions::NotRead, Permissions::Known)
        },
    }
}

unsafe fn share_1(info: &SHARE_INFO_1) -> Share {
    Share {
        name: unsafe { text(info.shi1_netname) },
        kind: info.shi1_type.0,
        permissions: Permissions::NotRead,
    }
}

/// Reads the allow entries of a descriptor's DACL. A missing DACL lets
/// everyone in.
///
/// # Safety
/// `descriptor` must point to a valid security descriptor.
pub(super) unsafe fn grants(descriptor: PSECURITY_DESCRIPTOR) -> Option<Grants> {
    let mut present = windows::core::BOOL::default();
    let mut defaulted = windows::core::BOOL::default();
    let mut dacl = std::ptr::null_mut::<ACL>();
    unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
        .ok()?;
    if !present.as_bool() || dacl.is_null() {
        return Some(Grants {
            everyone: true,
            anonymous: false,
        });
    }
    let mut grants = Grants::default();
    for index in 0..u32::from(unsafe { (*dacl).AceCount }) {
        let mut entry = std::ptr::null_mut();
        unsafe { GetAce(dacl, index, &mut entry) }.ok()?;
        let header = unsafe { &*entry.cast::<ACE_HEADER>() };
        // ACCESS_ALLOWED_ACE_TYPE and its callback form share a layout.
        if header.AceType != 0 && header.AceType != 9 {
            continue;
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        if unsafe { (*entry).Mask } == 0 {
            continue;
        }
        let sid = PSID(unsafe { std::ptr::addr_of_mut!((*entry).SidStart) }.cast());
        grants.everyone |= unsafe { IsWellKnownSid(sid, WinWorldSid) }.as_bool();
        grants.anonymous |= unsafe { IsWellKnownSid(sid, WinAnonymousSid) }.as_bool();
    }
    Some(grants)
}

fn names<'a>(shares: impl Iterator<Item = &'a Share>) -> Vec<String> {
    shares.map(|share| share.name.clone()).collect()
}

/// No share is served now; a stopped but startable service may bring them back.
fn not_served(id: &'static str, server_off: bool) -> Finding {
    if server_off {
        Finding::new(id, Status::Good).because("serverServiceOff")
    } else {
        Finding::new(id, Status::Manual).because("serverServiceStopped")
    }
}

fn judge_everyone_shares(shares: &Shares, server_off: bool) -> Finding {
    let (list, truncated) = match shares {
        Shares::Read { shares, truncated } => (shares, *truncated),
        Shares::NotServed => return not_served("W-16", server_off),
        Shares::Failed => {
            return Finding::new("W-16", Status::Unreadable).because("sharesUnreadable");
        }
    };
    let general: Vec<&Share> = list.iter().filter(|share| share.general()).collect();
    let everyone = names(
        general
            .iter()
            .copied()
            .filter(|share| share.open_to_everyone() && !share.windows_made()),
    );
    let unread = general
        .iter()
        .filter(|share| share.permissions == Permissions::NotRead)
        .count();
    let review = general.iter().any(|share| {
        share.permissions == Permissions::Unspecified
            || (share.open_to_everyone() && share.windows_made())
    });
    let partial = truncated || unread > 0;
    let finding = if !everyone.is_empty() {
        Finding::new("W-16", Status::Vulnerable)
    } else if partial {
        Finding::new("W-16", Status::Unreadable).because("sharePermissionsUnreadable")
    } else if review {
        Finding::new("W-16", Status::Manual).because("sharePermissionNeedsReview")
    } else {
        Finding::new("W-16", Status::Good)
    };
    let finding = finding
        .fact(count("generalShares", general.len()))
        .fact(count("uncheckedShares", unread))
        .fact(hidden_list("everyoneShares", everyone));
    if partial { finding.partial() } else { finding }
}

fn judge_default_shares(shares: &Shares, auto_share: Read<u32>) -> Finding {
    let (defaults, listed, truncated) = match shares {
        Shares::Read { shares, truncated } => (
            names(shares.iter().filter(|share| share.administrative())),
            true,
            *truncated,
        ),
        Shares::NotServed => (Vec::new(), true, false),
        Shares::Failed => (Vec::new(), false, false),
    };
    // Windows creates the administrative shares unless the value says 0.
    let enabled = auto_share.clone().or_default(1).map(|value| value != 0);
    let partial = !listed || truncated || enabled.is_err();
    let finding = if !defaults.is_empty() {
        Finding::new("W-17", Status::Vulnerable).because("defaultSharePresent")
    } else if enabled == Ok(true) {
        Finding::new("W-17", Status::Vulnerable).because("autoShareEnabled")
    } else if !listed {
        Finding::new("W-17", Status::Unreadable).because("sharesUnreadable")
    } else if partial {
        Finding::new("W-17", Status::Unreadable).because("registryUnreadable")
    } else {
        Finding::new("W-17", Status::Good)
    };
    let finding = setting(finding, "autoShareServer", &auto_share)
        .fact(hidden_list("defaultShares", defaults));
    if partial { finding.partial() } else { finding }
}

fn judge_pc_shares(shares: &Shares, server_off: bool, auto_share: Read<u32>) -> Finding {
    let (list, listed, truncated) = match shares {
        Shares::Read { shares, truncated } => (shares.as_slice(), true, *truncated),
        Shares::NotServed => (&[][..], true, false),
        Shares::Failed => (&[][..], false, false),
    };
    let defaults = names(list.iter().filter(|share| share.administrative()));
    let general: Vec<&Share> = list.iter().filter(|share| share.general()).collect();
    let everyone = names(
        general
            .iter()
            .copied()
            .filter(|share| share.open_to_everyone() && !share.windows_made()),
    );
    let enabled = auto_share.clone().or_default(1).map(|value| value != 0);
    let unread = general
        .iter()
        .any(|share| share.permissions == Permissions::NotRead);
    let partial = !listed || truncated || enabled.is_err() || unread;
    let finding = if !defaults.is_empty() {
        Finding::new("PC-04", Status::Vulnerable).because("defaultSharePresent")
    } else if !everyone.is_empty() {
        Finding::new("PC-04", Status::Vulnerable).because("everyoneShare")
    } else if enabled == Ok(true) {
        Finding::new("PC-04", Status::Vulnerable).because("autoShareEnabled")
    } else if !listed {
        Finding::new("PC-04", Status::Unreadable).because("sharesUnreadable")
    } else if partial {
        Finding::new("PC-04", Status::Unreadable).because("sharePermissionsUnreadable")
    } else if !general.is_empty() {
        // Whether a share is needed and asks for a password is for a person.
        Finding::new("PC-04", Status::Manual).because("sharesNeedReview")
    } else if *shares == Shares::NotServed {
        not_served("PC-04", server_off)
    } else {
        Finding::new("PC-04", Status::Good)
    };
    let finding = setting(finding, "autoShareWks", &auto_share)
        .fact(count("generalShares", general.len()))
        .fact(hidden_list("defaultShares", defaults))
        .fact(hidden_list("everyoneShares", everyone));
    if partial { finding.partial() } else { finding }
}

// ----- W-18, PC-05: unnecessary services -----

/// Listed by the guide without a condition.
const UNNECESSARY: &[&str] = &[
    "Alerter",
    "Browser",
    "ClipSrv",
    "ERSvc",
    "ImapiService",
    "Irmon",
    "Messenger",
    "mnmsrvc",
    "RemoteRegistry",
    "simptcp",
    "upnphost",
    "WerSvc",
    "WmdmPmSN",
    "WZCSVC",
];

/// Listed, but stopping them can break the machine or depends on its use.
const CONDITIONAL: &[&str] = &[
    "CryptSvc", "Dhcp", "Dnscache", // Multimedia keys stop working without it.
    "hidserv", "Spooler", "TrkSvr", "TrkWks", "wuauserv",
];

fn service_states(context: &Context) -> Vec<(&'static str, ServiceState)> {
    UNNECESSARY
        .iter()
        .chain(CONDITIONAL)
        .map(|name| (*name, context.service(name)))
        .collect()
}

fn judge_unnecessary_services(id: &'static str, states: &[(&str, ServiceState)]) -> Finding {
    if states
        .iter()
        .any(|(_, state)| *state == ServiceState::Unreadable)
    {
        return Finding::new(id, Status::Unreadable).because("servicesUnreadable");
    }
    let running = |list: &[&str]| -> Vec<String> {
        states
            .iter()
            .filter(|(name, state)| *state == ServiceState::Running && list.contains(name))
            .map(|(name, _)| (*name).to_string())
            .collect()
    };
    let unnecessary = running(UNNECESSARY);
    let conditional = running(CONDITIONAL);
    let finding = if !unnecessary.is_empty() {
        Finding::new(id, Status::Vulnerable)
    } else if !conditional.is_empty() {
        Finding::new(id, Status::Manual).because("servicesNeedReview")
    } else {
        Finding::new(id, Status::Good)
    };
    finding
        .fact(Fact::new(
            "runningUnnecessaryServices",
            FactValue::List(unnecessary),
        ))
        .fact(Fact::new(
            "runningReviewServices",
            FactValue::List(conditional),
        ))
}

// ----- W-20: NetBIOS over TCP/IP -----

const NETBT_INTERFACES: &str = r"SYSTEM\CurrentControlSet\Services\NetBT\Parameters\Interfaces";
const TCPIP_INTERFACES: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Netbios {
    Enabled,
    Disabled,
    Unknown,
}

struct Adapter {
    name: String,
    netbios: Netbios,
}

/// `NetbiosOptions` 0 follows DHCP, and NetBIOS stays on unless the server
/// turns it off.
fn netbios_state(option: Read<u32>, dhcp: Read<u32>, dhcp_option: Read<u32>) -> Netbios {
    match option {
        Read::Value(1) => Netbios::Enabled,
        Read::Value(2) => Netbios::Disabled,
        Read::Value(0) | Read::Missing => match dhcp {
            Read::Value(0) | Read::Missing => Netbios::Enabled,
            Read::Value(_) => match dhcp_option {
                Read::Value(2) => Netbios::Disabled,
                Read::Value(_) | Read::Missing => Netbios::Enabled,
                Read::Failed(_) => Netbios::Unknown,
            },
            Read::Failed(_) => Netbios::Unknown,
        },
        Read::Value(_) | Read::Failed(_) => Netbios::Unknown,
    }
}

/// (GUID, friendly name) of the adapters that carry IPv4.
fn adapters() -> Option<Vec<(String, String)>> {
    let flags = GAA_FLAG_SKIP_UNICAST
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 32 * 1024u32;
    for _ in 0..4 {
        let mut buffer = AlignedBuf::with_capacity(size as usize);
        let head = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let code = unsafe {
            GetAdaptersAddresses(u32::from(AF_INET.0), flags, None, Some(head), &mut size)
        };
        match code {
            0 => {}
            // ERROR_BUFFER_OVERFLOW
            111 => continue,
            // ERROR_NO_DATA
            232 => return Some(Vec::new()),
            _ => return None,
        }
        let mut list = Vec::new();
        let mut next = head.cast_const();
        while !next.is_null() && list.len() < 256 {
            // SAFETY: the list lives in `buffer`.
            let adapter = unsafe { &*next };
            next = adapter.Next;
            // Loopback and tunnel adapters.
            if adapter.IfType == 24 || adapter.IfType == 131 || adapter.AdapterName.is_null() {
                continue;
            }
            let guid = unsafe { adapter.AdapterName.to_string() }.ok()?;
            list.push((guid, unsafe { text(adapter.FriendlyName) }));
        }
        return Some(list);
    }
    None
}

fn netbios_adapters() -> Option<Vec<Adapter>> {
    let bound = match registry::subkeys(NETBT_INTERFACES) {
        Read::Value(keys) => keys,
        Read::Missing => Vec::new(),
        Read::Failed(_) => return None,
    };
    Some(
        adapters()?
            .into_iter()
            .map(|(guid, name)| {
                // No NetBT key means NetBIOS is not bound to the adapter.
                let key = format!("Tcpip_{guid}");
                let netbios = if bound.iter().any(|known| known.eq_ignore_ascii_case(&key)) {
                    let netbt = format!(r"{NETBT_INTERFACES}\{key}");
                    netbios_state(
                        registry::number(&netbt, "NetbiosOptions"),
                        registry::number(&format!(r"{TCPIP_INTERFACES}\{guid}"), "EnableDHCP"),
                        registry::number(&netbt, "DhcpNetbiosOptions"),
                    )
                } else {
                    Netbios::Disabled
                };
                Adapter { name, netbios }
            })
            .collect(),
    )
}

fn judge_netbios(adapters: Option<Vec<Adapter>>) -> Finding {
    let Some(adapters) = adapters else {
        return Finding::new("W-20", Status::Unreadable).because("adaptersUnreadable");
    };
    if adapters.is_empty() {
        return Finding::new("W-20", Status::Manual).because("noNetworkAdapter");
    }
    let enabled: Vec<String> = adapters
        .iter()
        .filter(|adapter| adapter.netbios == Netbios::Enabled)
        .map(|adapter| adapter.name.clone())
        .collect();
    let unknown = adapters
        .iter()
        .any(|adapter| adapter.netbios == Netbios::Unknown);
    let finding = if !enabled.is_empty() {
        Finding::new("W-20", Status::Vulnerable)
    } else if unknown {
        Finding::new("W-20", Status::Unreadable).because("registryUnreadable")
    } else {
        Finding::new("W-20", Status::Good)
    };
    let finding = finding
        .fact(count("netbiosAdapters", adapters.len()))
        .fact(count("netbiosEnabled", enabled.len()))
        .fact(hidden_list("netbiosEnabledAdapters", enabled));
    if unknown { finding.partial() } else { finding }
}

// ----- W-26, W-27: OS level -----

fn judge_rds(build: u32) -> Finding {
    // Windows Server 2008 is build 6001; the guide calls it and later good.
    let finding = match build {
        0 => return Finding::new("W-26", Status::Unreadable).because("registryUnreadable"),
        1..6001 => Finding::new("W-26", Status::Manual).because("notTargetOs"),
        _ => Finding::new("W-26", Status::Good).because("fixedSinceServer2008"),
    };
    finding.fact(count("osBuild", build as usize))
}

fn judge_build(build: u32, revision: u32, updated: Read<String>) -> Finding {
    if build == 0 {
        return Finding::new("W-27", Status::Unreadable).because("registryUnreadable");
    }
    // Nothing is looked up online, so "latest" is for a person to decide.
    let finding = Finding::new("W-27", Status::Manual)
        .because("patchLevelNeedsReview")
        .fact(Fact::new(
            "osBuild",
            FactValue::Text(format!("{build}.{revision}")),
        ));
    match updated {
        Read::Value(date) => finding.fact(Fact::new("lastUpdateInstalled", FactValue::Text(date))),
        Read::Missing => finding.fact(Fact::new("lastUpdateInstalled", FactValue::Missing)),
        Read::Failed(_) => finding.partial(),
    }
}

const PACKAGES: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages";

/// The day the newest cumulative update was installed.
fn last_cumulative_update() -> Read<String> {
    let keys = match registry::subkeys(PACKAGES) {
        Read::Value(keys) => keys,
        Read::Missing => return Read::Missing,
        Read::Failed(code) => return Read::Failed(code),
    };
    let newest = keys
        .iter()
        .filter(|key| key.starts_with("Package_for_RollupFix"))
        .take(200)
        .filter_map(|key| {
            let path = format!(r"{PACKAGES}\{key}");
            let part = |name| match registry::number(&path, name) {
                Read::Value(value) => Some(u64::from(value)),
                _ => None,
            };
            Some(part("InstallTimeHigh")? << 32 | part("InstallTimeLow")?)
        })
        .max();
    newest.and_then(date).map_or(Read::Missing, Read::Value)
}

/// UTC date of a FILETIME after 1970.
fn date(ticks: u64) -> Option<String> {
    let days = (ticks / 864_000_000_000).checked_sub(134_774)?;
    // Howard Hinnant's civil_from_days.
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

// ----- W-28, W-36: Remote Desktop -----

const TS_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services";
const TS_SERVER: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server";
const RDP_TCP: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rdp {
    On,
    Off,
    Unknown,
}

/// The policy value wins over the local one; no value denies connections.
fn rdp_state(policy: Read<u32>, local: Read<u32>, service: ServiceState) -> Rdp {
    if service_off(service) {
        return Rdp::Off;
    }
    let denied = match policy {
        Read::Value(value) => Ok(value),
        Read::Missing => local.or_default(1),
        Read::Failed(code) => Err(code),
    };
    match denied {
        Ok(0) => Rdp::On,
        Ok(_) => Rdp::Off,
        Err(_) => Rdp::Unknown,
    }
}

fn read_rdp(context: &Context) -> Rdp {
    rdp_state(
        registry::number(TS_POLICY, "fDenyTSConnections"),
        registry::number(TS_SERVER, "fDenyTSConnections"),
        context.service("TermService"),
    )
}

fn read_encryption_level() -> Result<u32, u32> {
    match registry::number(TS_POLICY, "MinEncryptionLevel") {
        Read::Value(level) => Ok(level),
        // 2, client compatible, is what RDP-Tcp ships with.
        Read::Missing => registry::number(RDP_TCP, "MinEncryptionLevel").or_default(2),
        Read::Failed(code) => Err(code),
    }
}

fn judge_encryption(rdp: Rdp, level: Result<u32, u32>) -> Finding {
    let finding = match (level, rdp) {
        (Ok(2..), _) => Finding::new("W-28", Status::Good),
        (_, Rdp::Off) => Finding::new("W-28", Status::Good).because("remoteDesktopOff"),
        (Ok(_), Rdp::On) => Finding::new("W-28", Status::Vulnerable),
        _ => Finding::new("W-28", Status::Unreadable).because("registryUnreadable"),
    };
    let finding = match level {
        Ok(level) => finding.fact(count("encryptionLevel", level as usize)),
        Err(_) => finding,
    };
    match rdp {
        Rdp::Unknown => finding,
        known => finding.fact(flag("remoteDesktop", known == Rdp::On)),
    }
}

struct Timeout {
    policy: Read<u32>,
    inherit: Read<u32>,
    local: Read<u32>,
}

fn read_timeout() -> Timeout {
    Timeout {
        policy: registry::number(TS_POLICY, "MaxIdleTime"),
        inherit: registry::number(RDP_TCP, "fInheritMaxIdleTime"),
        local: registry::number(RDP_TCP, "MaxIdleTime"),
    }
}

/// 30 minutes, in milliseconds.
const MAX_IDLE: u32 = 30 * 60 * 1000;

/// The idle limit the server itself imposes; 0 is none. The flag tells whether
/// it is left to each user's own settings.
fn idle_limit(timeout: &Timeout) -> Result<(u32, bool), u32> {
    match timeout.policy {
        Read::Value(limit) => Ok((limit, false)),
        Read::Failed(code) => Err(code),
        // An inherited local value does not apply.
        Read::Missing => {
            if timeout.inherit.clone().or_default(1)? != 0 {
                Ok((0, true))
            } else {
                Ok((timeout.local.clone().or_default(0)?, false))
            }
        }
    }
}

fn judge_idle_timeout(rdp: Rdp, timeout: &Timeout) -> Finding {
    if rdp == Rdp::Off {
        return Finding::new("W-36", Status::NotApplicable).because("remoteDesktopOff");
    }
    let unreadable = || Finding::new("W-36", Status::Unreadable).because("registryUnreadable");
    let Ok((limit, inherited)) = idle_limit(timeout) else {
        return unreadable();
    };
    let finding = if (1..=MAX_IDLE).contains(&limit) {
        Finding::new("W-36", Status::Good)
    } else if rdp == Rdp::Unknown {
        return unreadable();
    } else if inherited {
        Finding::new("W-36", Status::Vulnerable).because("userSettingsApply")
    } else {
        Finding::new("W-36", Status::Vulnerable)
    };
    finding.fact(count("idleTimeoutMinutes", limit.div_ceil(60_000) as usize))
}

// ----- W-35: ODBC system data sources -----

/// The value names of a key: here the data source names.
fn value_names(path: &str) -> Read<Vec<String>> {
    let path = wide(path);
    let mut key = HKEY::default();
    let code = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
    if code.0 == 2 || code.0 == 3 {
        return Read::Missing;
    }
    if code != ERROR_SUCCESS {
        return Read::Failed(code.0);
    }
    let mut names = Vec::new();
    let mut failed = None;
    for index in 0..1000 {
        let mut name = [0u16; 512];
        let mut length = name.len() as u32;
        let code = unsafe {
            RegEnumValueW(
                key,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            break;
        }
        if code != ERROR_SUCCESS {
            failed = Some(code.0);
            break;
        }
        names.push(from_wide(&name));
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    failed.map_or(Read::Value(names), Read::Failed)
}

/// System DSNs of both the 64-bit and the 32-bit view.
fn data_sources() -> Option<Vec<String>> {
    let mut all = Vec::new();
    for path in [
        r"SOFTWARE\ODBC\ODBC.INI\ODBC Data Sources",
        r"SOFTWARE\WOW6432Node\ODBC\ODBC.INI\ODBC Data Sources",
    ] {
        match value_names(path) {
            Read::Value(names) => all.extend(names.into_iter().filter(|name| !name.is_empty())),
            Read::Missing => {}
            Read::Failed(_) => return None,
        }
    }
    Some(all)
}

fn judge_data_sources(sources: Option<Vec<String>>) -> Finding {
    let Some(sources) = sources else {
        return Finding::new("W-35", Status::Unreadable).because("registryUnreadable");
    };
    // Whether a source is in use cannot be read.
    let finding = if sources.is_empty() {
        Finding::new("W-35", Status::Good)
    } else {
        Finding::new("W-35", Status::Manual).because("dataSourceUseNeedsReview")
    };
    finding
        .fact(count("dataSources", sources.len()))
        .fact(hidden_list("dataSourceNames", sources))
}

// ----- W-37: scheduled tasks -----

const MAX_TASKS: usize = 3000;
const MAX_FOLDERS: usize = 1000;
const MAX_TASK_NAMES: usize = 100;

#[derive(Debug, Default)]
struct Tasks {
    total: usize,
    /// Paths outside the \Microsoft\ folder, at most `MAX_TASK_NAMES`.
    other: Vec<String>,
    other_total: usize,
    /// A folder failed or a limit was reached.
    incomplete: bool,
}

/// Balances this thread's COM initialization.
struct Apartment(bool);

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn scheduled_tasks() -> Option<Tasks> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // Declared first so every COM object is released before it.
    let _apartment = Apartment(initialized.is_ok());
    // RPC_E_CHANGED_MODE: already initialized another way, which serves.
    if initialized.is_err() && initialized.0 as u32 != 0x8001_0106 {
        return None;
    }
    let root = unsafe {
        let service: ITaskService =
            CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).ok()?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty).ok()?;
        service.GetFolder(&BSTR::from("\\")).ok()?
    };
    let mut tasks = Tasks::default();
    let mut folders = vec![root];
    let mut visited = 0;
    while let Some(folder) = folders.pop() {
        visited += 1;
        if visited > MAX_FOLDERS || tasks.total >= MAX_TASKS {
            tasks.incomplete = true;
            break;
        }
        if read_folder(&folder, &mut tasks, &mut folders).is_none() {
            tasks.incomplete = true;
        }
    }
    Some(tasks)
}

fn read_folder(
    folder: &ITaskFolder,
    tasks: &mut Tasks,
    folders: &mut Vec<ITaskFolder>,
) -> Option<()> {
    unsafe {
        let list = folder.GetTasks(TASK_ENUM_HIDDEN.0).ok()?;
        for index in 1..=list.Count().ok()? {
            if tasks.total >= MAX_TASKS {
                tasks.incomplete = true;
                return Some(());
            }
            let path = list
                .get_Item(&VARIANT::from(index))
                .and_then(|task| task.Path());
            let Ok(path) = path else {
                tasks.incomplete = true;
                continue;
            };
            tasks.total += 1;
            let path = path.to_string();
            if !path.to_ascii_lowercase().starts_with("\\microsoft\\") {
                tasks.other_total += 1;
                if tasks.other.len() < MAX_TASK_NAMES {
                    tasks.other.push(path);
                }
            }
        }
        let children = folder.GetFolders(0).ok()?;
        for index in 1..=children.Count().ok()? {
            if folders.len() >= MAX_FOLDERS {
                tasks.incomplete = true;
                break;
            }
            folders.push(children.get_Item(&VARIANT::from(index)).ok()?);
        }
    }
    Some(())
}

fn judge_tasks(tasks: Option<Tasks>, elevated: bool) -> Finding {
    let Some(tasks) = tasks else {
        return Finding::new("W-37", Status::Unreadable).because("tasksUnreadable");
    };
    let finding = Finding::new("W-37", Status::Manual)
        .because("reviewScheduledTasks")
        .fact(count("scheduledTasks", tasks.total))
        .fact(count("otherTasks", tasks.other_total))
        .fact(hidden_list("otherTaskPaths", tasks.other));
    // A standard user sees only some of the tasks.
    if tasks.incomplete || !elevated {
        finding.partial()
    } else {
        finding
    }
}

// ----- PC-06: messengers -----

const MESSENGERS: &[&str] = &[
    "band.exe",
    "discord.exe",
    "kakaotalk.exe",
    "line.exe",
    "msnmsgr.exe",
    "nateonmain.exe",
    "qq.exe",
    "signal.exe",
    "skype.exe",
    "slack.exe",
    "telegram.exe",
    "viber.exe",
    "wechat.exe",
    "weixin.exe",
    "whatsapp.exe",
];

fn is_messenger(exe: &str) -> bool {
    MESSENGERS.iter().any(|name| exe.eq_ignore_ascii_case(name))
}

/// Names of the installed commercial messengers; packaged apps are not listed.
fn installed_messengers() -> Option<Vec<String>> {
    let installed = crate::installed_apps::list_installed();
    (!installed.failed).then(|| {
        installed
            .apps
            .into_iter()
            .filter(|app| is_messenger(&app.exe))
            .map(|app| app.name)
            .collect()
    })
}

fn messenger_blocked() -> Read<u32> {
    registry::number(
        r"SOFTWARE\Policies\Microsoft\Messenger\Client",
        "PreventRun",
    )
}

fn judge_messengers(messengers: Option<Vec<String>>, blocked: Read<u32>) -> Finding {
    let Some(messengers) = messengers else {
        return Finding::new("PC-06", Status::Unreadable).because("installedAppsUnreadable");
    };
    let finding = Finding::new("PC-06", Status::Manual)
        .because("messengerUseNeedsReview")
        .fact(count("messengerCount", messengers.len()))
        .fact(hidden_list("messengers", messengers))
        .partial();
    match blocked {
        Read::Failed(_) => finding,
        value => finding.fact(flag("windowsMessengerBlocked", value == Read::Value(1))),
    }
}

// ----- PC-07: file systems -----

struct Volume {
    letter: char,
    file_system: Option<String>,
}

/// Fixed volumes that have a drive letter.
fn fixed_volumes() -> Vec<Volume> {
    let mask = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .filter_map(|(_, letter)| {
            let root = wide(&format!("{letter}:\\"));
            let root = PCWSTR(root.as_ptr());
            // DRIVE_FIXED; removable and network drives are not asked.
            if unsafe { GetDriveTypeW(root) } != 3 {
                return None;
            }
            let device = wide(&format!("{letter}:"));
            let mut target = [0u16; 1024];
            unsafe { QueryDosDeviceW(PCWSTR(device.as_ptr()), Some(&mut target)) };
            let mut volume = [0u16; 64];
            let named = unsafe { GetVolumeNameForVolumeMountPointW(root, &mut volume) }.is_ok();
            volume_of(letter, &from_wide(&target), named, || {
                let mut name = [0u16; 64];
                unsafe { GetVolumeInformationW(root, None, None, None, None, Some(&mut name)) }
                    .is_ok()
                    .then(|| from_wide(&name))
            })
        })
        .collect()
}

/// A SUBST letter points at a folder and is left out. Any other fixed drive
/// stays, unread when its volume cannot be named or asked.
fn volume_of(
    letter: char,
    target: &str,
    named: bool,
    file_system: impl FnOnce() -> Option<String>,
) -> Option<Volume> {
    if target.starts_with(r"\??\") {
        return None;
    }
    Some(Volume {
        letter,
        file_system: named.then(file_system).flatten(),
    })
}

fn judge_volumes(volumes: &[Volume]) -> Finding {
    if volumes.is_empty() {
        return Finding::new("PC-07", Status::Unreadable).because("volumesUnreadable");
    }
    let is = |volume: &Volume, name: &str| {
        volume
            .file_system
            .as_deref()
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    let other = volumes
        .iter()
        .any(|volume| volume.file_system.is_some() && !is(volume, "NTFS") && !is(volume, "ReFS"));
    let unread = volumes.iter().any(|volume| volume.file_system.is_none());
    let refs = volumes.iter().any(|volume| is(volume, "ReFS"));
    let finding = if other {
        Finding::new("PC-07", Status::Vulnerable)
    } else if unread {
        Finding::new("PC-07", Status::Unreadable).because("volumesUnreadable")
    } else if refs {
        Finding::new("PC-07", Status::Manual).because("refsVolume")
    } else {
        Finding::new("PC-07", Status::Good)
    };
    let list = volumes
        .iter()
        .map(|volume| {
            let name = volume.file_system.as_deref().unwrap_or("?");
            format!("{}: {name}", volume.letter)
        })
        .collect();
    let finding = finding.fact(Fact::new("volumes", FactValue::List(list)));
    if unread { finding.partial() } else { finding }
}

// ----- PC-08: multi boot -----

/// The boot manager's menu, from the BCD store Windows mounts in the registry.
const BOOT_DISPLAY_ORDER: &str =
    r"BCD00000000\Objects\{9dea862c-5cdd-4e70-acc1-f32b344d4795}\Elements\24000001";

fn judge_boot_entries(order: Read<Vec<String>>, elevated: bool) -> Finding {
    let entries = match order {
        Read::Value(entries) => entries.len(),
        Read::Missing => {
            return Finding::new("PC-08", Status::Manual).because("bootEntriesUnknown");
        }
        Read::Failed(_) => {
            let reason = if elevated {
                "registryUnreadable"
            } else {
                "elevationRequired"
            };
            return Finding::new("PC-08", Status::Unreadable).because(reason);
        }
    };
    let finding = match entries {
        0 => Finding::new("PC-08", Status::Manual).because("bootEntriesUnknown"),
        // Only the Windows boot menu was read, not the firmware's entries.
        1 => Finding::new("PC-08", Status::Good).because("firmwareEntriesNotChecked"),
        _ => Finding::new("PC-08", Status::Vulnerable),
    };
    finding.fact(count("bootEntries", entries))
}

// ----- PC-09: temporary internet files -----

const CACHE_POLICY: &str =
    r"SOFTWARE\Policies\Microsoft\Windows\CurrentVersion\Internet Settings\Cache";
const CACHE_SETTING: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings\Cache";
const PROFILES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";

struct BrowserCache {
    /// `Persistent` set for the whole machine: 0 empties the folder on close.
    machine: Read<u32>,
    /// The same for each loaded user, policy before preference.
    users: Vec<Read<u32>>,
    /// Profiles whose settings were not reachable; `None` when not listed.
    unloaded: Option<usize>,
    edge: Read<u32>,
}

/// A person's account, not a service or SYSTEM.
fn is_user_sid(key: &str) -> bool {
    (key.starts_with("S-1-5-21-") || key.starts_with("S-1-12-1-")) && !key.ends_with("_Classes")
}

fn read_browser_cache() -> BrowserCache {
    let loaded: Vec<String> = match registry::subkeys_in(HKEY_USERS, "") {
        Read::Value(keys) => keys.into_iter().filter(|key| is_user_sid(key)).collect(),
        _ => Vec::new(),
    };
    let unloaded = match registry::subkeys(PROFILES) {
        Read::Value(profiles) => Some(
            profiles
                .iter()
                .filter(|sid| is_user_sid(sid) && !loaded.contains(sid))
                .count(),
        ),
        _ => None,
    };
    let users = loaded
        .iter()
        .map(|sid| {
            let policy = format!(r"{sid}\{CACHE_POLICY}");
            match registry::number_in(HKEY_USERS, &policy, "Persistent") {
                Read::Missing => registry::number_in(
                    HKEY_USERS,
                    &format!(r"{sid}\{CACHE_SETTING}"),
                    "Persistent",
                ),
                set => set,
            }
        })
        .collect();
    BrowserCache {
        machine: registry::number(CACHE_POLICY, "Persistent"),
        users,
        unloaded,
        edge: registry::number(
            r"SOFTWARE\Policies\Microsoft\Edge",
            "ClearCachedImagesAndFilesOnExit",
        ),
    }
}

fn judge_browser_cache(cache: &BrowserCache) -> Finding {
    let finding = match cache.machine {
        Read::Value(0) => Finding::new("PC-09", Status::Good),
        Read::Value(_) => Finding::new("PC-09", Status::Vulnerable),
        Read::Failed(_) => Finding::new("PC-09", Status::Unreadable).because("registryUnreadable"),
        Read::Missing => {
            // Unset keeps the files: the box is unchecked by default.
            let keeping = cache
                .users
                .iter()
                .filter(|user| match user {
                    Read::Value(value) => *value != 0,
                    Read::Missing => true,
                    Read::Failed(_) => false,
                })
                .count();
            let unread = cache.users.is_empty()
                || cache.users.iter().any(|u| matches!(u, Read::Failed(_)))
                || cache.unloaded != Some(0);
            let finding = if keeping > 0 {
                Finding::new("PC-09", Status::Vulnerable)
            } else if unread {
                Finding::new("PC-09", Status::Unreadable).because("userProfilesNotRead")
            } else {
                Finding::new("PC-09", Status::Good)
            };
            let finding = finding
                .fact(count("checkedUsers", cache.users.len()))
                .fact(count("usersKeepingCache", keeping));
            let finding = match cache.unloaded {
                Some(unloaded) => finding.fact(count("unloadedProfiles", unloaded)),
                None => finding,
            };
            if unread { finding.partial() } else { finding }
        }
    };
    setting(finding, "edgeClearsCacheOnExit", &cache.edge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };

    fn parse(sddl: &str) -> Grants {
        let sddl = wide(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
            .unwrap();
            let grants = grants(descriptor).unwrap();
            LocalFree(Some(HLOCAL(descriptor.0)));
            grants
        }
    }

    #[test]
    fn only_allow_entries_let_someone_in() {
        let everyone = Grants {
            everyone: true,
            anonymous: false,
        };
        assert_eq!(parse("D:(A;;FA;;;WD)"), everyone);
        assert_eq!(parse("D:NO_ACCESS_CONTROL"), everyone);
        assert_eq!(parse("D:(D;;FA;;;WD)(A;;FA;;;BA)"), Grants::default());
        assert_eq!(
            parse("D:(A;;FR;;;AN)"),
            Grants {
                everyone: false,
                anonymous: true
            }
        );
    }

    #[test]
    fn key_protection_needs_a_password_every_time() {
        let status = |build, value| judge_key_protection(build, value).status;
        assert_eq!(status(20348, Read::Value(2)), Status::Good);
        assert_eq!(status(20348, Read::Value(1)), Status::Vulnerable);
        assert_eq!(status(20348, Read::Missing), Status::Vulnerable);
        assert_eq!(status(20348, Read::Failed(5)), Status::Unreadable);
        assert_eq!(status(9600, Read::Value(0)), Status::NotApplicable);
        assert_eq!(status(14393, Read::Value(0)), Status::Vulnerable);
    }

    fn share(name: &str, kind: u32, permissions: Permissions) -> Share {
        Share {
            name: name.into(),
            kind,
            permissions,
        }
    }

    fn listed(shares: Vec<Share>) -> Shares {
        Shares::Read {
            shares,
            truncated: false,
        }
    }

    const ADMIN: Permissions = Permissions::Unspecified;
    const CLOSED: Permissions = Permissions::Known(Grants {
        everyone: false,
        anonymous: false,
    });
    const OPEN: Permissions = Permissions::Known(Grants {
        everyone: true,
        anonymous: false,
    });

    #[test]
    fn everyone_on_a_general_share_is_vulnerable() {
        let admin = share("C$", STYPE_SPECIAL.0, ADMIN);
        let status = |shares: &Shares| judge_everyone_shares(shares, false).status;
        assert_eq!(status(&listed(vec![admin])), Status::Good);
        assert_eq!(
            status(&listed(vec![share("data", 0, CLOSED)])),
            Status::Good
        );
        assert_eq!(
            status(&listed(vec![share("data", 0, OPEN)])),
            Status::Vulnerable
        );
        // A printer queue is not a folder.
        assert_eq!(status(&listed(vec![share("p", 1, OPEN)])), Status::Good);
        assert_eq!(
            status(&listed(vec![share("print$", 0, OPEN)])),
            Status::Manual
        );
        let unread =
            judge_everyone_shares(&listed(vec![share("data", 0, Permissions::NotRead)]), false);
        assert_eq!((unread.status, unread.partial), (Status::Unreadable, true));
        assert_eq!(status(&Shares::Failed), Status::Unreadable);
        assert_eq!(status(&Shares::NotServed), Status::Manual);
        assert_eq!(
            judge_everyone_shares(&Shares::NotServed, true).status,
            Status::Good
        );
    }

    #[test]
    fn default_shares_need_both_the_value_and_no_share() {
        let none = listed(Vec::new());
        let admin = listed(vec![share("C$", STYPE_SPECIAL.0, ADMIN)]);
        let ipc = listed(vec![share("IPC$", STYPE_SPECIAL.0 | 3, ADMIN)]);
        let status = |shares: &Shares, value| judge_default_shares(shares, value).status;
        assert_eq!(status(&none, Read::Value(0)), Status::Good);
        assert_eq!(status(&ipc, Read::Value(0)), Status::Good);
        assert_eq!(status(&none, Read::Value(1)), Status::Vulnerable);
        assert_eq!(status(&none, Read::Missing), Status::Vulnerable);
        assert_eq!(status(&admin, Read::Value(0)), Status::Vulnerable);
        assert_eq!(status(&none, Read::Failed(5)), Status::Unreadable);
        assert_eq!(status(&Shares::Failed, Read::Value(0)), Status::Unreadable);
    }

    #[test]
    fn a_pc_share_without_everyone_still_needs_a_person() {
        let status = |shares: &Shares, value| judge_pc_shares(shares, false, value).status;
        assert_eq!(status(&listed(Vec::new()), Read::Value(0)), Status::Good);
        assert_eq!(
            status(&listed(vec![share("a", 0, CLOSED)]), Read::Value(0)),
            Status::Manual
        );
        assert_eq!(
            status(&listed(vec![share("a", 0, OPEN)]), Read::Value(0)),
            Status::Vulnerable
        );
        assert_eq!(
            status(&listed(Vec::new()), Read::Missing),
            Status::Vulnerable
        );
        assert_eq!(status(&Shares::Failed, Read::Value(0)), Status::Unreadable);
    }

    #[test]
    fn conditional_services_are_left_to_a_person() {
        let off = ServiceState::Stopped { disabled: false };
        let judge =
            |states: &[(&str, ServiceState)]| judge_unnecessary_services("W-18", states).status;
        assert_eq!(judge(&[("RemoteRegistry", off)]), Status::Good);
        assert_eq!(
            judge(&[("RemoteRegistry", ServiceState::Running)]),
            Status::Vulnerable
        );
        assert_eq!(
            judge(&[("Dnscache", ServiceState::Running)]),
            Status::Manual
        );
        assert_eq!(
            judge(&[("RemoteRegistry", ServiceState::Unreadable)]),
            Status::Unreadable
        );
    }

    #[test]
    fn netbios_follows_dhcp_only_when_left_at_default() {
        let value = Read::Value::<u32>;
        let state = netbios_state;
        assert_eq!(state(value(2), value(1), Read::Missing), Netbios::Disabled);
        assert_eq!(state(value(1), value(1), value(2)), Netbios::Enabled);
        assert_eq!(state(value(0), value(1), value(2)), Netbios::Disabled);
        // A static address ignores a lease's leftover.
        assert_eq!(state(value(0), value(0), value(2)), Netbios::Enabled);
        assert_eq!(
            state(Read::Missing, value(1), Read::Missing),
            Netbios::Enabled
        );
        assert_eq!(state(Read::Failed(5), value(1), value(2)), Netbios::Unknown);
    }

    #[test]
    fn any_adapter_with_netbios_is_vulnerable() {
        let adapter = |netbios| Adapter {
            name: "a".into(),
            netbios,
        };
        let status = |list| judge_netbios(list).status;
        assert_eq!(status(Some(vec![adapter(Netbios::Disabled)])), Status::Good);
        assert_eq!(
            status(Some(vec![
                adapter(Netbios::Unknown),
                adapter(Netbios::Enabled)
            ])),
            Status::Vulnerable
        );
        assert_eq!(
            status(Some(vec![adapter(Netbios::Unknown)])),
            Status::Unreadable
        );
        assert_eq!(status(Some(Vec::new())), Status::Manual);
        assert_eq!(status(None), Status::Unreadable);
    }

    #[test]
    fn os_level_items() {
        assert_eq!(judge_rds(6001).status, Status::Good);
        assert_eq!(judge_rds(6000).status, Status::Manual);
        assert_eq!(judge_rds(0).status, Status::Unreadable);
        assert_eq!(judge_build(26100, 1, Read::Missing).status, Status::Manual);
        assert_eq!(judge_build(0, 0, Read::Missing).status, Status::Unreadable);
        assert_eq!(date(116_444_736_000_000_000).as_deref(), Some("1970-01-01"));
        // 2024-02-29T00:00:00Z
        assert_eq!(date(133_536_384_000_000_000).as_deref(), Some("2024-02-29"));
    }

    #[test]
    fn remote_desktop_is_off_unless_allowed() {
        let up = ServiceState::Running;
        let off = ServiceState::Stopped { disabled: true };
        assert_eq!(rdp_state(Read::Missing, Read::Missing, up), Rdp::Off);
        assert_eq!(rdp_state(Read::Missing, Read::Value(0), up), Rdp::On);
        assert_eq!(rdp_state(Read::Value(1), Read::Value(0), up), Rdp::Off);
        assert_eq!(rdp_state(Read::Value(0), Read::Value(1), up), Rdp::On);
        assert_eq!(rdp_state(Read::Value(0), Read::Value(0), off), Rdp::Off);
        assert_eq!(rdp_state(Read::Missing, Read::Failed(5), up), Rdp::Unknown);
    }

    #[test]
    fn low_encryption_matters_only_with_remote_desktop() {
        let status = |rdp, level| judge_encryption(rdp, level).status;
        assert_eq!(status(Rdp::On, Ok(1)), Status::Vulnerable);
        assert_eq!(status(Rdp::On, Ok(2)), Status::Good);
        assert_eq!(status(Rdp::Off, Ok(1)), Status::Good);
        assert_eq!(status(Rdp::Unknown, Ok(1)), Status::Unreadable);
        assert_eq!(status(Rdp::On, Err(5)), Status::Unreadable);
    }

    #[test]
    fn the_idle_limit_is_thirty_minutes_and_inherited_values_do_not_count() {
        let local = |inherit, value| Timeout {
            policy: Read::Missing,
            inherit,
            local: value,
        };
        let policy = |value| Timeout {
            policy: Read::Value(value),
            inherit: Read::Value(1),
            local: Read::Missing,
        };
        let status = |timeout: Timeout| judge_idle_timeout(Rdp::On, &timeout).status;
        assert_eq!(status(policy(MAX_IDLE)), Status::Good);
        assert_eq!(status(policy(MAX_IDLE + 1)), Status::Vulnerable);
        assert_eq!(status(policy(0)), Status::Vulnerable);
        assert_eq!(
            status(local(Read::Value(0), Read::Value(60_000))),
            Status::Good
        );
        assert_eq!(
            status(local(Read::Value(1), Read::Value(60_000))),
            Status::Vulnerable
        );
        assert_eq!(
            status(local(Read::Missing, Read::Value(60_000))),
            Status::Vulnerable
        );
        assert_eq!(
            status(local(Read::Failed(5), Read::Missing)),
            Status::Unreadable
        );
        assert_eq!(
            judge_idle_timeout(Rdp::Off, &policy(0)).status,
            Status::NotApplicable
        );
    }

    #[test]
    fn manual_items_and_their_clean_cases() {
        assert_eq!(judge_data_sources(Some(Vec::new())).status, Status::Good);
        assert_eq!(
            judge_data_sources(Some(vec!["x".into()])).status,
            Status::Manual
        );
        assert_eq!(judge_data_sources(None).status, Status::Unreadable);
        let tasks = judge_tasks(Some(Tasks::default()), false);
        assert_eq!((tasks.status, tasks.partial), (Status::Manual, true));
        assert!(!judge_tasks(Some(Tasks::default()), true).partial);
        assert_eq!(judge_tasks(None, true).status, Status::Unreadable);
        assert_eq!(
            judge_messengers(Some(Vec::new()), Read::Missing).status,
            Status::Manual
        );
        assert_eq!(
            judge_messengers(None, Read::Missing).status,
            Status::Unreadable
        );
        assert!(is_messenger("KakaoTalk.exe"));
        assert!(!is_messenger("notepad.exe"));
    }

    #[test]
    fn every_fixed_volume_has_to_be_ntfs() {
        let volume = |name: Option<&str>| Volume {
            letter: 'C',
            file_system: name.map(str::to_string),
        };
        let status = |list: &[Volume]| judge_volumes(list).status;
        assert_eq!(status(&[volume(Some("NTFS"))]), Status::Good);
        assert_eq!(
            status(&[volume(Some("NTFS")), volume(Some("FAT32"))]),
            Status::Vulnerable
        );
        assert_eq!(status(&[volume(Some("ReFS"))]), Status::Manual);
        assert_eq!(status(&[volume(None)]), Status::Unreadable);
        assert_eq!(status(&[]), Status::Unreadable);
    }

    #[test]
    fn a_fixed_drive_that_cannot_be_named_keeps_pc07_from_being_good() {
        let ntfs = || Some("NTFS".to_string());
        let system = volume_of('C', r"\Device\HarddiskVolume3", true, ntfs).unwrap();
        let unnamed = volume_of('D', r"\Device\Other", false, ntfs).unwrap();
        assert_eq!(judge_volumes(&[system, unnamed]).status, Status::Unreadable);
        assert!(volume_of('S', r"\??\C:\folder", false, ntfs).is_none());
    }

    #[test]
    fn hid_input_service_is_left_to_a_person() {
        let states = [("hidserv", ServiceState::Running)];
        assert_eq!(
            judge_unnecessary_services("PC-05", &states).status,
            Status::Manual
        );
    }

    #[test]
    fn a_single_boot_entry_says_what_was_not_looked_at() {
        let good = judge_boot_entries(Read::Value(vec!["{a}".into()]), true);
        assert_eq!(good.reason, Some("firmwareEntriesNotChecked"));
    }

    #[test]
    fn one_boot_entry_is_good_and_a_denied_read_is_not() {
        let entry = || "{a}".to_string();
        let status = |order| judge_boot_entries(order, false).status;
        assert_eq!(status(Read::Value(vec![entry()])), Status::Good);
        assert_eq!(
            status(Read::Value(vec![entry(), entry()])),
            Status::Vulnerable
        );
        assert_eq!(status(Read::Value(Vec::new())), Status::Manual);
        assert_eq!(status(Read::Missing), Status::Manual);
        assert_eq!(status(Read::Failed(5)), Status::Unreadable);
    }

    #[test]
    fn the_cache_is_judged_per_user_unless_a_machine_policy_decides() {
        let cache = |machine, users, unloaded| BrowserCache {
            machine,
            users,
            unloaded,
            edge: Read::Missing,
        };
        let status = |cache: BrowserCache| judge_browser_cache(&cache).status;
        assert_eq!(
            status(cache(Read::Value(0), vec![Read::Value(1)], Some(3))),
            Status::Good
        );
        assert_eq!(
            status(cache(Read::Value(1), Vec::new(), Some(0))),
            Status::Vulnerable
        );
        assert_eq!(
            status(cache(Read::Missing, vec![Read::Value(0)], Some(0))),
            Status::Good
        );
        assert_eq!(
            status(cache(Read::Missing, vec![Read::Missing], Some(0))),
            Status::Vulnerable
        );
        assert_eq!(
            status(cache(Read::Missing, vec![Read::Value(0)], Some(1))),
            Status::Unreadable
        );
        assert_eq!(
            status(cache(Read::Missing, vec![Read::Failed(5)], Some(0))),
            Status::Unreadable
        );
        assert_eq!(
            status(cache(Read::Missing, Vec::new(), Some(0))),
            Status::Unreadable
        );
        assert!(!is_user_sid("S-1-5-18"));
        assert!(!is_user_sid("S-1-5-21-1_Classes"));
    }
}
