//! What every check needs to know about this Windows, read once per run.

use serde::Serialize;
use windows::Win32::NetworkManagement::NetManagement::{
    NETSETUP_JOIN_STATUS, NetApiBufferFree, NetGetJoinInformation, NetSetupDomainName,
};
use windows::core::{PCWSTR, PWSTR};

use super::Profile;
use super::registry::{self, Read};
use crate::services::{ServiceCatalog, ServiceInfo};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    pub name: String,
    pub build: u32,
    pub revision: u32,
    pub server_core: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Domain {
    Standalone,
    Member,
    Controller,
    Unknown,
}

/// What the service control manager says of one service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ServiceState {
    Absent,
    Running,
    /// Not running; whether Windows or a user may still start it.
    Stopped {
        disabled: bool,
    },
    Unreadable,
}

pub(super) struct Context {
    pub profile: Profile,
    pub os: OsInfo,
    pub domain: Domain,
    pub elevated: bool,
    /// `None` when the service list could not be read.
    pub services: Option<Vec<ServiceInfo>>,
}

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const PRODUCT: &str = r"SYSTEM\CurrentControlSet\Control\ProductOptions";

impl Context {
    pub fn read(profile: Option<Profile>) -> Self {
        // WinNT, ServerNT or LanmanNT (a domain controller).
        let product = match registry::text(PRODUCT, "ProductType") {
            Read::Value(product) => product,
            _ => String::new(),
        };
        let controller = product.eq_ignore_ascii_case("LanmanNT");
        let server = controller || product.eq_ignore_ascii_case("ServerNT");
        Self {
            profile: profile.unwrap_or(if server { Profile::Server } else { Profile::Pc }),
            os: os_info(server),
            domain: if controller {
                Domain::Controller
            } else {
                joined()
            },
            elevated: crate::privilege::is_elevated(),
            services: ServiceCatalog::default().list().ok(),
        }
    }

    pub fn service(&self, name: &str) -> ServiceState {
        let Some(services) = &self.services else {
            return ServiceState::Unreadable;
        };
        match services
            .iter()
            .find(|service| service.name.eq_ignore_ascii_case(name))
        {
            None => ServiceState::Absent,
            Some(service) if service.state == "stopped" => ServiceState::Stopped {
                disabled: service.start_type == Some("disabled"),
            },
            Some(_) => ServiceState::Running,
        }
    }
}

fn os_info(server: bool) -> OsInfo {
    let text = |name| match registry::text(VERSION, name) {
        Read::Value(value) => value,
        _ => String::new(),
    };
    let build = text("CurrentBuildNumber").parse().unwrap_or(0);
    let mut name = text("ProductName");
    // Windows 11 still calls itself Windows 10 here.
    if !server && build >= 22000 {
        name = name.replacen("Windows 10", "Windows 11", 1);
    }
    OsInfo {
        name,
        build,
        revision: match registry::number(VERSION, "UBR") {
            Read::Value(revision) => revision,
            _ => 0,
        },
        server_core: text("InstallationType").eq_ignore_ascii_case("Server Core"),
    }
}

fn joined() -> Domain {
    let mut name = PWSTR::null();
    let mut status = NETSETUP_JOIN_STATUS::default();
    let code = unsafe { NetGetJoinInformation(PCWSTR::null(), &mut name, &mut status) };
    if !name.is_null() {
        unsafe {
            NetApiBufferFree(Some(name.as_ptr().cast()));
        }
    }
    match (code, status) {
        (0, status) if status == NetSetupDomainName => Domain::Member,
        (0, _) => Domain::Standalone,
        _ => Domain::Unknown,
    }
}
