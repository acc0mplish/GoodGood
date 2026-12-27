// Ported from Plugged (https://github.com/TriptoAfsin/plugged), commit ff614fd.
// Copyright (C) 2026 Plugged contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// Original: crates/plugged-core/src/speed.rs, crates/plugged-core/src/issues.rs,
// crates/plugged-core/src/notes.rs (link bandwidth comparison, slow-link
// judgments).
// Modified on 2026-12-28 for GoodGood: reason codes instead of English
// sentences, per devices-prd.md rules. Virtual machines and unconfirmed USB
// split-hub pairings are not judged, and every rule is a pure function over
// simple inputs. Memory speed notes are in smbios.rs.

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
    if maximum <= current {
        return None;
    }
    if link.usb_pairing.unwrap_or(UsbPairing::Unconfirmed) == UsbPairing::Unconfirmed {
        return Some(Judgment::not_judged(Reason::UsbSplitHubUnconfirmed));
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

/// Whether a network device's description names a wireless adapter.
pub fn looks_wireless(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["wi-fi", "wifi", "wireless", "wlan", "802.11"]
        .iter()
        .any(|word| lower.contains(word))
}

/// Routes a listed device to its bus judgment. PCIe links are judged only for
/// devices that use the link themselves: a bridge or a chipset function is as
/// wide as its slot, whatever is plugged into it.
pub fn judge_device(device: &Device, context: &DeviceContext) -> Option<Judgment> {
    let name = device.description.as_deref().unwrap_or("");
    let end_device = matches!(
        device.kind,
        DeviceKind::Graphics | DeviceKind::Network | DeviceKind::Storage
    );
    match device.bus {
        DeviceBus::Pcie | DeviceBus::Storage
            if end_device && (device.bus == DeviceBus::Pcie || device.link.is_some()) =>
        {
            judge_pcie(&PcieInput {
                name,
                kind: device.kind,
                wireless: context.wireless,
                integrated_graphics: context.integrated_graphics,
                virtual_machine: context.virtual_machine,
                link: device.link,
            })
        }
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
    use crate::devices::PrivateText;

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
    fn a_virtual_machine_is_not_judged() {
        let judgment = judge_pcie(&PcieInput {
            virtual_machine: true,
            ..pcie_input(DeviceKind::Graphics, pcie_link(pcie(1, 16), pcie(4, 16)))
        })
        .unwrap();
        assert_eq!(judgment.outcome, Outcome::NotJudged);
        assert_eq!(judgment.reason, Reason::VirtualMachine);
    }

    #[test]
    fn only_end_devices_are_judged_by_their_pcie_link() {
        let device = |kind, bus| Device {
            group: 0,
            kind,
            bus,
            display_name: None,
            manufacturer: None,
            model: None,
            description: None,
            hardware_id: None,
            parent: None,
            instance_id: PrivateText::new(String::new()),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: pcie_link(pcie(3, 2), pcie(3, 4)),
        };
        let judged = |kind, bus| judge_device(&device(kind, bus), &DeviceContext::default());
        // A bridge is as wide as its slot, not as the card in it.
        assert!(judged(DeviceKind::Other, DeviceBus::Pcie).is_none());
        assert_eq!(
            judged(DeviceKind::Storage, DeviceBus::Storage).map(|found| found.reason),
            Some(Reason::PcieSlowerLink)
        );
        // A SATA disk has no link of its own, which is not worth a remark.
        let mut disk = device(DeviceKind::Storage, DeviceBus::Storage);
        disk.link = None;
        assert!(judge_device(&disk, &DeviceContext::default()).is_none());
    }
}
