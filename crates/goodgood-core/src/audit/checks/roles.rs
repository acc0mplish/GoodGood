//! W-19, W-21 to W-25 and W-29 to W-34: IIS, FTP, DNS, SNMP and Telnet.

use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW,
};
use windows::core::{PCWSTR, PWSTR};

use std::path::Path;

use super::super::context::{Context, ServiceState};
use super::super::registry::{self, Read};
use super::super::{Domain, Fact, FactValue, Finding, Status};
use super::service::{self, Permissions, Shares};
use crate::connections::Connection;
use crate::util::{from_wide, wide};

pub(super) fn server(context: &Context) -> Vec<Finding> {
    let listeners = Listeners::from(crate::connections::list_all_tables());
    let ftp_service = any_in_use(context, &["FTPSVC", "MSFTPSVC"]);
    let web_service = in_use(context, "W3SVC");
    let smtp_service = in_use(context, "SMTPSVC");
    let dns_service = in_use(context, "DNS");
    let snmp_service = in_use(context, "SNMP");
    // Only read what a running role makes relevant.
    let config = (ftp_service != Some(false) || web_service != Some(false))
        .then(read_iis_config)
        .flatten();
    let ftp = Ftp {
        service: ftp_service,
        listener: listeners.on(&[21], &[], None),
        config: config.as_ref(),
    };
    // Connection sharing's DNS relay is not a DNS server with zones.
    let dns_port = listeners.on(&[53], &[53], service_pid(context, "SharedAccess"));
    let zones = (dns_service == Some(true)).then(read_zones).flatten();
    let controller = context.domain == Domain::Controller;
    let directories = match (ftp.service, ftp.config) {
        (Some(true), Some(config)) => folders(config, everyone_on),
        _ => Folders::default(),
    };
    let web = Web {
        http: web_service,
        smtp: smtp_service,
        // Ports a Microsoft service is not there to account for.
        other_http: listeners.on(&[80, 443], &[], None),
        other_smtp: listeners.on(&[25], &[], None),
    };
    vec![
        judge_iis(&[
            ("W3SVC", web_service),
            ("FTPSVC", ftp_service),
            ("IISADMIN", in_use(context, "IISADMIN")),
        ]),
        judge_plain_ftp(&ftp),
        judge_ftp_directories(&ftp, &directories),
        judge_anonymous(&ftp, &read_anonymous(context, &listeners)),
        judge_ftp_addresses(&ftp),
        judge_zone_transfer(dns_service, dns_port, zones.as_ref(), controller),
        judge_snmp_use(snmp_service, &read_communities()),
        judge_communities(snmp_service, &read_communities()),
        judge_managers(snmp_service, read_managers()),
        judge_dynamic_update(dns_service, dns_port, zones.as_ref(), controller),
        judge_banners(&web, &ftp),
        judge_telnet(
            in_use(context, "TlntSvr"),
            listeners.on(&[23], &[], None),
            registry::number(r"SOFTWARE\Microsoft\TelnetServer\1.0", "SecurityMechanism"),
        ),
    ]
}

fn count(key: &'static str, value: usize) -> Fact {
    Fact::new(key, FactValue::Number(value as i64))
}

fn flag(key: &'static str, value: bool) -> Fact {
    Fact::new(key, FactValue::Flag(value))
}

fn unreadable(id: &'static str, reason: &'static str) -> Finding {
    Finding::new(id, Status::Unreadable).because(reason)
}

fn manual(id: &'static str, reason: &'static str) -> Finding {
    Finding::new(id, Status::Manual).because(reason)
}

// ----- Services and ports -----

/// Running, or set to start by itself. `None` when the list was not read, or a
/// stopped service's start type was not.
fn serving(state: ServiceState, start_type: Option<&str>) -> Option<bool> {
    match state {
        ServiceState::Running => Some(true),
        ServiceState::Stopped { disabled: false } => {
            start_type.map(|start| matches!(start, "auto" | "autoDelayed"))
        }
        ServiceState::Absent | ServiceState::Stopped { disabled: true } => Some(false),
        ServiceState::Unreadable => None,
    }
}

fn in_use(context: &Context, name: &str) -> Option<bool> {
    let start_type = context
        .services
        .iter()
        .flatten()
        .find(|service| service.name.eq_ignore_ascii_case(name))
        .and_then(|service| service.start_type);
    serving(context.service(name), start_type)
}

fn any_in_use(context: &Context, names: &[&str]) -> Option<bool> {
    any(names.iter().map(|name| in_use(context, name)))
}

/// True if any is, unknown if none is and one could not be told.
fn any(states: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut known = true;
    for state in states {
        match state {
            Some(true) => return Some(true),
            Some(false) => {}
            None => known = false,
        }
    }
    known.then_some(false)
}

fn service_pid(context: &Context, name: &str) -> Option<u32> {
    context
        .services
        .iter()
        .flatten()
        .find(|service| service.name.eq_ignore_ascii_case(name) && service.pid != 0)
        .map(|service| service.pid)
}

/// Endpoints reachable from outside this machine.
struct Listeners(Option<Vec<Connection>>);

impl Listeners {
    fn from(all: Option<Vec<Connection>>) -> Self {
        Self(all.map(|all| {
            all.into_iter()
                .filter(|c| c.protocol == "udp" || c.state == Some("listen"))
                .filter(|c| c.scope != "loopback")
                .collect()
        }))
    }

    /// Whether anything but `skip` holds one of these ports.
    fn on(&self, tcp: &[u16], udp: &[u16], skip: Option<u32>) -> Option<bool> {
        self.0.as_ref().map(|list| {
            list.iter().any(|c| {
                let ports = if c.protocol == "tcp" { tcp } else { udp };
                ports.contains(&c.local_port) && Some(c.pid) != skip
            })
        })
    }
}

/// The verdict for a role Microsoft's service does not provide: somebody
/// else's server on its port is for a person to look at.
fn not_provided(id: &'static str, other: Option<bool>, absent: Status) -> Finding {
    match other {
        Some(true) => manual(id, "otherProductListening"),
        Some(false) => Finding::new(id, absent),
        None => unreadable(id, "portsUnreadable"),
    }
}

// ----- W-19: IIS -----

fn judge_iis(services: &[(&str, Option<bool>)]) -> Finding {
    let running: Vec<String> = services
        .iter()
        .filter(|(_, state)| *state == Some(true))
        .map(|(name, _)| (*name).to_string())
        .collect();
    let finding = match any(services.iter().map(|(_, state)| *state)) {
        Some(true) => manual("W-19", "iisNecessityNeedsReview"),
        Some(false) => Finding::new("W-19", Status::Good),
        None => return unreadable("W-19", "servicesUnreadable"),
    };
    finding.fact(Fact::new("iisServices", FactValue::List(running)))
}

// ----- applicationHost.config -----

#[derive(Debug, Default)]
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Element>,
}

impl Element {
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every element at the path below this one.
    fn all<'a>(&'a self, path: &[&str]) -> Vec<&'a Element> {
        let mut found = vec![self];
        for name in path {
            found = found
                .into_iter()
                .flat_map(|element| element.children.iter())
                .filter(|child| child.name == *name)
                .collect();
        }
        found
    }

    fn any(&self, test: &impl Fn(&Element) -> bool) -> bool {
        test(self) || self.children.iter().any(|child| child.any(test))
    }
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Enough XML for IIS configuration: elements and attributes, text ignored.
/// `None` for anything it cannot follow.
fn parse_xml(text: &str) -> Option<Element> {
    let mut stack = vec![Element::default()];
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let skip = [
            ("<!--", "-->"),
            ("<![CDATA[", "]]>"),
            ("<?", "?>"),
            ("<!", ">"),
        ]
        .into_iter()
        .find(|(open, _)| rest.starts_with(open));
        if let Some((open, close)) = skip {
            let end = rest[open.len()..].find(close)?;
            rest = &rest[open.len() + end + close.len()..];
            continue;
        }
        let mut quote = None;
        let end = rest.find(|c: char| match quote {
            Some(open) => {
                if c == open {
                    quote = None;
                }
                false
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                }
                c == '>'
            }
        })?;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            let done = stack.pop()?;
            if done.name != name.trim() {
                return None;
            }
            stack.last_mut()?.children.push(done);
            continue;
        }
        let (tag, empty) = match tag.strip_suffix('/') {
            Some(tag) => (tag, true),
            None => (tag, false),
        };
        let name_end = tag.find(char::is_whitespace).unwrap_or(tag.len());
        let mut element = Element {
            name: tag[..name_end].to_string(),
            ..Element::default()
        };
        let mut left = tag[name_end..].trim_start();
        while !left.is_empty() {
            let (key, value) = left.split_once('=')?;
            let value = value.trim_start();
            let open = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let (value, after) = value[1..].split_once(open)?;
            element
                .attributes
                .push((key.trim().to_string(), unescape(value)));
            left = after.trim_start();
        }
        if empty {
            stack.last_mut()?.children.push(element);
        } else if stack.len() < 64 {
            stack.push(element);
        } else {
            return None;
        }
    }
    let root = stack.pop()?;
    (stack.is_empty() && !root.children.is_empty()).then_some(root)
}

#[derive(Debug)]
struct FtpSite {
    control_tls: String,
    data_tls: String,
    anonymous: bool,
    hide_banner: bool,
    /// Addresses not on the list are let in.
    allow_unlisted: bool,
    /// A folder below the site changes the address rules.
    folder_rules: bool,
    paths: Vec<String>,
}

#[derive(Debug)]
struct IisConfig {
    ftp_sites: Vec<FtpSite>,
    server_header_removed: bool,
    powered_by_header: bool,
}

const ADDRESS_RULES: [&str; 3] = ["system.ftpServer", "security", "ipSecurity"];

/// What the file says, with the schema's defaults. `None` when parts of it live
/// elsewhere or are encrypted.
fn iis_config(text: &str) -> Option<IisConfig> {
    let document = parse_xml(text.trim_start_matches('\u{feff}'))?;
    let root = document
        .children
        .iter()
        .find(|e| e.name == "configuration")?;
    let elsewhere = |name: &str| {
        root.all(&["location"])
            .into_iter()
            .chain(std::iter::once(root))
            .flat_map(|scope| scope.all(&[name]))
            .any(|section| {
                section.any(&|e| {
                    e.attribute("configSource").is_some()
                        || e.attribute("configProtectionProvider").is_some()
                })
            })
    };
    if elsewhere("system.ftpServer") || elsewhere("system.webServer") {
        return None;
    }
    let sites = root.all(&["system.applicationHost", "sites"]);
    let sites = sites.first()?;
    if sites.any(&|e| e.attribute("configSource").is_some()) {
        return None;
    }
    let defaults = sites.all(&["siteDefaults", "ftpServer"]);
    let locations = root.all(&["location"]);
    let location_path = |e: &Element| e.attribute("path").unwrap_or_default().to_string();
    let listed = |scope: &Element| {
        scope
            .all(&ADDRESS_RULES)
            .iter()
            .find_map(|e| e.attribute("allowUnlisted").map(str::to_string))
    };
    let global = locations
        .iter()
        .filter(|location| location_path(location).is_empty())
        .find_map(|location| listed(location))
        .or_else(|| listed(root));
    let ftp_sites = sites
        .all(&["site"])
        .into_iter()
        .filter(|site| {
            site.all(&["bindings", "binding"]).iter().any(|binding| {
                binding
                    .attribute("protocol")
                    .is_some_and(|p| p.eq_ignore_ascii_case("ftp"))
            })
        })
        .map(|site| {
            let name = site.attribute("name").unwrap_or_default();
            let own = site.all(&["ftpServer"]);
            let setting = |path: &[&str], key: &str| {
                own.iter()
                    .chain(&defaults)
                    .flat_map(|server| server.all(path))
                    .find_map(|e| e.attribute(key).map(str::to_string))
            };
            let is_true =
                |value: Option<String>| value.is_some_and(|v| v.eq_ignore_ascii_case("true"));
            let prefix = format!("{}/", name.to_lowercase());
            let allow = locations
                .iter()
                .filter(|l| location_path(l).eq_ignore_ascii_case(name))
                .find_map(|l| listed(l))
                .or_else(|| global.clone());
            FtpSite {
                control_tls: setting(&["security", "ssl"], "controlChannelPolicy")
                    .unwrap_or_else(|| "SslRequire".into()),
                data_tls: setting(&["security", "ssl"], "dataChannelPolicy")
                    .unwrap_or_else(|| "SslRequire".into()),
                anonymous: is_true(setting(
                    &["security", "authentication", "anonymousAuthentication"],
                    "enabled",
                )),
                hide_banner: is_true(setting(&["messages"], "suppressDefaultBanner")),
                allow_unlisted: !allow.is_some_and(|v| v.eq_ignore_ascii_case("false")),
                folder_rules: locations.iter().any(|l| {
                    location_path(l).to_lowercase().starts_with(&prefix)
                        && !l.all(&ADDRESS_RULES).is_empty()
                }),
                paths: site
                    .all(&["application", "virtualDirectory"])
                    .iter()
                    .filter_map(|d| d.attribute("physicalPath").map(str::to_string))
                    .collect(),
            }
        })
        .collect();
    let web: Vec<&Element> = locations
        .iter()
        .copied()
        .chain(std::iter::once(root))
        .flat_map(|scope| scope.all(&["system.webServer"]))
        .collect();
    Some(IisConfig {
        ftp_sites,
        server_header_removed: web.iter().any(|w| {
            w.all(&["security", "requestFiltering"])
                .iter()
                .any(|f| f.attribute("removeServerHeader") == Some("true"))
        }),
        powered_by_header: web.iter().any(|w| {
            w.all(&["httpProtocol", "customHeaders", "add"])
                .iter()
                .any(|h| h.attribute("name") == Some("X-Powered-By"))
        }),
    })
}

/// Whether shared configuration moves the configuration in use elsewhere, so
/// that the local file says nothing. `None` if that cannot be told. The other
/// location is never read.
fn redirected(text: &str) -> Option<bool> {
    let document = parse_xml(text.trim_start_matches('\u{feff}'))?;
    let root = document
        .children
        .iter()
        .find(|e| e.name == "configuration")?;
    let mut on = false;
    for section in root.all(&["configurationRedirection"]) {
        if section.any(&|e| {
            e.attribute("configSource").is_some()
                || e.attribute("configProtectionProvider").is_some()
        }) {
            return None;
        }
        match section.attribute("enabled") {
            None => {}
            Some(value) if value.eq_ignore_ascii_case("false") => {}
            Some(value) if value.eq_ignore_ascii_case("true") => on = true,
            Some(_) => return None,
        }
    }
    Some(on)
}

fn small_text(path: &Path) -> std::io::Result<String> {
    if std::fs::metadata(path)?.len() > 4 * 1024 * 1024 {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    std::fs::read_to_string(path)
}

/// The configuration in IIS's `config` folder, if the local files are it.
fn iis_config_in(folder: &Path) -> Option<IisConfig> {
    match small_text(&folder.join("redirection.config")) {
        Ok(text) => {
            if redirected(&text)? {
                return None;
            }
        }
        // Without the file nothing is redirected.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    iis_config(&small_text(&folder.join("applicationHost.config")).ok()?)
}

/// Readable with administrator rights only.
fn read_iis_config() -> Option<IisConfig> {
    let windows = std::env::var_os("SystemRoot")?;
    iis_config_in(&Path::new(&windows).join(r"System32\inetsrv\config"))
}

// ----- W-21, W-22, W-24: FTP -----

struct Ftp<'a> {
    /// Microsoft's FTP service.
    service: Option<bool>,
    /// Anything on port 21.
    listener: Option<bool>,
    config: Option<&'a IisConfig>,
}

impl<'a> Ftp<'a> {
    /// The sites of the running Microsoft service, or the verdict without them.
    fn sites(&self, id: &'static str, absent: Status) -> Result<&'a [FtpSite], Finding> {
        match self.service {
            None => Err(unreadable(id, "servicesUnreadable")),
            Some(false) => {
                let finding = not_provided(id, self.listener, absent);
                Err(if finding.status == Status::NotApplicable {
                    finding.because("ftpNotUsed")
                } else {
                    finding
                })
            }
            Some(true) => match self.config {
                None => Err(unreadable(id, "iisConfigUnreadable")),
                Some(config) if config.ftp_sites.is_empty() => {
                    Err(manual(id, "iisConfigNeedsReview"))
                }
                Some(config) => Ok(&config.ftp_sites),
            },
        }
    }
}

fn judge_plain_ftp(ftp: &Ftp) -> Finding {
    let sites = match ftp.sites("W-21", Status::Good) {
        Ok(sites) => sites,
        Err(finding) => return finding,
    };
    let plain = sites
        .iter()
        .filter(|s| s.control_tls.eq_ignore_ascii_case("SslAllow"))
        .count();
    let secure = sites.iter().all(|s| {
        s.control_tls.eq_ignore_ascii_case("SslRequire")
            && s.data_tls.eq_ignore_ascii_case("SslRequire")
    });
    let finding = if plain > 0 {
        Finding::new("W-21", Status::Vulnerable)
    } else if secure {
        Finding::new("W-21", Status::Good)
    } else {
        manual("W-21", "iisConfigNeedsReview")
    };
    finding
        .fact(count("ftpSites", sites.len()))
        .fact(count("ftpPlaintextSites", plain))
}

/// Whether Everyone has an entry on a local folder; `None` if not readable.
/// Network paths are not touched.
fn everyone_on(path: &str) -> Option<bool> {
    let source = wide(path);
    let mut buffer = [0u16; 1024];
    let length = unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer)) };
    if length == 0 || length as usize > buffer.len() {
        return None;
    }
    let path = from_wide(&buffer);
    let mut start = path.chars();
    let (letter, colon, slash) = (start.next()?, start.next()?, start.next()?);
    if !letter.is_ascii_alphabetic() || colon != ':' || !matches!(slash, '\\' | '/') {
        return None;
    }
    let root = wide(&format!("{letter}:\\"));
    // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_RAMDISK
    if !matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6) {
        return None;
    }
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let code = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(buffer.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS || descriptor.0.is_null() {
        return None;
    }
    // SAFETY: the call returned a descriptor, freed right after.
    let grants = unsafe { service::grants(descriptor) };
    unsafe {
        LocalFree(Some(HLOCAL(descriptor.0)));
    }
    grants.map(|grants| grants.everyone)
}

const MAX_FTP_FOLDERS: usize = 64;

#[derive(Default)]
struct Folders {
    /// Path, and whether Everyone has an entry on it.
    checked: Vec<(String, Option<bool>)>,
    /// There were more than `MAX_FTP_FOLDERS`.
    truncated: bool,
}

fn folders(config: &IisConfig, everyone: impl Fn(&str) -> Option<bool>) -> Folders {
    let mut paths = config.ftp_sites.iter().flat_map(|site| &site.paths);
    let checked = paths
        .by_ref()
        .take(MAX_FTP_FOLDERS)
        .map(|path| (path.clone(), everyone(path)))
        .collect();
    Folders {
        checked,
        truncated: paths.next().is_some(),
    }
}

fn judge_ftp_directories(ftp: &Ftp, folders: &Folders) -> Finding {
    if let Err(finding) = ftp.sites("W-22", Status::NotApplicable) {
        return finding;
    }
    let directories = &folders.checked;
    let open: Vec<String> = directories
        .iter()
        .filter(|(_, everyone)| *everyone == Some(true))
        .map(|(path, _)| path.clone())
        .collect();
    let unread = folders.truncated || directories.iter().any(|(_, everyone)| everyone.is_none());
    let finding = if !open.is_empty() {
        Finding::new("W-22", Status::Vulnerable)
    } else if folders.truncated {
        unreadable("W-22", "listTruncated")
    } else if unread {
        unreadable("W-22", "folderPermissionsUnreadable")
    } else if directories.is_empty() {
        manual("W-22", "iisConfigNeedsReview")
    } else {
        Finding::new("W-22", Status::Good)
    };
    let finding = finding
        .fact(count("ftpDirectories", directories.len()))
        .fact(Fact::sensitive(
            "everyoneDirectories",
            FactValue::List(open),
        ));
    if unread { finding.partial() } else { finding }
}

fn judge_ftp_addresses(ftp: &Ftp) -> Finding {
    let sites = match ftp.sites("W-24", Status::NotApplicable) {
        Ok(sites) => sites,
        Err(finding) => return finding,
    };
    let open = sites.iter().filter(|s| s.allow_unlisted).count();
    let finding = if open > 0 {
        Finding::new("W-24", Status::Vulnerable)
    } else if sites.iter().any(|s| s.folder_rules) {
        manual("W-24", "iisConfigNeedsReview")
    } else {
        Finding::new("W-24", Status::Good)
    };
    finding
        .fact(count("ftpSites", sites.len()))
        .fact(count("ftpUnrestrictedSites", open))
}

// ----- W-23: anonymous access to shared services -----

struct Anonymous {
    smb: Option<bool>,
    restrict_null_sessions: Read<u32>,
    null_session_shares: Read<Vec<String>>,
    /// A share's permissions name ANONYMOUS LOGON.
    anonymous_share: Option<bool>,
    nfs: Option<bool>,
    tftp: Option<bool>,
    /// Somebody else's NFS or TFTP server.
    other: Option<bool>,
}

fn anonymous_share(shares: &Shares) -> Option<bool> {
    let list = match shares {
        Shares::Read { shares, truncated } => (shares, *truncated),
        Shares::NotServed => return Some(false),
        Shares::Failed => return None,
    };
    let (shares, truncated) = list;
    let general = || shares.iter().filter(|share| share.general());
    if general().any(|s| matches!(s.permissions, Permissions::Known(g) if g.anonymous)) {
        return Some(true);
    }
    let unread = truncated || general().any(|s| s.permissions == Permissions::NotRead);
    (!unread).then_some(false)
}

fn read_anonymous(context: &Context, listeners: &Listeners) -> Anonymous {
    const PARAMETERS: &str = r"SYSTEM\CurrentControlSet\Services\LanmanServer\Parameters";
    let smb = in_use(context, "LanmanServer");
    let nfs = in_use(context, "NfsService");
    let tftp = any_in_use(context, &["tftpd", "WDSServer"]);
    Anonymous {
        smb,
        restrict_null_sessions: registry::number(PARAMETERS, "RestrictNullSessAccess"),
        null_session_shares: registry::list(PARAMETERS, "NullSessionShares"),
        anonymous_share: anonymous_share(&service::shares()),
        nfs,
        tftp,
        other: any([
            listeners
                .on(&[2049], &[2049], None)
                .map(|up| up && nfs != Some(true)),
            listeners
                .on(&[], &[69], None)
                .map(|up| up && tftp != Some(true)),
        ]),
    }
}

fn judge_anonymous(ftp: &Ftp, shared: &Anonymous) -> Finding {
    let mut unread = false;
    let mut review = None;
    let restrict = shared.restrict_null_sessions.clone().or_default(1);
    let null_shares = match &shared.null_session_shares {
        Read::Value(list) => Some(list.len()),
        Read::Missing => Some(0),
        Read::Failed(_) => None,
    };
    let smb_open = match shared.smb {
        Some(false) => false,
        state => {
            unread |= state.is_none()
                || restrict.is_err()
                || null_shares.is_none()
                || shared.anonymous_share.is_none();
            restrict == Ok(0)
                || null_shares.is_some_and(|n| n > 0)
                || shared.anonymous_share == Some(true)
        }
    };
    let mut ftp_anonymous = None;
    match ftp.service {
        Some(true) => match ftp.config {
            Some(config) if !config.ftp_sites.is_empty() => {
                ftp_anonymous = Some(config.ftp_sites.iter().filter(|s| s.anonymous).count());
            }
            Some(_) => review = Some("iisConfigNeedsReview"),
            None => unread = true,
        },
        Some(false) if ftp.listener == Some(true) => review = Some("otherProductListening"),
        state => unread |= state.is_none() || ftp.listener.is_none(),
    }
    for state in [shared.nfs, shared.tftp] {
        match state {
            Some(true) => review = Some("sharedServiceNeedsReview"),
            Some(false) => {}
            None => unread = true,
        }
    }
    match shared.other {
        Some(true) => review = Some("otherProductListening"),
        Some(false) => {}
        None => unread = true,
    }
    let finding = if smb_open || ftp_anonymous.is_some_and(|n| n > 0) {
        Finding::new("W-23", Status::Vulnerable)
    } else if unread {
        unreadable("W-23", "anonymousAccessUnreadable")
    } else if let Some(reason) = review {
        manual("W-23", reason)
    } else {
        Finding::new("W-23", Status::Good)
    };
    let mut finding = finding;
    if let Ok(value) = restrict {
        finding = finding.fact(flag("restrictNullSessions", value != 0));
    }
    if let Some(number) = null_shares {
        finding = finding.fact(count("nullSessionShares", number));
    }
    if let Some(found) = shared.anonymous_share {
        finding = finding.fact(flag("anonymousShare", found));
    }
    if let Some(number) = ftp_anonymous {
        finding = finding.fact(count("ftpAnonymousSites", number));
    }
    if unread { finding.partial() } else { finding }
}

// ----- W-25, W-32: DNS zones -----

const ZONES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\DNS Server\Zones";

struct Zone {
    name: String,
    /// 1 primary, 2 secondary.
    kind: Read<u32>,
    /// Stored in Active Directory, where the registry may not tell the rest.
    directory: Read<u32>,
    transfer: Read<u32>,
    update: Read<u32>,
}

const MAX_ZONES: usize = 1000;

struct Zones {
    list: Vec<Zone>,
    /// There were more than `MAX_ZONES`.
    truncated: bool,
}

fn read_zones() -> Option<Zones> {
    let names = match registry::subkeys(ZONES) {
        Read::Value(names) => names,
        Read::Missing => Vec::new(),
        Read::Failed(_) => return None,
    };
    Some(zones_from(names, |name| {
        let key = format!(r"{ZONES}\{name}");
        Zone {
            kind: registry::number(&key, "Type"),
            directory: registry::number(&key, "DsIntegrated"),
            transfer: registry::number(&key, "SecureSecondaries"),
            update: registry::number(&key, "AllowUpdate"),
            name,
        }
    }))
}

/// The hint zone (type 0) holds only root hints. A root zone that is served,
/// also named ".", is judged like any other.
fn zones_from(mut names: Vec<String>, read: impl Fn(String) -> Zone) -> Zones {
    names.retain(|name| !name.eq_ignore_ascii_case("TrustAnchors"));
    let truncated = names.len() > MAX_ZONES;
    let list = names
        .into_iter()
        .take(MAX_ZONES)
        .map(read)
        .filter(|zone| zone.kind != Read::Value(0))
        .collect();
    Zones { list, truncated }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZoneState {
    Closed,
    Open,
    Review,
    Unread,
}

fn zone_state(
    zone: &Zone,
    kinds: &[u32],
    judge: impl Fn(&Read<u32>) -> ZoneState,
    value: &Read<u32>,
) -> ZoneState {
    match zone.kind {
        Read::Value(kind) if !kinds.contains(&kind) => ZoneState::Closed,
        Read::Failed(_) => ZoneState::Unread,
        Read::Missing => ZoneState::Review,
        Read::Value(_) => match zone.directory {
            Read::Value(0) | Read::Missing => judge(value),
            Read::Value(_) => ZoneState::Review,
            Read::Failed(_) => ZoneState::Unread,
        },
    }
}

/// 0 any server, 1 the zone's name servers, 2 listed servers, 3 none.
fn transfer_state(value: &Read<u32>) -> ZoneState {
    match value {
        Read::Value(0) => ZoneState::Open,
        Read::Value(1..=3) => ZoneState::Closed,
        Read::Value(_) | Read::Missing => ZoneState::Review,
        Read::Failed(_) => ZoneState::Unread,
    }
}

/// 0 no dynamic update; anything else accepts it.
fn update_state(value: &Read<u32>) -> ZoneState {
    match value {
        Read::Value(0) => ZoneState::Closed,
        Read::Value(_) => ZoneState::Open,
        Read::Missing => ZoneState::Review,
        Read::Failed(_) => ZoneState::Unread,
    }
}

fn judge_zones(
    id: &'static str,
    service: Option<bool>,
    port: Option<bool>,
    zones: Option<&Zones>,
    states: impl Fn(&Zone) -> ZoneState,
    controller: bool,
    key: &'static str,
) -> Finding {
    match service {
        None => return unreadable(id, "servicesUnreadable"),
        Some(false) => return not_provided(id, port, Status::Good),
        Some(true) => {}
    }
    let Some(zones) = zones else {
        return unreadable(id, "registryUnreadable");
    };
    let Zones { list, truncated } = zones;
    let states: Vec<_> = list.iter().map(|zone| (zone, states(zone))).collect();
    let open: Vec<String> = states
        .iter()
        .filter(|(_, state)| *state == ZoneState::Open)
        .map(|(zone, _)| zone.name.clone())
        .collect();
    let has = |wanted| states.iter().any(|(_, state)| *state == wanted);
    let unread = *truncated || has(ZoneState::Unread);
    let finding = if !open.is_empty() {
        Finding::new(id, Status::Vulnerable)
    } else if *truncated {
        unreadable(id, "listTruncated")
    } else if unread {
        unreadable(id, "registryUnreadable")
    } else if has(ZoneState::Review) || controller {
        // A domain controller keeps zones in the directory too.
        manual(id, "dnsZonesNeedReview")
    } else {
        Finding::new(id, Status::Good)
    };
    let finding = finding
        .fact(count("dnsZones", list.len()))
        .fact(Fact::sensitive(key, FactValue::List(open)));
    if unread { finding.partial() } else { finding }
}

fn judge_zone_transfer(
    service: Option<bool>,
    port: Option<bool>,
    zones: Option<&Zones>,
    controller: bool,
) -> Finding {
    let states = |zone: &Zone| zone_state(zone, &[1, 2], transfer_state, &zone.transfer);
    judge_zones(
        "W-25",
        service,
        port,
        zones,
        states,
        controller,
        "openTransferZones",
    )
}

fn judge_dynamic_update(
    service: Option<bool>,
    port: Option<bool>,
    zones: Option<&Zones>,
    controller: bool,
) -> Finding {
    // Only a primary zone accepts updates.
    let states = |zone: &Zone| zone_state(zone, &[1], update_state, &zone.update);
    judge_zones(
        "W-32",
        service,
        port,
        zones,
        states,
        controller,
        "dynamicUpdateZones",
    )
}

// ----- W-29 to W-31: SNMP -----

const SNMP: &str = r"SYSTEM\CurrentControlSet\Services\SNMP\Parameters";
const SNMP_POLICY: &str = r"SOFTWARE\Policies\SNMP\Parameters";

#[derive(Debug, Clone, Copy)]
struct Communities {
    count: u32,
    /// `public` or `private` is among them.
    default: bool,
    policy: bool,
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(path: &str) -> Read<Key> {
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
    match code.0 {
        0 => Read::Value(Key(key)),
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
        2 | 3 => Read::Missing,
        other => Read::Failed(other),
    }
}

/// How many values a key has, without reading any.
fn value_count(path: &str) -> Read<u32> {
    let key = match open(path) {
        Read::Value(key) => key,
        Read::Missing => return Read::Missing,
        Read::Failed(code) => return Read::Failed(code),
    };
    let mut count = 0u32;
    let code = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut count),
            None,
            None,
            None,
            None,
        )
    };
    if code == ERROR_SUCCESS {
        Read::Value(count)
    } else {
        Read::Failed(code.0)
    }
}

fn is_default_community(text: &[u16]) -> bool {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    ["public", "private"].iter().any(|word| {
        end == word.len()
            && text[..end].iter().zip(word.bytes()).all(|(&unit, byte)| {
                u8::try_from(unit).is_ok_and(|u| u.eq_ignore_ascii_case(&byte))
            })
    })
}

fn wipe<T: Copy + Default>(buffer: &mut [T]) {
    for item in buffer {
        unsafe { std::ptr::write_volatile(item, T::default()) };
    }
}

/// Group policy stores community strings as value data, so each is compared in
/// place and overwritten.
fn policy_has_default(path: &str) -> Result<bool, ()> {
    let Read::Value(key) = open(path) else {
        return Err(());
    };
    let mut found = false;
    for index in 0..256 {
        let mut name = [0u16; 260];
        let mut length = name.len() as u32;
        let mut data = [0u16; 260];
        let mut size = std::mem::size_of_val(&data) as u32;
        let code = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        found |=
            code == ERROR_SUCCESS && (is_default_community(&name) || is_default_community(&data));
        wipe(&mut name);
        wipe(&mut data);
        if code == ERROR_NO_MORE_ITEMS {
            return Ok(found);
        }
        if code != ERROR_SUCCESS {
            break;
        }
    }
    Err(())
}

/// The strings themselves are never kept: only how many, and whether a default
/// one is among them.
fn read_communities() -> Result<Communities, ()> {
    let policy = format!(r"{SNMP_POLICY}\ValidCommunities");
    match value_count(&policy) {
        Read::Value(0) | Read::Missing => {}
        Read::Value(count) => {
            return Ok(Communities {
                count,
                default: policy_has_default(&policy)?,
                policy: true,
            });
        }
        Read::Failed(_) => return Err(()),
    }
    let local = format!(r"{SNMP}\ValidCommunities");
    let count = value_count(&local).or_default(0).map_err(drop)?;
    let mut default = false;
    // A community is the value's name, so asking for the name reads nothing else.
    for word in ["public", "private"] {
        match registry::present(&local, word) {
            Read::Value(()) => default = true,
            Read::Missing => {}
            Read::Failed(_) => return Err(()),
        }
    }
    Ok(Communities {
        count,
        default,
        policy: false,
    })
}

/// How many hosts may send requests; none listed means any host.
fn read_managers() -> Result<u32, ()> {
    match value_count(&format!(r"{SNMP_POLICY}\PermittedManagers")) {
        Read::Value(0) | Read::Missing => {}
        Read::Value(count) => return Ok(count),
        Read::Failed(_) => return Err(()),
    }
    value_count(&format!(r"{SNMP}\PermittedManagers"))
        .or_default(0)
        .map_err(drop)
}

/// Not running is good for all three SNMP items.
fn snmp(id: &'static str, service: Option<bool>) -> Result<(), Finding> {
    match service {
        None => Err(unreadable(id, "servicesUnreadable")),
        Some(false) => Err(Finding::new(id, Status::Good)),
        Some(true) => Ok(()),
    }
}

fn judge_snmp_use(service: Option<bool>, communities: &Result<Communities, ()>) -> Finding {
    if let Err(finding) = snmp("W-29", service) {
        return finding;
    }
    let finding = manual("W-29", "snmpNecessityNeedsReview");
    match communities {
        Ok(c) => finding.fact(count("communityCount", c.count as usize)),
        Err(()) => finding.partial(),
    }
}

fn judge_communities(service: Option<bool>, communities: &Result<Communities, ()>) -> Finding {
    if let Err(finding) = snmp("W-30", service) {
        return finding;
    }
    let Ok(communities) = communities else {
        return unreadable("W-30", "registryUnreadable");
    };
    let status = if communities.default {
        Status::Vulnerable
    } else {
        Status::Good
    };
    Finding::new("W-30", status)
        .fact(count("communityCount", communities.count as usize))
        .fact(flag("defaultCommunity", communities.default))
        .fact(flag("communityPolicy", communities.policy))
}

fn judge_managers(service: Option<bool>, managers: Result<u32, ()>) -> Finding {
    if let Err(finding) = snmp("W-31", service) {
        return finding;
    }
    match managers {
        Ok(hosts) => {
            let status = if hosts == 0 {
                Status::Vulnerable
            } else {
                Status::Good
            };
            Finding::new("W-31", status).fact(count("permittedManagers", hosts as usize))
        }
        Err(()) => unreadable("W-31", "registryUnreadable"),
    }
}

// ----- W-33: banners -----

struct Web {
    http: Option<bool>,
    smtp: Option<bool>,
    other_http: Option<bool>,
    other_smtp: Option<bool>,
}

fn judge_banners(web: &Web, ftp: &Ftp) -> Finding {
    let mut unread = false;
    let mut review = None;
    let mut shown = None;
    for (service, other) in [
        (web.http, web.other_http),
        (web.smtp, web.other_smtp),
        (ftp.service, ftp.listener),
    ] {
        match (service, other) {
            (Some(false), Some(true)) => review = Some("otherProductListening"),
            (None, _) | (Some(false), None) => unread = true,
            _ => {}
        }
    }
    // A site's web.config and rewrite rules also shape HTTP headers, and SMTP
    // keeps its greeting in the old metabase.
    if web.http == Some(true) || web.smtp == Some(true) {
        review = Some("webBannerNeedsReview");
    }
    if ftp.service == Some(true) {
        match ftp.config {
            Some(config) if !config.ftp_sites.is_empty() => {
                shown = Some(config.ftp_sites.iter().filter(|s| !s.hide_banner).count());
            }
            Some(_) => review = Some("iisConfigNeedsReview"),
            None => unread = true,
        }
    }
    let finding = if shown.is_some_and(|n| n > 0) {
        Finding::new("W-33", Status::Vulnerable)
    } else if unread {
        unreadable("W-33", "iisConfigUnreadable")
    } else if let Some(reason) = review {
        manual("W-33", reason)
    } else {
        Finding::new("W-33", Status::Good)
    };
    let mut finding = finding;
    for (key, state) in [
        ("webServer", web.http),
        ("ftpServer", ftp.service),
        ("smtpServer", web.smtp),
    ] {
        if let Some(state) = state {
            finding = finding.fact(flag(key, state));
        }
    }
    if let Some(number) = shown {
        finding = finding.fact(count("ftpBannerSites", number));
    }
    if let (Some(true), Some(config)) = (web.http, ftp.config) {
        finding = finding
            .fact(flag("serverHeaderRemoved", config.server_header_removed))
            .fact(flag("poweredByHeader", config.powered_by_header));
    }
    if unread { finding.partial() } else { finding }
}

// ----- W-34: Telnet -----

/// `SecurityMechanism`: 2 NTLM, 4 password, 6 both.
fn judge_telnet(service: Option<bool>, port: Option<bool>, method: Read<u32>) -> Finding {
    match service {
        None => return unreadable("W-34", "servicesUnreadable"),
        Some(false) => return not_provided("W-34", port, Status::Good),
        Some(true) => {}
    }
    let finding = match method {
        Read::Value(2) => Finding::new("W-34", Status::Good),
        Read::Value(4 | 6) => Finding::new("W-34", Status::Vulnerable),
        Read::Value(_) | Read::Missing => manual("W-34", "telnetAuthUnknown"),
        Read::Failed(_) => return unreadable("W-34", "registryUnreadable"),
    };
    match method {
        Read::Value(value) => finding.fact(count("telnetAuth", value as usize)),
        _ => finding,
    }
}

#[cfg(test)]
mod tests {
    use super::super::service::{Grants, Share};
    use super::*;

    const CONFIG: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- a > b -->
<configuration>
  <system.applicationHost>
    <sites>
      <site name="Web" id="1">
        <bindings><binding protocol="http" bindingInformation="*:80:" /></bindings>
      </site>
      <site name="Files" id="2">
        <application path="/">
          <virtualDirectory path="/" physicalPath="%SystemDrive%\inetpub\ftproot" />
        </application>
        <bindings><binding protocol="ftp" bindingInformation="*:21:" /></bindings>
        <ftpServer>
          <security>
            <ssl controlChannelPolicy="SslAllow" />
            <authentication><anonymousAuthentication enabled="true" /></authentication>
          </security>
        </ftpServer>
      </site>
      <site name="Locked" id="3">
        <bindings><binding protocol="ftp" bindingInformation="*:990:" /></bindings>
      </site>
      <siteDefaults>
        <ftpServer><messages suppressDefaultBanner="true" /></ftpServer>
      </siteDefaults>
    </sites>
  </system.applicationHost>
  <system.webServer>
    <httpProtocol><customHeaders><add name="X-Powered-By" value="ASP.NET" /></customHeaders></httpProtocol>
  </system.webServer>
  <location path="Locked">
    <system.ftpServer><security><ipSecurity allowUnlisted="false" /></security></system.ftpServer>
  </location>
</configuration>"#;

    #[test]
    fn ftp_sites_take_site_default_and_location_settings() {
        let config = iis_config(CONFIG).unwrap();
        assert_eq!(config.ftp_sites.len(), 2);
        let (files, locked) = (&config.ftp_sites[0], &config.ftp_sites[1]);
        assert_eq!(files.control_tls, "SslAllow");
        assert_eq!(files.data_tls, "SslRequire");
        assert!(files.anonymous && files.hide_banner && files.allow_unlisted);
        assert_eq!(files.paths, [r"%SystemDrive%\inetpub\ftproot"]);
        assert_eq!(locked.control_tls, "SslRequire");
        assert!(!locked.anonymous && !locked.allow_unlisted);
        assert!(config.powered_by_header && !config.server_header_removed);
    }

    #[test]
    fn unreadable_shapes_of_the_configuration_are_refused() {
        assert!(iis_config("not xml").is_none());
        assert!(iis_config("<configuration><a></b></configuration>").is_none());
        let moved = CONFIG.replace("<httpProtocol>", "<httpProtocol configSource=\"x\">");
        assert!(iis_config(&moved).is_none());
    }

    fn site(control: &str, anonymous: bool, open: bool) -> FtpSite {
        FtpSite {
            control_tls: control.into(),
            data_tls: "SslRequire".into(),
            anonymous,
            hide_banner: true,
            allow_unlisted: open,
            folder_rules: false,
            paths: Vec::new(),
        }
    }

    fn config(sites: Vec<FtpSite>) -> IisConfig {
        IisConfig {
            ftp_sites: sites,
            server_header_removed: false,
            powered_by_header: true,
        }
    }

    fn ftp(service: Option<bool>, listener: bool, config: Option<&IisConfig>) -> Ftp<'_> {
        Ftp {
            service,
            listener: Some(listener),
            config,
        }
    }

    #[test]
    fn ftp_items_follow_the_service_the_port_and_the_sites() {
        let plain = config(vec![site("SslAllow", false, true)]);
        let secure = config(vec![site("SslRequire", false, false)]);
        let partly = config(vec![site("SslRequireCredentialsOnly", false, false)]);
        let status = |f: &Ftp| judge_plain_ftp(f).status;
        assert_eq!(status(&ftp(Some(false), false, None)), Status::Good);
        assert_eq!(status(&ftp(Some(false), true, None)), Status::Manual);
        assert_eq!(status(&ftp(Some(true), true, None)), Status::Unreadable);
        assert_eq!(status(&ftp(None, false, None)), Status::Unreadable);
        assert_eq!(
            status(&ftp(Some(true), true, Some(&plain))),
            Status::Vulnerable
        );
        assert_eq!(status(&ftp(Some(true), true, Some(&secure))), Status::Good);
        assert_eq!(
            status(&ftp(Some(true), true, Some(&partly))),
            Status::Manual
        );

        let absent = ftp(Some(false), false, None);
        assert_eq!(judge_ftp_addresses(&absent).status, Status::NotApplicable);
        assert_eq!(
            judge_ftp_directories(&absent, &Folders::default()).status,
            Status::NotApplicable
        );
        let open = ftp(Some(true), true, Some(&plain));
        assert_eq!(judge_ftp_addresses(&open).status, Status::Vulnerable);
        let folder = |everyone| Folders {
            checked: vec![("d".to_string(), everyone)],
            truncated: false,
        };
        let directory = |everyone| judge_ftp_directories(&open, &folder(everyone)).status;
        assert_eq!(directory(Some(true)), Status::Vulnerable);
        assert_eq!(directory(Some(false)), Status::Good);
        assert_eq!(directory(None), Status::Unreadable);
        assert_eq!(
            judge_ftp_directories(&open, &Folders::default()).status,
            Status::Manual
        );
    }

    fn closed() -> Anonymous {
        Anonymous {
            smb: Some(true),
            restrict_null_sessions: Read::Missing,
            null_session_shares: Read::Missing,
            anonymous_share: Some(false),
            nfs: Some(false),
            tftp: Some(false),
            other: Some(false),
        }
    }

    #[test]
    fn anonymous_smb_is_judged_without_any_role() {
        let none = ftp(Some(false), false, None);
        let status = |shared: &Anonymous| judge_anonymous(&none, shared).status;
        assert_eq!(status(&closed()), Status::Good);
        let mut open = closed();
        open.restrict_null_sessions = Read::Value(0);
        assert_eq!(status(&open), Status::Vulnerable);
        let mut listed = closed();
        listed.null_session_shares = Read::Value(vec!["x".into()]);
        assert_eq!(status(&listed), Status::Vulnerable);
        let mut unread = closed();
        unread.anonymous_share = None;
        assert_eq!(status(&unread), Status::Unreadable);
        let mut off = closed();
        off.smb = Some(false);
        off.restrict_null_sessions = Read::Value(0);
        assert_eq!(status(&off), Status::Good);
        let mut nfs = closed();
        nfs.nfs = Some(true);
        assert_eq!(status(&nfs), Status::Manual);
        let anonymous = config(vec![site("SslRequire", true, false)]);
        let running = ftp(Some(true), true, Some(&anonymous));
        assert_eq!(
            judge_anonymous(&running, &closed()).status,
            Status::Vulnerable
        );
    }

    #[test]
    fn anonymous_logon_is_looked_for_on_general_shares_only() {
        let share = |kind, permissions| Share {
            name: "s".into(),
            kind,
            permissions,
        };
        let anonymous = Permissions::Known(Grants {
            everyone: false,
            anonymous: true,
        });
        let listed = |shares| Shares::Read {
            shares,
            truncated: false,
        };
        assert_eq!(
            anonymous_share(&listed(vec![share(0, anonymous)])),
            Some(true)
        );
        assert_eq!(
            anonymous_share(&listed(vec![share(3, anonymous)])),
            Some(false)
        );
        assert_eq!(
            anonymous_share(&listed(vec![share(0, Permissions::NotRead)])),
            None
        );
        assert_eq!(anonymous_share(&Shares::Failed), None);
    }

    fn zone(kind: u32, directory: u32, transfer: Read<u32>, update: Read<u32>) -> Zone {
        Zone {
            name: "z".into(),
            kind: Read::Value(kind),
            directory: Read::Value(directory),
            transfer,
            update,
        }
    }

    fn all(list: Vec<Zone>) -> Zones {
        Zones {
            list,
            truncated: false,
        }
    }

    #[test]
    fn open_transfer_and_any_dynamic_update_are_vulnerable() {
        let transfer = |list: Vec<Zone>| {
            judge_zone_transfer(Some(true), Some(true), Some(&all(list)), false).status
        };
        let update = |list: Vec<Zone>| {
            judge_dynamic_update(Some(true), Some(true), Some(&all(list)), false).status
        };
        let at = |value| zone(1, 0, Read::Value(value), Read::Value(value));
        assert_eq!(transfer(vec![at(0)]), Status::Vulnerable);
        for allowed in 1..=3 {
            assert_eq!(transfer(vec![at(allowed)]), Status::Good);
        }
        assert_eq!(update(vec![at(0)]), Status::Good);
        assert_eq!(update(vec![at(1)]), Status::Vulnerable);
        assert_eq!(update(vec![at(2)]), Status::Vulnerable);
        let directory = zone(1, 1, Read::Missing, Read::Missing);
        assert_eq!(transfer(vec![directory]), Status::Manual);
        let secondary = zone(2, 0, Read::Value(3), Read::Value(1));
        assert_eq!(update(vec![secondary]), Status::Good);
        let denied = zone(1, 0, Read::Failed(5), Read::Failed(5));
        assert_eq!(transfer(vec![denied]), Status::Unreadable);
        assert_eq!(transfer(Vec::new()), Status::Good);
        let none = all(Vec::new());
        let status = |service, port, zones, controller| {
            judge_zone_transfer(service, port, zones, controller).status
        };
        assert_eq!(status(Some(false), Some(false), None, false), Status::Good);
        assert_eq!(status(Some(false), Some(true), None, false), Status::Manual);
        assert_eq!(status(Some(false), None, None, false), Status::Unreadable);
        assert_eq!(
            status(Some(true), Some(true), None, false),
            Status::Unreadable
        );
        assert_eq!(
            status(Some(true), Some(true), Some(&none), true),
            Status::Manual
        );
    }

    #[test]
    fn a_served_root_zone_is_judged_and_the_hint_zone_is_not() {
        let transfer = |kind| {
            let zones = zones_from(vec![".".into()], |name| Zone {
                name,
                ..zone(kind, 0, Read::Value(0), Read::Value(0))
            });
            judge_zone_transfer(Some(true), Some(true), Some(&zones), false)
        };
        assert_eq!(transfer(1).status, Status::Vulnerable);
        assert_eq!(transfer(0).status, Status::Good);
    }

    #[test]
    fn zones_past_the_limit_are_not_good() {
        let judge = |count| {
            let names = (0..count).map(|i: usize| i.to_string()).collect();
            let zones = zones_from(names, |name| Zone {
                name,
                ..zone(1, 0, Read::Value(3), Read::Value(0))
            });
            judge_zone_transfer(Some(true), Some(true), Some(&zones), false)
        };
        assert_eq!(judge(MAX_ZONES).status, Status::Good);
        let cut = judge(MAX_ZONES + 1);
        assert_eq!(
            (cut.status, cut.partial, cut.reason),
            (Status::Unreadable, true, Some("listTruncated"))
        );
    }

    #[test]
    fn folders_past_the_limit_are_not_good() {
        let mut sites = config(vec![site("SslRequire", false, false)]);
        let judge = |sites: &IisConfig| {
            let running = ftp(Some(true), true, Some(sites));
            judge_ftp_directories(&running, &folders(sites, |_| Some(false)))
        };
        sites.ftp_sites[0].paths = vec!["d".into(); MAX_FTP_FOLDERS];
        assert_eq!(judge(&sites).status, Status::Good);
        sites.ftp_sites[0].paths.push("e".into());
        let cut = judge(&sites);
        assert_eq!(
            (cut.status, cut.partial, cut.reason),
            (Status::Unreadable, true, Some("listTruncated"))
        );
    }

    #[test]
    fn shared_configuration_makes_the_local_file_worthless() {
        let folder = std::env::temp_dir().join(format!("goodgood-iis-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("applicationHost.config"), CONFIG).unwrap();
        let read = |redirection: Option<&str>| {
            let file = folder.join("redirection.config");
            match redirection {
                Some(section) => {
                    let text = format!("<configuration>{section}</configuration>");
                    std::fs::write(&file, text).unwrap();
                }
                None => {
                    let _ = std::fs::remove_file(&file);
                }
            }
            iis_config_in(&folder).is_some()
        };
        assert!(read(None));
        assert!(read(Some("<configurationRedirection />")));
        assert!(read(Some(
            r#"<configurationRedirection enabled="false" />"#
        )));
        assert!(!read(Some(
            r#"<configurationRedirection enabled="true" path="\\host\share" />"#
        )));
        assert!(!read(Some(r#"<configurationRedirection enabled="?" />"#)));
        assert!(!read(Some("<broken>")));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn snmp_items() {
        let communities = |default| {
            Ok(Communities {
                count: 1,
                default,
                policy: false,
            })
        };
        assert_eq!(judge_snmp_use(Some(false), &Err(())).status, Status::Good);
        assert_eq!(
            judge_snmp_use(Some(true), &communities(false)).status,
            Status::Manual
        );
        let status = |c: &Result<Communities, ()>| judge_communities(Some(true), c).status;
        assert_eq!(status(&communities(true)), Status::Vulnerable);
        assert_eq!(status(&communities(false)), Status::Good);
        assert_eq!(status(&Err(())), Status::Unreadable);
        assert_eq!(judge_managers(Some(true), Ok(0)).status, Status::Vulnerable);
        assert_eq!(judge_managers(Some(true), Ok(1)).status, Status::Good);
        assert_eq!(
            judge_managers(Some(true), Err(())).status,
            Status::Unreadable
        );
        assert_eq!(judge_managers(None, Ok(1)).status, Status::Unreadable);
        assert!(is_default_community(&[80, 85, 66, 76, 73, 67, 0]));
        assert!(!is_default_community(&[112, 117, 98, 0]));
    }

    #[test]
    fn iis_banner_and_telnet_items() {
        assert_eq!(judge_iis(&[("W3SVC", Some(false))]).status, Status::Good);
        assert_eq!(judge_iis(&[("W3SVC", Some(true))]).status, Status::Manual);
        assert_eq!(judge_iis(&[("W3SVC", None)]).status, Status::Unreadable);

        let web = |http, other| Web {
            http: Some(http),
            smtp: Some(false),
            other_http: Some(other),
            other_smtp: Some(false),
        };
        let none = ftp(Some(false), false, None);
        assert_eq!(
            judge_banners(&web(false, false), &none).status,
            Status::Good
        );
        assert_eq!(
            judge_banners(&web(false, true), &none).status,
            Status::Manual
        );
        assert_eq!(
            judge_banners(&web(true, true), &none).status,
            Status::Manual
        );
        let mut shown = config(vec![site("SslRequire", false, false)]);
        shown.ftp_sites[0].hide_banner = false;
        let running = ftp(Some(true), true, Some(&shown));
        assert_eq!(
            judge_banners(&web(false, false), &running).status,
            Status::Vulnerable
        );

        let telnet = |method| judge_telnet(Some(true), Some(true), method).status;
        assert_eq!(telnet(Read::Value(2)), Status::Good);
        assert_eq!(telnet(Read::Value(6)), Status::Vulnerable);
        assert_eq!(telnet(Read::Missing), Status::Manual);
        assert_eq!(telnet(Read::Failed(5)), Status::Unreadable);
        assert_eq!(
            judge_telnet(Some(false), Some(false), Read::Missing).status,
            Status::Good
        );
    }

    #[test]
    fn a_missing_port_table_leaves_the_ports_unread() {
        let ports = Listeners::from(None).on(&[21], &[], None);
        assert_eq!(ports, None);
        let unknown = Ftp {
            service: Some(false),
            listener: ports,
            config: None,
        };
        assert_eq!(judge_plain_ftp(&unknown).status, Status::Unreadable);
    }

    #[test]
    fn a_stopped_service_of_unknown_start_type_is_not_taken_as_unused() {
        let stopped = ServiceState::Stopped { disabled: false };
        assert_eq!(serving(stopped, None), None);
        let iis = [("W3SVC", serving(stopped, None))];
        assert_eq!(judge_iis(&iis).status, Status::Unreadable);
    }

    #[test]
    fn a_manual_service_counts_only_while_it_runs() {
        let stopped = ServiceState::Stopped { disabled: false };
        assert_eq!(serving(ServiceState::Running, None), Some(true));
        assert_eq!(serving(stopped, Some("manual")), Some(false));
        assert_eq!(serving(stopped, Some("auto")), Some(true));
        assert_eq!(serving(ServiceState::Absent, None), Some(false));
        assert_eq!(serving(ServiceState::Unreadable, None), None);
        assert_eq!(any([Some(false), None]), None);
        assert_eq!(any([None, Some(true)]), Some(true));
    }
}
