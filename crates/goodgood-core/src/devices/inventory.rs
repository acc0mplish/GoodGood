//! One shared view of the present devices for the device page, saved reports
//! and the console.
//!
//! The page, the CSV/HTML export and `--cli devices` all take their counts,
//! ordering and judgments from here so they cannot disagree. Reading the
//! operating system is separated from the pure [`build`] step, which tests
//! drive with fixed device lists and SMBIOS tables.

use serde::{Deserialize, Serialize};

use super::judge::{self, DeviceContext, Judgment, Outcome, Reason};
use super::ports::UsbPorts;
use super::{Device, DeviceKind, DeviceList, LinkReadStatus, PerformanceIdentity, PrivateText};
use crate::device_problems::{self, NO_PROBLEM, Problem};
use crate::smbios::{MemorySpeedNote, Smbios, VmKind};

/// Locale key for the advice shown with a problem code Microsoft does not
/// document.
pub const UNKNOWN_PROBLEM_CHECK_KEY: &str = "devices.problem.unknownCheck";

/// A problem code resolved to its localized explanation and advice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProblemInfo {
    pub code: u32,
    /// Locale key for what the code means.
    pub meaning_key: &'static str,
    /// Locale key for what to check.
    pub check_key: &'static str,
    /// False for code 0 and for a device the user disabled (code 22).
    pub is_error: bool,
    pub is_disabled: bool,
}

impl ProblemInfo {
    pub fn meaning(&self) -> String {
        crate::i18n::text(self.meaning_key)
    }

    pub fn check(&self) -> String {
        crate::i18n::text(self.check_key)
    }
}

/// A device with everything the three consumers need to render it the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedDevice {
    pub device: Device,
    pub problem: Option<ProblemInfo>,
    pub judgment: Option<Judgment>,
    pub wireless: bool,
    pub integrated_graphics: bool,
    pub virtual_machine: bool,
    /// Performance collector identifiers for page navigation; not saved or logged.
    pub performance: PerformanceIdentity,
}

impl ListedDevice {
    pub fn is_error(&self) -> bool {
        self.problem.is_some_and(|problem| problem.is_error)
    }

    pub fn is_disabled(&self) -> bool {
        self.problem.is_some_and(|problem| problem.is_disabled)
    }

    /// Software devices without a reported problem code are hidden by default.
    pub fn hidden_by_default(&self) -> bool {
        self.device.software && self.problem.is_none()
    }

    pub fn is_slow(&self) -> bool {
        self.judgment
            .is_some_and(|judgment| judgment.outcome == Outcome::Problem)
    }
}

/// Counts shared by the page, files and console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub total: usize,
    /// Software devices hidden by default (those with a problem code stay shown).
    pub software: usize,
    pub problems: usize,
    pub slow: usize,
    pub disabled: usize,
}

/// One read of the device list and SMBIOS table together with its counts.
#[derive(Clone, Debug)]
pub struct Inventory {
    pub devices: Vec<ListedDevice>,
    pub counts: Counts,
    pub links: LinkReadStatus,
    /// USB connectors; their `device` is a position in `devices`.
    pub ports: UsbPorts,
    pub smbios: Smbios,
    pub virtual_machine: Option<VmKind>,
}

/// Reads the devices, SMBIOS table and virtual machine state once.
pub fn read() -> Inventory {
    let list = super::list_detailed();
    let smbios = crate::smbios::read();
    let virtual_machine = smbios.virtual_machine();
    let mut inventory = build(list, smbios, virtual_machine);
    super::identity::attach(&mut inventory.devices);
    inventory
}

/// Builds the bundle from values already read. Pure so tests can supply
/// fixed device lists and SMBIOS tables.
pub fn build(list: DeviceList, smbios: Smbios, virtual_machine: Option<VmKind>) -> Inventory {
    let mut devices: Vec<(usize, ListedDevice)> = list
        .devices
        .into_iter()
        .map(|device| listed(device, virtual_machine))
        .enumerate()
        .collect();
    devices.sort_by(|(_, a), (_, b)| {
        sort_rank(a)
            .cmp(&sort_rank(b))
            .then_with(|| a.device.kind.cmp(&b.device.kind))
            .then_with(|| sort_name(a).cmp(&sort_name(b)))
    });
    // The connectors were read against the unsorted list.
    let mut moved = vec![0; devices.len()];
    for (position, (original, _)) in devices.iter().enumerate() {
        moved[*original] = position;
    }
    let mut ports = list.ports;
    for connector in &mut ports.connectors {
        connector.device = connector
            .device
            .and_then(|original| moved.get(original).copied());
    }
    let devices: Vec<ListedDevice> = devices.into_iter().map(|(_, device)| device).collect();
    let counts = Counts {
        total: devices.len(),
        software: devices
            .iter()
            .filter(|device| device.hidden_by_default())
            .count(),
        problems: devices.iter().filter(|device| device.is_error()).count(),
        slow: devices.iter().filter(|device| device.is_slow()).count(),
        disabled: devices.iter().filter(|device| device.is_disabled()).count(),
    };
    Inventory {
        devices,
        counts,
        links: list.links,
        ports,
        smbios,
        virtual_machine,
    }
}

fn listed(device: Device, virtual_machine: Option<VmKind>) -> ListedDevice {
    let problem = device.problem_code.and_then(problem_info);
    let wireless = device
        .description
        .as_deref()
        .is_some_and(judge::looks_wireless);
    let integrated_graphics = integrated_graphics(&device);
    let context = DeviceContext {
        wireless,
        integrated_graphics,
        virtual_machine: virtual_machine.is_some(),
    };
    let judgment = judge::judge_device(&device, &context);
    ListedDevice {
        device,
        problem,
        judgment,
        wireless,
        integrated_graphics,
        virtual_machine: virtual_machine.is_some(),
        performance: PerformanceIdentity::default(),
    }
}

/// Wraps screen-only private text when rebuilding a device from shown data.
pub fn private_text(value: String) -> PrivateText {
    PrivateText::new(value)
}

/// Resolves a Device Manager problem code for a saved or shown device list.
pub fn problem_info(code: u32) -> Option<ProblemInfo> {
    if code == NO_PROBLEM {
        return None;
    }
    let info = match device_problems::describe(code) {
        Some(Problem {
            meaning_key,
            check_key,
            is_error,
            ..
        }) => ProblemInfo {
            code,
            meaning_key,
            check_key,
            is_error,
            is_disabled: device_problems::is_disabled(code),
        },
        None => ProblemInfo {
            code,
            meaning_key: device_problems::UNKNOWN_KEY,
            check_key: UNKNOWN_PROBLEM_CHECK_KEY,
            is_error: device_problems::is_error(code),
            is_disabled: device_problems::is_disabled(code),
        },
    };
    Some(info)
}

/// Integrated graphics are claimed only from bus evidence: an Intel display
/// controller at PCI function 2:0, the same location the GPU collector checks
/// with its vendor ID. A name such as "Intel UHD Graphics" is not evidence on
/// its own, especially when the card reports no PCIe link.
fn integrated_graphics(device: &Device) -> bool {
    if device.kind != DeviceKind::Graphics {
        return false;
    }
    let Some(hardware_id) = device.hardware_id.as_deref() else {
        return false;
    };
    let upper = hardware_id.to_ascii_uppercase();
    if !upper.starts_with("PCI\\") || !upper.contains("VEN_8086") {
        return false;
    }
    let suffix = device
        .instance_id
        .as_str()
        .rsplit('\\')
        .next()
        .unwrap_or("");
    let Some(function) = suffix.rsplit('&').next() else {
        return false;
    };
    u8::from_str_radix(function, 16).ok() == Some(0x10)
}

fn sort_rank(device: &ListedDevice) -> u8 {
    if device.is_error() {
        0
    } else if device.is_slow() {
        1
    } else {
        2
    }
}

fn sort_name(device: &ListedDevice) -> String {
    device
        .device
        .description
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
}

/// Locale keys (meaning, check) for a slow-link judgment reason.
pub fn reason_keys(reason: Reason) -> (&'static str, &'static str) {
    match reason {
        Reason::PcieSlowerLink => (
            "devices.reason.pcieSlowerLink.meaning",
            "devices.reason.pcieSlowerLink.check",
        ),
        Reason::IdleLinkGeneration => (
            "devices.reason.idleLinkGeneration.meaning",
            "devices.reason.idleLinkGeneration.check",
        ),
        Reason::IntegratedGraphics => (
            "devices.reason.integratedGraphics.meaning",
            "devices.reason.integratedGraphics.check",
        ),
        Reason::WifiSingleLane => (
            "devices.reason.wifiSingleLane.meaning",
            "devices.reason.wifiSingleLane.check",
        ),
        Reason::UsbSplitHubUnconfirmed => (
            "devices.reason.usbSplitHubUnconfirmed.meaning",
            "devices.reason.usbSplitHubUnconfirmed.check",
        ),
        Reason::UsbPortLimit => (
            "devices.reason.usbPortLimit.meaning",
            "devices.reason.usbPortLimit.check",
        ),
        Reason::UsbCauseUnknown => (
            "devices.reason.usbCauseUnknown.meaning",
            "devices.reason.usbCauseUnknown.check",
        ),
        Reason::LinkNotReported => (
            "devices.reason.linkNotReported.meaning",
            "devices.reason.linkNotReported.check",
        ),
        Reason::LinkIncomplete => (
            "devices.reason.linkIncomplete.meaning",
            "devices.reason.linkIncomplete.check",
        ),
        Reason::VirtualMachine => (
            "devices.reason.virtualMachine.meaning",
            "devices.reason.virtualMachine.check",
        ),
        Reason::InsufficientEvidence => (
            "devices.reason.insufficientEvidence.meaning",
            "devices.reason.insufficientEvidence.check",
        ),
    }
}

/// Locale keys (meaning, check) for a memory speed note. The existing
/// `devices.memory.note.*` keys supply the meaning; the checks sit beside them.
pub fn memory_note_keys(note: MemorySpeedNote) -> (&'static str, &'static str) {
    match note {
        MemorySpeedNote::BaseSpeed => (
            "devices.memory.note.baseSpeed",
            "devices.memory.note.baseSpeedCheck",
        ),
        MemorySpeedNote::BelowRated => (
            "devices.memory.note.belowRated",
            "devices.memory.note.belowRatedCheck",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::ports::UsbConnector;
    use crate::devices::{DeviceBus, DriverInfo, LinkSpeed, PrivateText, UsbPairing};
    use crate::smbios::detect_virtual_machine;

    fn device(
        kind: DeviceKind,
        bus: DeviceBus,
        description: &str,
        problem_code: Option<u32>,
        software: bool,
    ) -> Device {
        Device {
            group: 0,
            kind,
            bus,
            display_name: Some(PrivateText::new("Hong의 이어폰".to_owned())),
            manufacturer: Some("Contoso".to_owned()),
            description: Some(description.to_owned()),
            hardware_id: Some("USB\\VID_045E&PID_0825".to_owned()),
            parent: Some(PrivateText::new(
                "USB\\VID_045E&PID_0825\\PARENTSERIAL".to_owned(),
            )),
            instance_id: PrivateText::new("USB\\VID_045E&PID_0825\\SERIAL1234".to_owned()),
            problem_code,
            software,
            driver: Some(DriverInfo {
                service: Some("example".to_owned()),
                version: Some("1.0".to_owned()),
                date: Some("2024-01-01".to_owned()),
                provider: Some("Contoso".to_owned()),
                inf: Some("example.inf".to_owned()),
            }),
            link: None,
        }
    }

    fn build_devices(devices: Vec<Device>, vm: Option<VmKind>) -> Inventory {
        build(
            DeviceList {
                devices,
                links: LinkReadStatus::Complete,
                ports: UsbPorts::default(),
            },
            Smbios::default(),
            vm,
        )
    }

    #[test]
    fn sorts_errors_then_slow_links_then_the_rest_by_kind_and_name() {
        let mut slow = device(
            DeviceKind::Storage,
            DeviceBus::Usb,
            "Slow Disk",
            Some(0),
            false,
        );
        slow.link = Some(super::super::DeviceLink {
            current: Some(LinkSpeed::Usb { mbps: 480 }),
            maximum: Some(LinkSpeed::Usb { mbps: 5_000 }),
            port_maximum: Some(LinkSpeed::Usb { mbps: 480 }),
            usb_pairing: Some(UsbPairing::Single),
        });
        let inventory = build_devices(
            vec![
                device(DeviceKind::Mouse, DeviceBus::Usb, "Mouse", Some(0), false),
                slow,
                device(
                    DeviceKind::Storage,
                    DeviceBus::Usb,
                    "Failing Disk",
                    Some(10),
                    false,
                ),
                device(
                    DeviceKind::Speaker,
                    DeviceBus::Other,
                    "Zeta",
                    Some(0),
                    false,
                ),
                device(
                    DeviceKind::Speaker,
                    DeviceBus::Other,
                    "Alpha",
                    Some(0),
                    false,
                ),
            ],
            None,
        );
        let names: Vec<&str> = inventory
            .devices
            .iter()
            .map(|listed| listed.device.description.as_deref().unwrap())
            .collect();
        assert_eq!(
            names,
            ["Failing Disk", "Slow Disk", "Mouse", "Alpha", "Zeta"]
        );
        assert_eq!(
            inventory.counts,
            Counts {
                total: 5,
                software: 0,
                problems: 1,
                slow: 1,
                disabled: 0,
            }
        );
    }

    #[test]
    fn connectors_point_at_the_sorted_list() {
        let connector = |device| UsbConnector {
            hub: 0,
            port: 1,
            companion_hub: None,
            companion_port: None,
            maximum: None,
            type_c: false,
            user_connectable: true,
            in_use: true,
            device,
            confirmed: true,
        };
        let disk = |name, code| device(DeviceKind::Storage, DeviceBus::Usb, name, code, false);
        let inventory = build(
            DeviceList {
                devices: vec![disk("Working", Some(0)), disk("Failing", Some(10))],
                links: LinkReadStatus::Complete,
                ports: UsbPorts {
                    connectors: vec![connector(Some(1)), connector(Some(0)), connector(None)],
                    empty: 0,
                    unconfirmed: 0,
                },
            },
            Smbios::default(),
            None,
        );
        let found: Vec<Option<&str>> = inventory
            .ports
            .connectors
            .iter()
            .map(|connector| {
                inventory.devices[connector.device?]
                    .device
                    .description
                    .as_deref()
            })
            .collect();
        assert_eq!(found, [Some("Failing"), Some("Working"), None]);
    }

    #[test]
    fn software_with_a_problem_code_is_not_a_hidden_target() {
        let inventory = build_devices(
            vec![
                device(
                    DeviceKind::Other,
                    DeviceBus::Other,
                    "Software",
                    Some(0),
                    true,
                ),
                device(
                    DeviceKind::Other,
                    DeviceBus::Other,
                    "Broken software",
                    Some(10),
                    true,
                ),
                device(
                    DeviceKind::Other,
                    DeviceBus::Other,
                    "Disabled",
                    Some(22),
                    false,
                ),
            ],
            None,
        );
        assert_eq!(inventory.counts.total, 3);
        assert_eq!(inventory.counts.software, 1);
        assert_eq!(inventory.counts.problems, 1);
        assert_eq!(inventory.counts.disabled, 1);
        assert!(inventory.devices[0].is_error());
        let disabled = inventory
            .devices
            .iter()
            .find(|listed| listed.device.description.as_deref() == Some("Disabled"))
            .unwrap();
        assert!(disabled.is_disabled());
        assert!(!disabled.is_error());
        assert!(!disabled.hidden_by_default());
    }

    #[test]
    fn software_is_hidden_but_problem_code_22_is_counted_separately() {
        let inventory = build_devices(
            vec![device(
                DeviceKind::Other,
                DeviceBus::Usb,
                "Bad",
                Some(22),
                false,
            )],
            None,
        );
        assert_eq!(inventory.counts.problems, 0);
        assert_eq!(inventory.counts.disabled, 1);
        assert_eq!(inventory.devices[0].problem.unwrap().code, 22);
    }

    #[test]
    fn unknown_problem_codes_have_a_fallback_and_are_errors() {
        let inventory = build_devices(
            vec![device(
                DeviceKind::Other,
                DeviceBus::Other,
                "Mystery",
                Some(999),
                false,
            )],
            None,
        );
        let problem = inventory.devices[0].problem.unwrap();
        assert_eq!(problem.meaning_key, device_problems::UNKNOWN_KEY);
        assert_eq!(problem.check_key, UNKNOWN_PROBLEM_CHECK_KEY);
        assert!(problem.is_error);
        assert_eq!(inventory.counts.problems, 1);
    }

    #[test]
    fn only_an_outcome_problem_counts_as_a_slow_link() {
        let note = device(
            DeviceKind::Graphics,
            DeviceBus::Pcie,
            "Graphics",
            Some(0),
            false,
        );
        let mut slow = device(DeviceKind::Storage, DeviceBus::Usb, "Disk", Some(0), false);
        slow.link = Some(super::super::DeviceLink {
            current: Some(LinkSpeed::Usb { mbps: 480 }),
            maximum: Some(LinkSpeed::Usb { mbps: 5_000 }),
            port_maximum: Some(LinkSpeed::Usb { mbps: 480 }),
            usb_pairing: Some(UsbPairing::Single),
        });
        let inventory = build_devices(vec![note, slow], None);
        assert_eq!(inventory.counts.slow, 1);
        let judged = inventory
            .devices
            .iter()
            .find(|listed| listed.is_slow())
            .unwrap();
        assert_eq!(judged.judgment.unwrap().outcome, Outcome::Problem);
        assert_eq!(judged.judgment.unwrap().reason, Reason::UsbPortLimit);
    }

    #[test]
    fn partial_link_reads_and_virtual_machines_are_recorded() {
        let smbios = Smbios {
            system: crate::smbios::System {
                manufacturer: "Microsoft Corporation".to_owned(),
                product: "Virtual Machine".to_owned(),
                ..Default::default()
            },
            ..Default::default()
        };
        let vm = detect_virtual_machine(&smbios, crate::smbios::Hypervisor::default());
        let mut graphics = device(DeviceKind::Graphics, DeviceBus::Pcie, "GPU", Some(0), false);
        graphics.link = Some(super::super::DeviceLink {
            current: Some(LinkSpeed::Pcie {
                generation: 1,
                lanes: 16,
            }),
            maximum: Some(LinkSpeed::Pcie {
                generation: 4,
                lanes: 16,
            }),
            port_maximum: None,
            usb_pairing: None,
        });
        let inventory = build(
            DeviceList {
                devices: vec![graphics],
                links: LinkReadStatus::Partial,
                ports: UsbPorts::default(),
            },
            smbios,
            vm,
        );
        assert_eq!(inventory.links, LinkReadStatus::Partial);
        assert_eq!(inventory.virtual_machine, Some(VmKind::HyperV));
        assert!(inventory.devices[0].virtual_machine);
        let judgment = inventory.devices[0].judgment.unwrap();
        assert_eq!(judgment.outcome, Outcome::NotJudged);
        assert_eq!(judgment.reason, Reason::VirtualMachine);
        assert_eq!(inventory.counts.slow, 0);
    }

    #[test]
    fn empty_smbios_and_devices_still_make_an_empty_bundle() {
        let inventory = build(
            DeviceList {
                devices: Vec::new(),
                links: LinkReadStatus::Unavailable,
                ports: UsbPorts::default(),
            },
            Smbios::default(),
            None,
        );
        assert_eq!(inventory.counts, Counts::default());
        assert_eq!(inventory.links, LinkReadStatus::Unavailable);
        assert!(inventory.devices.is_empty());
    }

    #[test]
    fn wireless_uses_the_description_and_integrated_graphics_needs_bus_evidence() {
        let wifi = device(
            DeviceKind::Network,
            DeviceBus::Pcie,
            "Intel Wi-Fi 6 AX200",
            Some(0),
            false,
        );
        let named_only = device(
            DeviceKind::Graphics,
            DeviceBus::Pcie,
            "Intel(R) UHD Graphics",
            Some(0),
            false,
        );
        let mut integrated = device(
            DeviceKind::Graphics,
            DeviceBus::Pcie,
            "Intel(R) Graphics",
            Some(0),
            false,
        );
        integrated.hardware_id = Some("PCI\\VEN_8086&DEV_4680".to_owned());
        integrated.instance_id =
            PrivateText::new("PCI\\VEN_8086&DEV_4680\\3&11583659&0&10".to_owned());
        let inventory = build_devices(vec![wifi, named_only, integrated], None);
        let wireless: Vec<_> = inventory
            .devices
            .iter()
            .map(|listed| (listed.wireless, listed.integrated_graphics))
            .collect();
        assert!(wireless.contains(&(true, false)));
        assert!(wireless.contains(&(false, false)));
        assert!(wireless.contains(&(false, true)));
    }

    #[test]
    fn live_read_counts_match_without_printing_names_or_ids() {
        let inventory = read();
        assert_eq!(inventory.counts.total, inventory.devices.len());
        let software = inventory
            .devices
            .iter()
            .filter(|listed| listed.hidden_by_default())
            .count();
        assert_eq!(inventory.counts.software, software);
        assert!(inventory.counts.problems <= inventory.counts.total);
        assert!(inventory.counts.slow <= inventory.counts.total);
        assert!(inventory.counts.disabled <= inventory.counts.total);
    }

    #[test]
    fn reason_and_memory_keys_exist_in_every_language() {
        let keys_for_all = |locale: &str, file: &str| -> serde_json::Value {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../locales")
                .join(locale)
                .join(file);
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let reasons = [
            Reason::PcieSlowerLink,
            Reason::IdleLinkGeneration,
            Reason::IntegratedGraphics,
            Reason::WifiSingleLane,
            Reason::UsbSplitHubUnconfirmed,
            Reason::UsbPortLimit,
            Reason::UsbCauseUnknown,
            Reason::LinkNotReported,
            Reason::LinkIncomplete,
            Reason::VirtualMachine,
            Reason::InsufficientEvidence,
        ];
        let notes = [MemorySpeedNote::BaseSpeed, MemorySpeedNote::BelowRated];
        for locale in [
            "ko-KR", "en-US", "es-ES", "de-DE", "ja-JP", "fr-FR", "ru-RU",
        ] {
            let catalog = keys_for_all(locale, "devices.json");
            let lookup = |key: &str| -> String {
                key.split('.')
                    .skip(1)
                    .try_fold(&catalog, |value, part| value.get(part))
                    .and_then(|value| value.as_str())
                    .unwrap_or_else(|| panic!("{locale} is missing {key}"))
                    .to_owned()
            };
            for reason in reasons {
                let (meaning, check) = reason_keys(reason);
                assert!(!lookup(meaning).is_empty());
                assert!(!lookup(check).is_empty());
            }
            for note in notes {
                let (meaning, check) = memory_note_keys(note);
                assert!(!lookup(meaning).is_empty());
                assert!(!lookup(check).is_empty());
            }
            assert!(!lookup(UNKNOWN_PROBLEM_CHECK_KEY).is_empty());
        }
    }
}
