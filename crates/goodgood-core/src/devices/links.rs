//! Fills device link speeds from the PCIe and USB collectors.
//!
//! USB connections are matched to devices only by driver key, and a device is
//! never given values from a connection that does not match.
//!
//! A USB 3.x connector is two hub ports, one for 2.0 and one for 3.x, and a 3.x
//! hub plugged into it shows up as a device on each. The 2.0 half reports that
//! it could run faster, so the companion port tells it apart from a 3.x device
//! that really fell back to 2.0. When the companion cannot be read the link is
//! marked unconfirmed and the judgment declines to decide.

use std::collections::HashMap;

use crate::hardware::disk_details::PcieLink;

use super::usb::{self, CollectedHub, HubPort};
use super::{DeviceBus, DeviceLink, LinkReadStatus, LinkSpeed, Node, UsbPairing};

/// Link speeds and the USB hubs read once for both link and port reporting.
pub(crate) struct LinkCollection {
    pub status: LinkReadStatus,
    pub hubs: Vec<CollectedHub>,
}

pub(crate) fn apply(nodes: &mut [Node]) -> LinkCollection {
    for node in nodes.iter_mut() {
        if node.bus == DeviceBus::Pcie || is_nvme_disk(&node.instance_id) {
            node.link = read_pcie_link(node.devinst);
        }
    }
    let (hubs, status) = usb::collect_hubs();
    apply_usb(nodes, &hubs);
    LinkCollection { status, hubs }
}

/// Whether a disk sits on its own NVMe controller, whose PCIe link is the
/// disk's. A SATA disk's controller link is shared and says nothing about it.
fn is_nvme_disk(instance_id: &str) -> bool {
    instance_id
        .to_ascii_uppercase()
        .starts_with(r"SCSI\DISK&VEN_NVME")
}

fn read_pcie_link(devinst: u32) -> Option<DeviceLink> {
    let link = crate::hardware::disk_details::pcie::query_node(devinst)?;
    convert_pcie(link)
}

fn convert_pcie(link: PcieLink) -> Option<DeviceLink> {
    let current = link.current.map(|rate| LinkSpeed::Pcie {
        generation: rate.generation,
        lanes: rate.lanes,
    });
    let maximum = link.maximum.map(|rate| LinkSpeed::Pcie {
        generation: rate.generation,
        lanes: rate.lanes,
    });
    (current.is_some() || maximum.is_some()).then_some(DeviceLink {
        current,
        maximum,
        port_maximum: None,
        usb_pairing: None,
    })
}

fn apply_usb(nodes: &mut [Node], hubs: &[CollectedHub]) {
    let resolved = resolve_usb(hubs);
    for node in nodes.iter_mut() {
        if node.bus != DeviceBus::Usb {
            continue;
        }
        let Some(key) = node.driver_key.as_deref() else {
            continue;
        };
        if let Some(link) = resolved.get(&key.to_ascii_lowercase()) {
            node.link = Some(*link);
        }
    }
}

pub(crate) fn normalize_hub(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches('\0').to_ascii_lowercase();
    let without_prefix = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .unwrap_or(&trimmed);
    without_prefix.trim_start_matches('\\').to_owned()
}

/// What is known of the port that shares a connector with this one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Companion {
    /// The hub answered and names no companion.
    None,
    /// The named companion port was read; its protocols and connection state.
    Present {
        hub: String,
        index: u32,
        protocols: Option<u32>,
        connected: bool,
    },
    /// The hub did not say, or the companion's hub or port was not read.
    Unknown,
}

/// Index of every collected port by normalized hub path and port number. The
/// boolean is whether the port is connected.
pub(crate) fn port_map(hubs: &[CollectedHub]) -> HashMap<(String, u32), (Option<u32>, bool)> {
    hubs.iter()
        .flat_map(|collected| {
            let hub = normalize_hub(&collected.interface);
            collected.hub.ports.iter().map(move |port| {
                (
                    (hub.clone(), port.index),
                    (port.protocols, port.connection.is_some()),
                )
            })
        })
        .collect()
}

pub(crate) fn companion_of(
    port: &HubPort,
    ports: &HashMap<(String, u32), (Option<u32>, bool)>,
) -> Companion {
    let Some(connector) = &port.connector else {
        return Companion::Unknown;
    };
    let (Some(index), Some(hub)) = (connector.companion_port, &connector.companion_hub) else {
        return if connector.companion_port.is_none() {
            Companion::None
        } else {
            Companion::Unknown
        };
    };
    let hub = normalize_hub(hub);
    match ports.get(&(hub.clone(), index)) {
        Some((protocols, connected)) => Companion::Present {
            hub,
            index,
            protocols: *protocols,
            connected: *connected,
        },
        None => Companion::Unknown,
    }
}

/// The link of one connected port.
fn usb_link(
    current: u32,
    maximum: u32,
    protocols: Option<u32>,
    companion: Companion,
) -> DeviceLink {
    let own = protocols.unwrap_or(0);
    let (maximum, protocols, pairing) = match companion {
        // The 2.0 half of a 3.x device runs as fast as that half can.
        Companion::Present {
            connected: true, ..
        } => (current, own, UsbPairing::Paired),
        Companion::Present {
            connected: false,
            protocols: Some(other),
            ..
        } => (maximum, own | other, UsbPairing::Single),
        Companion::None => (maximum, own, UsbPairing::Single),
        // Whether this connector also carries 3.x is not known.
        Companion::Present {
            connected: false,
            protocols: None,
            ..
        }
        | Companion::Unknown => (maximum, own, UsbPairing::Unconfirmed),
    };
    DeviceLink {
        current: Some(LinkSpeed::usb(current)),
        maximum: Some(LinkSpeed::usb(maximum)),
        port_maximum: usb::port_max_mbps(protocols).map(LinkSpeed::usb),
        usb_pairing: Some(pairing),
    }
}

/// Links by lowercase driver key. A key reported twice belongs to no one device.
fn resolve_usb(hubs: &[CollectedHub]) -> HashMap<String, DeviceLink> {
    let ports = port_map(hubs);
    let mut resolved: HashMap<String, Option<DeviceLink>> = HashMap::new();
    for port in hubs.iter().flat_map(|collected| &collected.hub.ports) {
        let Some(connection) = &port.connection else {
            continue;
        };
        let (Some(key), Some(current), Some(maximum)) = (
            &connection.driver_key,
            connection.speed_mbps,
            connection.maximum_mbps,
        ) else {
            continue;
        };
        let link = usb_link(current, maximum, port.protocols, companion_of(port, &ports));
        resolved
            .entry(key.to_ascii_lowercase())
            .and_modify(|known| *known = None)
            .or_insert(Some(link));
    }
    resolved
        .into_iter()
        .filter_map(|(key, link)| Some((key, link?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::judge::{Outcome, Reason, UsbInput, judge_usb};
    use crate::devices::usb::{Connection, Hub, PortConnector};
    use crate::hardware::disk_details::PcieLinkRate;

    /// A port as (index, protocols, companion, connected key with speeds).
    fn port(
        index: u32,
        protocols: u32,
        companion: Option<(u32, &str)>,
        connected: Option<(&str, u32, u32)>,
    ) -> HubPort {
        HubPort {
            index,
            protocols: Some(protocols),
            connector: Some(PortConnector {
                user_connectable: true,
                type_c: false,
                companion_port: companion.map(|(port, _)| port),
                companion_hub: companion.map(|(_, hub)| hub.to_owned()),
            }),
            connection: connected.map(|(key, current, maximum)| Connection {
                speed_mbps: Some(current),
                maximum_mbps: Some(maximum),
                is_hub: false,
                driver_key: Some(key.to_owned()),
            }),
        }
    }

    fn root(ports: Vec<HubPort>) -> CollectedHub {
        CollectedHub {
            interface: r"\\?\usb#root_hub30#1".into(),
            hub: Hub { ports },
        }
    }

    const ROOT: &str = r"\??\USB#ROOT_HUB30#1";

    fn judged(hubs: &[CollectedHub], key: &str) -> Option<(Outcome, Reason)> {
        let link = resolve_usb(hubs).get(key).copied();
        judge_usb(&UsbInput { name: "", link }).map(|found| (found.outcome, found.reason))
    }

    #[test]
    fn the_2_0_half_of_a_3x_hub_is_not_slow() {
        // As read from a real PC: port 1 (2.0) and port 5 (3.x) are one connector.
        let hubs = [root(vec![
            port(1, 0x3, Some((5, ROOT)), Some(("LOW", 480, 5_000))),
            port(5, 0x4, Some((1, ROOT)), Some(("HIGH", 5_000, 5_000))),
        ])];
        assert_eq!(judged(&hubs, "low"), None);
        assert_eq!(judged(&hubs, "high"), None);
        let low = resolve_usb(&hubs)["low"];
        assert_eq!(low.usb_pairing, Some(UsbPairing::Paired));
        assert_eq!(low.maximum, Some(LinkSpeed::Usb { mbps: 480 }));
    }

    #[test]
    fn a_3x_device_at_2_0_speed_is_slow_and_the_port_is_named_only_when_known() {
        // The connector carries 3.x, so the port is not the limit.
        let hubs = [root(vec![
            port(1, 0x3, Some((5, ROOT)), Some(("DISK", 480, 5_000))),
            port(5, 0x4, Some((1, ROOT)), None),
        ])];
        assert_eq!(
            judged(&hubs, "disk"),
            Some((Outcome::Problem, Reason::UsbCauseUnknown))
        );
        // A connector with 2.0 only.
        let hubs = [root(vec![port(9, 0x3, None, Some(("DISK", 480, 5_000)))])];
        assert_eq!(
            judged(&hubs, "disk"),
            Some((Outcome::Problem, Reason::UsbPortLimit))
        );
    }

    #[test]
    fn an_unread_companion_leaves_the_link_unjudged() {
        let elsewhere = [root(vec![port(
            1,
            0x3,
            Some((5, "usb#other")),
            Some(("DISK", 480, 5_000)),
        )])];
        let mut silent = port(1, 0x3, None, Some(("DISK", 480, 5_000)));
        silent.connector = None;
        for hubs in [elsewhere, [root(vec![silent])]] {
            assert_eq!(
                judged(&hubs, "disk"),
                Some((Outcome::NotJudged, Reason::UsbSplitHubUnconfirmed))
            );
        }
    }

    #[test]
    fn a_device_at_its_own_speed_needs_no_companion() {
        let mut keyboard = port(4, 0x3, None, Some(("KEYS", 12, 12)));
        keyboard.connector = None;
        assert_eq!(judged(&[root(vec![keyboard])], "keys"), None);
    }

    #[test]
    fn only_an_exact_and_unique_driver_key_gets_a_link() {
        let hubs = [root(vec![
            port(1, 0x3, None, Some(("TWICE", 480, 480))),
            port(2, 0x3, None, Some(("TWICE", 12, 12))),
            port(3, 0x3, None, Some(("Once", 480, 480))),
        ])];
        let resolved = resolve_usb(&hubs);
        assert!(resolved.contains_key("once"));
        assert!(!resolved.contains_key("twice"));
    }

    #[test]
    fn only_nvme_disks_take_their_controllers_link() {
        assert!(is_nvme_disk(
            r"SCSI\Disk&Ven_NVMe&Prod_Example\5&1&0&000000"
        ));
        assert!(!is_nvme_disk(
            r"SCSI\Disk&Ven_ATA&Prod_Example\4&1&0&000000"
        ));
        assert!(!is_nvme_disk(r"USBSTOR\Disk&Ven_NVMe\1"));
    }

    #[test]
    fn pcie_rates_convert_and_missing_values_stay_none() {
        let link = convert_pcie(PcieLink {
            current: Some(PcieLinkRate {
                generation: 4,
                lanes: 16,
            }),
            maximum: None,
        })
        .unwrap();
        assert_eq!(
            link.current,
            Some(LinkSpeed::Pcie {
                generation: 4,
                lanes: 16
            })
        );
        assert!(link.maximum.is_none());
        assert!(link.port_maximum.is_none());
        assert!(link.usb_pairing.is_none());
        assert!(
            convert_pcie(PcieLink {
                current: None,
                maximum: None,
            })
            .is_none()
        );
    }
}
