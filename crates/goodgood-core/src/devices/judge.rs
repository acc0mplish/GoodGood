// Ported from Plugged (https://github.com/TriptoAfsin/plugged), commit ff614fd.
// Copyright (C) 2026 Plugged contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// Original: crates/plugged-core/src/speed.rs, crates/plugged-core/src/issues.rs,
// crates/plugged-core/src/notes.rs (link bandwidth comparison, slow-link
// judgments, and memory notes).
// Modified on 2026-12-28 for GoodGood: reason codes instead of English
// sentences, per devices-prd.md rules. Memory below rated is a note, virtual
// machines and unconfirmed USB split-hub pairings are not judged, and every
// rule is a pure function over simple inputs.

//! Slow-link judgments over reported values, without operating system calls.
//!
//! Results carry an outcome and a reason code only; the interface maps them to
//! localized sentences. When evidence is missing or ambiguous the result is
//! `NotJudged` rather than a guess.

use serde::{Deserialize, Serialize};

use super::{Device, DeviceBus, DeviceKind, DeviceLink, LinkSpeed, UsbPairing};

/// What the slow-link judgment concludes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Problem,
    Note,
    NotJudged,
}

/// Why the judgment reached its outcome. Codes are stable identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// PCIe link runs narrower or slower than it supports.
    PcieSlowerLink,
    /// Graphics and network cards lower their PCIe generation while idle.
    IdleLinkGeneration,
    /// CPU integrated graphics take no PCIe slot or lanes.
    IntegratedGraphics,
    /// A Wi-Fi card on one PCIe 3.0+ lane loses nothing in practice.
    WifiSingleLane,
    /// Memory runs at its generation's base speed; XMP/EXPO is invisible here.
    MemoryAtBaseSpeed,
    /// Memory operates below the SMBIOS rated speed.
    MemoryBelowRated,
    /// A USB device's 2.0 and 3.x connections could not be confirmed as a pair.
    UsbSplitHubUnconfirmed,
    /// USB device supports 3.x and the port reports only 2.0 or lower.
    UsbPortLimit,
    /// USB device runs slower than it supports but the port is not the proven limit.
    UsbCauseUnknown,
    /// Windows reported no link values for the device.
    LinkNotReported,
    /// Only part of the current/maximum link values was reported.
    LinkIncomplete,
    /// Virtual machine: PCIe and memory speeds are not judged.
    VirtualMachine,
    /// Values are missing or do not fit the judgment.
    InsufficientEvidence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Judgment {
    pub outcome: Outcome,
    pub reason: Reason,
}

impl Judgment {
    fn problem(reason: Reason) -> Self {
        Self {
            outcome: Outcome::Problem,
            reason,
        }
    }

    fn note(reason: Reason) -> Self {
        Self {
            outcome: Outcome::Note,
            reason,
        }
    }

    fn not_judged(reason: Reason) -> Self {
        Self {
            outcome: Outcome::NotJudged,
            reason,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryGeneration {
    Ddr3,
    Ddr4,
    Ddr5,
    Other,
}

impl MemoryGeneration {
    /// Maps the SMBIOS kind string GoodGood already reads to a generation.
    pub fn from_name(name: Option<&str>) -> Self {
        match name.map(|value| value.trim().to_ascii_uppercase()) {
            Some(name) if name == "DDR3" => Self::Ddr3,
            Some(name) if name == "DDR4" => Self::Ddr4,
            Some(name) if name == "DDR5" => Self::Ddr5,
            _ => Self::Other,
        }
    }

    fn base_speed(self) -> Option<u32> {
        match self {
            Self::Ddr3 => Some(1333),
            Self::Ddr4 => Some(2133),
            Self::Ddr5 => Some(4800),
            Self::Other => None,
        }
    }
}

/// Memory inputs; the caller connects real SMBIOS values to these fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryInput {
    pub generation: MemoryGeneration,
    pub rated_mts: Option<u32>,
    pub operating_mts: Option<u32>,
    pub virtual_machine: bool,
}

/// Inputs for deciding whether a machine is a virtual machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VmInput<'a> {
    pub smbios_manufacturer: Option<&'a str>,
    pub smbios_product: Option<&'a str>,
    pub hypervisor_vendor: Option<&'a str>,
}

/// PCIe judgment inputs. `name` is kept for callers but never parsed for speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcieInput<'a> {
    pub name: &'a str,
    pub kind: DeviceKind,
    pub wireless: bool,
    pub integrated_graphics: bool,
    pub virtual_machine: bool,
    pub link: Option<DeviceLink>,
}

/// USB judgment inputs. `name` is kept for callers but never parsed for speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbInput<'a> {
    pub name: &'a str,
    pub link: Option<DeviceLink>,
}

/// Extra facts the caller knows when judging a listed device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceContext {
    pub wireless: bool,
    pub integrated_graphics: bool,
    pub virtual_machine: bool,
}

/// Judged bandwidth in Mbps for comparing two speeds of one bus.
pub fn bandwidth_mbps(speed: LinkSpeed) -> u64 {
    match speed {
        LinkSpeed::Usb { mbps } => u64::from(mbps),
        LinkSpeed::Pcie { generation, lanes } => pcie_lane_mbps(generation) * u64::from(lanes),
    }
}

/// PCIe per-lane bandwidth after 8b/10b (gen 1-2) or 128b/130b (gen 3+).
fn pcie_lane_mbps(generation: u32) -> u64 {
    match generation {
        1 => 2_000,
        2 => 4_000,
        3 => 7_877,
        4 => 15_754,
        5 => 31_508,
        6 => 63_015,
        7 => 126_031,
        _ => 0,
    }
}

fn pcie_parts(speed: LinkSpeed) -> Option<(u32, u32)> {
    match speed {
        LinkSpeed::Pcie { generation, lanes } if (1..=7).contains(&generation) && lanes > 0 => {
            Some((generation, lanes))
        }
        _ => None,
    }
}

fn usb_parts(speed: LinkSpeed) -> Option<u32> {
    match speed {
        LinkSpeed::Usb { mbps } if mbps > 0 => Some(mbps),
        _ => None,
    }
}

/// Judge a PCIe device's reported link (HW-05).
pub fn judge_pcie(input: &PcieInput<'_>) -> Option<Judgment> {
    let _ = input.name; // Speed comes only from reported values, never the name.
    if input.virtual_machine {
        return Some(Judgment::not_judged(Reason::VirtualMachine));
    }
    if input.integrated_graphics {
        return Some(Judgment::note(Reason::IntegratedGraphics));
    }
    let Some(link) = input.link else {
        return Some(Judgment::not_judged(Reason::LinkNotReported));
    };
    let (Some(current), Some(maximum)) = (link.current, link.maximum) else {
        return Some(Judgment::not_judged(Reason::LinkIncomplete));
    };
    let (Some((current_generation, current_lanes)), Some((maximum_generation, maximum_lanes))) =
        (pcie_parts(current), pcie_parts(maximum))
    else {
        return Some(Judgment::not_judged(Reason::InsufficientEvidence));
    };
    if bandwidth_mbps(current) >= bandwidth_mbps(maximum) {
        return None;
    }
    if input.wireless && current_lanes == 1 && current_generation >= 3 && maximum_lanes > 1 {
        return Some(Judgment::note(Reason::WifiSingleLane));
    }
    if matches!(input.kind, DeviceKind::Graphics | DeviceKind::Network)
        && current_lanes == maximum_lanes
        && current_generation < maximum_generation
    {
        return Some(Judgment::note(Reason::IdleLinkGeneration));
    }
    Some(Judgment::problem(Reason::PcieSlowerLink))
}

/// Judge a USB device's reported link and port support (HW-05).
pub fn judge_usb(input: &UsbInput<'_>) -> Option<Judgment> {
    let _ = input.name; // Speed comes only from reported values, never the name.
    let Some(link) = input.link else {
        return Some(Judgment::not_judged(Reason::LinkNotReported));
    };
    let (Some(current_speed), Some(maximum_speed)) = (link.current, link.maximum) else {
        return Some(Judgment::not_judged(Reason::LinkIncomplete));
    };
    let (Some(current), Some(maximum)) = (usb_parts(current_speed), usb_parts(maximum_speed))
    else {
        return Some(Judgment::not_judged(Reason::InsufficientEvidence));
    };
    if link.usb_pairing.unwrap_or(UsbPairing::Unconfirmed) == UsbPairing::Unconfirmed {
        return Some(Judgment::not_judged(Reason::UsbSplitHubUnconfirmed));
    }
    if maximum <= current {
        return None;
    }
    let port = link.port_maximum.and_then(usb_parts);
    let device_supports_3x = maximum >= 5_000;
    let port_lacks_3x = matches!(port, Some(speed) if speed < 5_000);
    if device_supports_3x && port_lacks_3x {
        Some(Judgment::problem(Reason::UsbPortLimit))
    } else {
        Some(Judgment::problem(Reason::UsbCauseUnknown))
    }
}

/// Judge a memory module's operating speed against its SMBIOS rated speed.
///
/// Per the device PRD, operating below rated is a note, not a problem: module
/// count or the CPU's memory limit can lower it, and fully populated server
/// slots may run this way normally.
pub fn judge_memory(input: &MemoryInput) -> Option<Judgment> {
    if input.virtual_machine {
        return Some(Judgment::not_judged(Reason::VirtualMachine));
    }
    let rated = input
        .rated_mts
        .map(|speed| correct_memory_speed(speed, input.generation));
    let operating = input
        .operating_mts
        .map(|speed| correct_memory_speed(speed, input.generation));
    let (Some(rated), Some(operating)) = (rated, operating) else {
        return Some(Judgment::not_judged(Reason::InsufficientEvidence));
    };
    if rated == 0 || operating == 0 {
        return Some(Judgment::not_judged(Reason::InsufficientEvidence));
    }
    if let Some(base) = input.generation.base_speed()
        && rated == base
        && operating == base
    {
        return Some(Judgment::note(Reason::MemoryAtBaseSpeed));
    }
    if operating < rated {
        return Some(Judgment::note(Reason::MemoryBelowRated));
    }
    None
}

/// Corrects a board that reports the memory clock instead of the transfer rate.
///
/// DDR4-2133 reported as 1067 MT/s is the reported case; the same half-base
/// value is corrected for each generation that has a base speed. Values that
/// are not half of the base speed are left alone so a genuinely lower
/// operating speed is not changed.
pub fn correct_memory_speed(reported_mts: u32, generation: MemoryGeneration) -> u32 {
    let Some(base) = generation.base_speed() else {
        return reported_mts;
    };
    if reported_mts == 0 {
        return reported_mts;
    }
    let doubled = reported_mts.saturating_mul(2);
    if doubled.abs_diff(base) <= 2 {
        base
    } else {
        reported_mts
    }
}

/// Speeds memory kits are sold at, for reading one out of a part number.
const KIT_SPEEDS: [u32; 30] = [
    1600, 1866, 2133, 2400, 2666, 2800, 2933, 3000, 3200, 3333, 3466, 3600, 3733, 3800, 3866, 4000,
    4133, 4266, 4400, 4600, 4800, 5200, 5600, 6000, 6200, 6400, 6600, 6800, 7200, 8000,
];

/// The rated speed written in a part number, when it has one as four digits
/// on their own: Corsair "CMK16GX4M2B3200C16", G.Skill
/// "F4-3200C16D-16GVK", Team "TF10D48G3200HC16C01".
pub fn memory_speed_from_part(part: &str) -> Option<u32> {
    let mut best = None;
    let bytes = part.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if index - start == 4
                && let Ok(speed) = part[start..index].parse::<u32>()
                && KIT_SPEEDS.contains(&speed)
            {
                best = best.max(Some(speed));
            }
        } else {
            index += 1;
        }
    }
    best
}

fn normalized(value: Option<&str>) -> String {
    value.unwrap_or("").trim().to_ascii_lowercase()
}

/// Whether the machine is a virtual machine, from SMBIOS identity and
/// hypervisor information together.
///
/// A bare-metal PC with Virtualization-Based Security reports the Microsoft
/// hypervisor too, so the Microsoft hypervisor alone is not a VM signal; its
/// SMBIOS identity has to say Virtual Machine as well.
pub fn is_virtual_machine(input: &VmInput<'_>) -> bool {
    let manufacturer = normalized(input.smbios_manufacturer);
    let product = normalized(input.smbios_product);
    let hypervisor = normalized(input.hypervisor_vendor);

    const VM_MANUFACTURERS: [&str; 12] = [
        "vmware",
        "virtualbox",
        "innotek",
        "qemu",
        "xen",
        "parallels",
        "bhyve",
        "bochs",
        "openstack",
        "nutanix",
        "amazon",
        "google",
    ];
    const VM_PRODUCTS: [&str; 15] = [
        "virtual machine",
        "virtual platform",
        "virtualbox",
        "vmware",
        "kvm",
        "qemu",
        "xen",
        "hvm domu",
        "parallels",
        "bhyve",
        "bochs",
        "standard pc (q35",
        "standard pc (i440fx",
        "openstack nova",
        "compute engine",
    ];
    let smbios_vm = (manufacturer.contains("microsoft") && product.contains("virtual machine"))
        || VM_MANUFACTURERS
            .iter()
            .any(|name| manufacturer.contains(name))
        || VM_PRODUCTS.iter().any(|name| product.contains(name));
    if smbios_vm {
        return true;
    }
    if hypervisor.is_empty() || (hypervisor.contains("microsoft") && hypervisor.contains("hv")) {
        return false;
    }
    const OTHER_HYPERVISORS: [&str; 12] = [
        "vmware",
        "kvm",
        "vbox",
        "virtualbox",
        "xen",
        "qemu",
        "tcg",
        "parallels",
        "lrpepyh",
        "bhyve",
        "acrn",
        "nutanix",
    ];
    OTHER_HYPERVISORS
        .iter()
        .any(|name| hypervisor.contains(name))
}

/// Whether a network device's description names a wireless adapter.
pub fn looks_wireless(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["wi-fi", "wifi", "wireless", "wlan", "802.11"]
        .iter()
        .any(|word| lower.contains(word))
}

/// Routes a listed device to its bus judgment.
pub fn judge_device(device: &Device, context: &DeviceContext) -> Option<Judgment> {
    let name = device.description.as_deref().unwrap_or("");
    match device.bus {
        DeviceBus::Pcie => judge_pcie(&PcieInput {
            name,
            kind: device.kind,
            wireless: context.wireless,
            integrated_graphics: context.integrated_graphics,
            virtual_machine: context.virtual_machine,
            link: device.link,
        }),
        DeviceBus::Usb => judge_usb(&UsbInput {
            name,
            link: device.link,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcie(generation: u32, lanes: u32) -> Option<LinkSpeed> {
        Some(LinkSpeed::Pcie { generation, lanes })
    }

    fn usb(mbps: u32) -> Option<LinkSpeed> {
        Some(LinkSpeed::Usb { mbps })
    }

    fn pcie_link(current: Option<LinkSpeed>, maximum: Option<LinkSpeed>) -> Option<DeviceLink> {
        Some(DeviceLink {
            current,
            maximum,
            port_maximum: None,
            usb_pairing: None,
        })
    }

    fn usb_link(
        current: u32,
        maximum: u32,
        port: Option<u32>,
        pairing: UsbPairing,
    ) -> Option<DeviceLink> {
        Some(DeviceLink {
            current: usb(current),
            maximum: usb(maximum),
            port_maximum: port.and_then(usb),
            usb_pairing: Some(pairing),
        })
    }

    fn pcie_input<'a>(kind: DeviceKind, link: Option<DeviceLink>) -> PcieInput<'a> {
        PcieInput {
            name: "",
            kind,
            wireless: false,
            integrated_graphics: false,
            virtual_machine: false,
            link,
        }
    }

    #[test]
    fn pcie_bandwidth_grows_with_generation_and_width() {
        let g3x4 = bandwidth_mbps(LinkSpeed::Pcie {
            generation: 3,
            lanes: 4,
        });
        let g4x4 = bandwidth_mbps(LinkSpeed::Pcie {
            generation: 4,
            lanes: 4,
        });
        let g4x2 = bandwidth_mbps(LinkSpeed::Pcie {
            generation: 4,
            lanes: 2,
        });
        assert!(g4x4 > g3x4);
        assert!(g4x4 > g4x2);
        assert!(
            bandwidth_mbps(LinkSpeed::Usb { mbps: 10_000 })
                > bandwidth_mbps(LinkSpeed::Usb { mbps: 5_000 })
        );
    }

    #[test]
    fn graphics_and_network_idle_generation_drop_is_a_note() {
        for kind in [DeviceKind::Graphics, DeviceKind::Network] {
            let judgment =
                judge_pcie(&pcie_input(kind, pcie_link(pcie(1, 16), pcie(4, 16)))).unwrap();
            assert_eq!(judgment.outcome, Outcome::Note);
            assert_eq!(judgment.reason, Reason::IdleLinkGeneration);
        }
        // Fewer lanes with a lower generation is a real narrowing.
        let judgment = judge_pcie(&pcie_input(
            DeviceKind::Graphics,
            pcie_link(pcie(1, 8), pcie(4, 16)),
        ))
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::Problem);
        assert_eq!(judgment.reason, Reason::PcieSlowerLink);
    }

    #[test]
    fn integrated_graphics_is_excluded_from_slot_and_lane_judgment() {
        let mut input = pcie_input(DeviceKind::Graphics, pcie_link(pcie(4, 8), pcie(4, 16)));
        input.integrated_graphics = true;
        let judgment = judge_pcie(&input).unwrap();
        assert_eq!(judgment.outcome, Outcome::Note);
        assert_eq!(judgment.reason, Reason::IntegratedGraphics);
    }

    #[test]
    fn wifi_one_lane_on_pcie3_or_newer_is_a_note() {
        let mut input = pcie_input(DeviceKind::Network, pcie_link(pcie(3, 1), pcie(3, 2)));
        input.wireless = true;
        let judgment = judge_pcie(&input).unwrap();
        assert_eq!(judgment.outcome, Outcome::Note);
        assert_eq!(judgment.reason, Reason::WifiSingleLane);
        // Older generations are not covered by this note.
        let older = PcieInput {
            wireless: true,
            ..pcie_input(DeviceKind::Network, pcie_link(pcie(2, 1), pcie(2, 2)))
        };
        assert_eq!(judge_pcie(&older).unwrap().reason, Reason::PcieSlowerLink);
        // A wired card on fewer lanes is a real limit.
        let wired = pcie_input(DeviceKind::Network, pcie_link(pcie(3, 1), pcie(4, 2)));
        assert_eq!(judge_pcie(&wired).unwrap().reason, Reason::PcieSlowerLink);
    }

    #[test]
    fn wifi_idling_on_an_older_generation_is_a_note_not_slow() {
        let mut wifi = pcie_input(DeviceKind::Network, pcie_link(pcie(1, 1), pcie(2, 1)));
        wifi.wireless = true;
        let judgment = judge_pcie(&wifi).unwrap();
        assert_eq!(judgment.outcome, Outcome::Note);
        assert_eq!(judgment.reason, Reason::IdleLinkGeneration);
        wifi.link = pcie_link(pcie(1, 1), pcie(2, 2));
        let judgment = judge_pcie(&wifi).unwrap();
        assert_eq!(judgment.outcome, Outcome::Problem);
        assert_eq!(judgment.reason, Reason::PcieSlowerLink);
    }

    #[test]
    fn memory_at_generation_base_speed_is_a_note() {
        let base = |rated, operating| {
            judge_memory(&MemoryInput {
                generation: MemoryGeneration::Ddr4,
                rated_mts: rated,
                operating_mts: operating,
                virtual_machine: false,
            })
        };
        // DDR4-2133 at its base speed: XMP/EXPO rated kit speed is unknown.
        let judgment = base(Some(2133), Some(2133)).unwrap();
        assert_eq!(judgment.outcome, Outcome::Note);
        assert_eq!(judgment.reason, Reason::MemoryAtBaseSpeed);
        // The board reports memory clock (1067) instead of transfer rate.
        let judgment = base(Some(1067), Some(1067)).unwrap();
        assert_eq!(judgment.reason, Reason::MemoryAtBaseSpeed);
        // Faster than base, or a generation without a base note: nothing to say.
        assert!(base(Some(3200), Some(3200)).is_none());
        assert!(
            judge_memory(&MemoryInput {
                generation: MemoryGeneration::Ddr5,
                rated_mts: Some(6000),
                operating_mts: Some(6000),
                virtual_machine: false,
            })
            .is_none()
        );
        let ddr5_base = judge_memory(&MemoryInput {
            generation: MemoryGeneration::Ddr5,
            rated_mts: Some(4800),
            operating_mts: Some(4800),
            virtual_machine: false,
        })
        .unwrap();
        assert_eq!(ddr5_base.reason, Reason::MemoryAtBaseSpeed);
        assert!(
            judge_memory(&MemoryInput {
                generation: MemoryGeneration::Other,
                rated_mts: Some(6400),
                operating_mts: Some(6400),
                virtual_machine: false,
            })
            .is_none()
        );
    }

    #[test]
    fn memory_below_rated_is_a_note_not_a_problem() {
        // Changed from the original Plugged rule, which counted this as slow.
        let judgment = judge_memory(&MemoryInput {
            generation: MemoryGeneration::Ddr4,
            rated_mts: Some(3200),
            operating_mts: Some(2666),
            virtual_machine: false,
        })
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::Note);
        assert_eq!(judgment.reason, Reason::MemoryBelowRated);
        let judgment = judge_memory(&MemoryInput {
            generation: MemoryGeneration::Ddr4,
            rated_mts: Some(2133),
            operating_mts: Some(1600),
            virtual_machine: false,
        })
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::Note);
        assert_eq!(judgment.reason, Reason::MemoryBelowRated);
        let missing = judge_memory(&MemoryInput {
            generation: MemoryGeneration::Ddr4,
            rated_mts: Some(3200),
            operating_mts: None,
            virtual_machine: false,
        })
        .unwrap();
        assert_eq!(missing.outcome, Outcome::NotJudged);
        assert_eq!(missing.reason, Reason::InsufficientEvidence);
    }

    #[test]
    fn memory_speed_correction_and_part_numbers() {
        assert_eq!(correct_memory_speed(1067, MemoryGeneration::Ddr4), 2133);
        assert_eq!(correct_memory_speed(1066, MemoryGeneration::Ddr4), 2133);
        // Not half of the base speed: a genuinely lower operating speed stays.
        assert_eq!(correct_memory_speed(1600, MemoryGeneration::Ddr4), 1600);
        assert_eq!(correct_memory_speed(2400, MemoryGeneration::Ddr5), 4800);
        assert_eq!(correct_memory_speed(667, MemoryGeneration::Ddr3), 1333);
        assert_eq!(correct_memory_speed(0, MemoryGeneration::Ddr4), 0);
        assert_eq!(correct_memory_speed(1067, MemoryGeneration::Other), 1067);

        assert_eq!(memory_speed_from_part("CMK16GX4M2B3200C16"), Some(3200));
        assert_eq!(memory_speed_from_part("F4-3600C16D-16GVKC"), Some(3600));
        assert_eq!(memory_speed_from_part("TF10D48G3200HC16C01"), Some(3200));
        assert_eq!(memory_speed_from_part("KF432C16BBK2/16"), None);
        assert_eq!(memory_speed_from_part("8ATF1G64AZ-3G2E1"), None);
        assert_eq!(memory_speed_from_part("M378A1K43CB2-CTD"), None);
        assert_eq!(memory_speed_from_part("CMK32GX5M2B6000C36"), Some(6000));
    }

    #[test]
    fn usb_port_limit_only_when_device_supports_3x_and_port_does_not() {
        let input = |link| UsbInput { name: "", link };
        // Device supports 3.x, port reports only 2.0: the port is the limit.
        let judgment =
            judge_usb(&input(usb_link(480, 5_000, Some(480), UsbPairing::Single))).unwrap();
        assert_eq!(judgment.outcome, Outcome::Problem);
        assert_eq!(judgment.reason, Reason::UsbPortLimit);
        // Port reports 3.x: cannot tell port from cable or a 10G port limit.
        let judgment = judge_usb(&input(usb_link(
            480,
            5_000,
            Some(5_000),
            UsbPairing::Single,
        )))
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::Problem);
        assert_eq!(judgment.reason, Reason::UsbCauseUnknown);
        // 10 Gbps device at 5 Gbps: Windows ports only say 3.x, so cause is unknown.
        let judgment = judge_usb(&input(usb_link(
            5_000,
            10_000,
            Some(5_000),
            UsbPairing::Single,
        )))
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::Problem);
        assert_eq!(judgment.reason, Reason::UsbCauseUnknown);
        // USB 2.0 device on a 3.x port is not slow.
        assert!(judge_usb(&input(usb_link(480, 480, Some(5_000), UsbPairing::Single))).is_none());
        // Device at its supported speed is not slow.
        assert!(
            judge_usb(&input(usb_link(
                5_000,
                5_000,
                Some(5_000),
                UsbPairing::Single
            )))
            .is_none()
        );
    }

    #[test]
    fn slow_usb_drive_reports_cause_without_asserting_cable() {
        let judgment = judge_usb(&UsbInput {
            name: "Tripto++ Ultra (M:)",
            link: usb_link(5_000, 10_000, Some(5_000), UsbPairing::Single),
        })
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::Problem);
        assert_eq!(judgment.reason, Reason::UsbCauseUnknown);
    }

    #[test]
    fn usb_split_hub_pairing_is_judged_only_when_confirmed() {
        // Unconfirmed pairing: do not judge, even with a speed gap.
        let judgment = judge_usb(&UsbInput {
            name: "",
            link: usb_link(480, 5_000, Some(5_000), UsbPairing::Unconfirmed),
        })
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::NotJudged);
        assert_eq!(judgment.reason, Reason::UsbSplitHubUnconfirmed);
        // Confirmed companions at the faster side: no finding.
        assert!(
            judge_usb(&UsbInput {
                name: "",
                link: usb_link(5_000, 5_000, Some(5_000), UsbPairing::Paired),
            })
            .is_none()
        );
        // Missing values are not judged.
        let incomplete = judge_usb(&UsbInput {
            name: "",
            link: Some(DeviceLink {
                current: usb(480),
                maximum: None,
                port_maximum: Some(LinkSpeed::Usb { mbps: 5_000 }),
                usb_pairing: Some(UsbPairing::Single),
            }),
        })
        .unwrap();
        assert_eq!(incomplete.reason, Reason::LinkIncomplete);
        let missing = judge_usb(&UsbInput {
            name: "",
            link: None,
        })
        .unwrap();
        assert_eq!(missing.outcome, Outcome::NotJudged);
        assert_eq!(missing.reason, Reason::LinkNotReported);
    }

    #[test]
    fn missing_or_incomplete_pcie_link_is_not_judged() {
        let none = judge_pcie(&pcie_input(DeviceKind::Graphics, None)).unwrap();
        assert_eq!(none.outcome, Outcome::NotJudged);
        assert_eq!(none.reason, Reason::LinkNotReported);
        let partial = judge_pcie(&pcie_input(
            DeviceKind::Graphics,
            pcie_link(pcie(4, 16), None),
        ))
        .unwrap();
        assert_eq!(partial.reason, Reason::LinkIncomplete);
    }

    #[test]
    fn name_numbers_do_not_affect_speed_judgment() {
        let link = pcie_link(pcie(3, 1), pcie(3, 1));
        let named = judge_pcie(&PcieInput {
            name: "Realtek 2.5GbE",
            ..pcie_input(DeviceKind::Network, link)
        });
        let plain = judge_pcie(&PcieInput {
            name: "Realtek Ethernet",
            ..pcie_input(DeviceKind::Network, link)
        });
        assert_eq!(named, plain);
        assert!(!looks_wireless("Realtek 2.5GbE"));
        assert!(looks_wireless("Intel Wi-Fi 6 AX200"));
        assert!(looks_wireless("Qualcomm WLAN"));
        // A name with a speed number cannot create a finding without values.
        let missing = judge_pcie(&PcieInput {
            name: "Realtek 2.5GbE",
            ..pcie_input(DeviceKind::Network, None)
        })
        .unwrap();
        assert_eq!(missing.outcome, Outcome::NotJudged);
        assert_eq!(missing.reason, Reason::LinkNotReported);
    }

    #[test]
    fn virtual_machine_is_judged_as_not_judged_but_vbs_pc_is_not_a_vm() {
        // A real PC with Virtualization-Based Security reports Microsoft Hv.
        assert!(!is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("ASUSTeK COMPUTER INC."),
            smbios_product: Some("ROG Strix G513RM_G513RM"),
            hypervisor_vendor: Some("Microsoft Hv"),
        }));
        assert!(!is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("LENOVO"),
            smbios_product: Some("21DC001GUS"),
            hypervisor_vendor: Some("Microsoft Hv"),
        }));
        // Microsoft Hv alone without a Virtual Machine SMBIOS identity.
        assert!(!is_virtual_machine(&VmInput {
            smbios_manufacturer: None,
            smbios_product: None,
            hypervisor_vendor: Some("Microsoft Hv"),
        }));
        // Known virtual machines from SMBIOS and hypervisor together.
        assert!(is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("Microsoft Corporation"),
            smbios_product: Some("Virtual Machine"),
            hypervisor_vendor: Some("Microsoft Hv"),
        }));
        assert!(is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("VMware, Inc."),
            smbios_product: Some("VMware Virtual Platform"),
            hypervisor_vendor: Some("VMwareVMware"),
        }));
        assert!(is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("QEMU"),
            smbios_product: Some("Standard PC (Q35 + ICH9, 2009)"),
            hypervisor_vendor: Some("KVMKVMKVM"),
        }));
        assert!(is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("Red Hat"),
            smbios_product: Some("KVM"),
            hypervisor_vendor: Some("KVMKVMKVM"),
        }));
        // Real Surface PC is not mistaken for the Microsoft Virtual Machine.
        assert!(!is_virtual_machine(&VmInput {
            smbios_manufacturer: Some("Microsoft Corporation"),
            smbios_product: Some("Surface Pro 9"),
            hypervisor_vendor: Some("Microsoft Hv"),
        }));

        let pcie_vm = judge_pcie(&PcieInput {
            virtual_machine: true,
            ..pcie_input(DeviceKind::Graphics, pcie_link(pcie(1, 16), pcie(4, 16)))
        })
        .unwrap();
        assert_eq!(pcie_vm.outcome, Outcome::NotJudged);
        assert_eq!(pcie_vm.reason, Reason::VirtualMachine);
        let memory_vm = judge_memory(&MemoryInput {
            generation: MemoryGeneration::Ddr4,
            rated_mts: Some(3200),
            operating_mts: Some(2133),
            virtual_machine: true,
        })
        .unwrap();
        assert_eq!(memory_vm.outcome, Outcome::NotJudged);
        assert_eq!(memory_vm.reason, Reason::VirtualMachine);
    }

    #[test]
    fn memory_generation_maps_smbios_kind_names() {
        assert_eq!(
            MemoryGeneration::from_name(Some("DDR4")),
            MemoryGeneration::Ddr4
        );
        assert_eq!(
            MemoryGeneration::from_name(Some("ddr5")),
            MemoryGeneration::Ddr5
        );
        assert_eq!(
            MemoryGeneration::from_name(Some("LPDDR5")),
            MemoryGeneration::Other
        );
        assert_eq!(MemoryGeneration::from_name(None), MemoryGeneration::Other);
    }
}
