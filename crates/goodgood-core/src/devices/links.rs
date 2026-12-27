//! Fills device link speeds from the PCIe and USB collectors.
//!
//! USB connections are matched to devices only by driver key, and a device is
//! never given values from a connection that does not match. Split-hub
//! connections that share a driver key are paired only when the port connector
//! properties confirm they are companions; otherwise the pairing is marked
//! unconfirmed so the judgment can decline to decide.

use std::collections::{BTreeMap, HashMap};

use crate::hardware::disk_details::PcieLink;

use super::usb::{self, CollectedHub};
use super::{DeviceBus, DeviceLink, LinkReadStatus, LinkSpeed, Node, UsbPairing};

pub(crate) fn apply(nodes: &mut [Node]) -> LinkReadStatus {
    for node in nodes.iter_mut() {
        if node.bus == DeviceBus::Pcie {
            node.link = read_pcie_link(node.devinst);
        }
    }
    apply_usb(nodes)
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

fn apply_usb(nodes: &mut [Node]) -> LinkReadStatus {
    if !nodes.iter().any(|node| node.bus == DeviceBus::Usb) {
        return LinkReadStatus::Complete;
    }
    let (hubs, status) = usb::collect_hubs();
    let resolved = resolve_usb(build_candidates(hubs));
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
    status
}

#[derive(Clone, Debug)]
struct UsbCandidate {
    hub: String,
    port: u32,
    key: String,
    current: Option<LinkSpeed>,
    maximum: Option<LinkSpeed>,
    port_maximum: Option<LinkSpeed>,
    companion_port: Option<u32>,
    companion_hub: Option<String>,
}

impl UsbCandidate {
    fn points_to(&self, other: &Self) -> bool {
        let Some(port) = self.companion_port else {
            return false;
        };
        if port != other.port {
            return false;
        }
        let Some(hub) = self.companion_hub.as_deref() else {
            return false;
        };
        normalize_hub(hub) == normalize_hub(&other.hub)
    }
}

fn normalize_hub(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches('\0').to_ascii_lowercase();
    let without_prefix = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .unwrap_or(&trimmed);
    without_prefix.trim_start_matches('\\').to_owned()
}

fn build_candidates(hubs: Vec<CollectedHub>) -> Vec<UsbCandidate> {
    let mut out = Vec::new();
    for CollectedHub { interface, hub } in hubs {
        for port in hub.ports {
            let Some(connection) = port.connection else {
                continue;
            };
            let Some(key) = connection.driver_key else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            let (companion_port, companion_hub) = match port.connector {
                Some(connector) => (connector.companion_port, connector.companion_hub),
                None => (None, None),
            };
            let port_maximum = port
                .protocols
                .and_then(usb::port_max_mbps)
                .map(LinkSpeed::usb);
            out.push(UsbCandidate {
                hub: interface.clone(),
                port: port.index,
                key,
                current: connection.speed_mbps.map(LinkSpeed::usb),
                maximum: connection.maximum_mbps.map(LinkSpeed::usb),
                port_maximum,
                companion_port,
                companion_hub,
            });
        }
    }
    out
}

fn current_mbps(candidate: &UsbCandidate) -> u32 {
    match candidate.current {
        Some(LinkSpeed::Usb { mbps }) => mbps,
        _ => 0,
    }
}

fn maximum_mbps(candidate: &UsbCandidate) -> u32 {
    match candidate.maximum {
        Some(LinkSpeed::Usb { mbps }) => mbps,
        _ => 0,
    }
}

fn pick_faster(group: Vec<UsbCandidate>) -> UsbCandidate {
    let mut chosen: Option<UsbCandidate> = None;
    for candidate in group {
        let replace = chosen.as_ref().is_none_or(|current| {
            (current_mbps(&candidate), maximum_mbps(&candidate))
                > (current_mbps(current), maximum_mbps(current))
        });
        if replace {
            chosen = Some(candidate);
        }
    }
    chosen.expect("a group has at least one candidate")
}

fn make_link(candidate: &UsbCandidate, pairing: UsbPairing) -> Option<DeviceLink> {
    if candidate.current.is_none() && candidate.maximum.is_none() {
        return None;
    }
    Some(DeviceLink {
        current: candidate.current,
        maximum: candidate.maximum,
        port_maximum: candidate.port_maximum,
        usb_pairing: Some(pairing),
    })
}

fn resolve_usb(candidates: Vec<UsbCandidate>) -> HashMap<String, DeviceLink> {
    let mut groups: BTreeMap<String, Vec<UsbCandidate>> = BTreeMap::new();
    for candidate in candidates {
        groups
            .entry(candidate.key.to_ascii_lowercase())
            .or_default()
            .push(candidate);
    }
    let mut resolved = HashMap::new();
    for (key, mut group) in groups {
        let (chosen, pairing) = match group.len() {
            1 => (group.pop().expect("length one group"), UsbPairing::Single),
            2 => {
                let paired = group[0].points_to(&group[1]) || group[1].points_to(&group[0]);
                if paired {
                    (pick_faster(group), UsbPairing::Paired)
                } else {
                    (pick_faster(group), UsbPairing::Unconfirmed)
                }
            }
            _ => (pick_faster(group), UsbPairing::Unconfirmed),
        };
        if let Some(link) = make_link(&chosen, pairing) {
            resolved.insert(key, link);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::usb::{Connection, Hub, HubPort, PortConnector};
    use crate::hardware::disk_details::PcieLinkRate;

    fn usb_speed(mbps: u32) -> Option<LinkSpeed> {
        Some(LinkSpeed::Usb { mbps })
    }

    fn candidate(key: &str, hub: &str, port: u32, current: u32, maximum: u32) -> UsbCandidate {
        UsbCandidate {
            hub: hub.to_owned(),
            port,
            key: key.to_owned(),
            current: usb_speed(current),
            maximum: usb_speed(maximum),
            port_maximum: usb_speed(5_000),
            companion_port: None,
            companion_hub: None,
        }
    }

    #[test]
    fn single_connection_attaches_only_to_its_exact_driver_key() {
        let resolved = resolve_usb(vec![candidate("KEY_A", "hub1", 1, 480, 480)]);
        let link = resolved.get("key_a").copied().unwrap();
        assert_eq!(link.current, usb_speed(480));
        assert_eq!(link.maximum, usb_speed(480));
        assert_eq!(link.port_maximum, usb_speed(5_000));
        assert_eq!(link.usb_pairing, Some(UsbPairing::Single));
        assert!(!resolved.contains_key("key_b"));
    }

    #[test]
    fn split_hub_companions_are_paired_and_the_faster_side_is_used() {
        let mut low = candidate("KEY", "\\\\?\\HUB-2", 1, 480, 480);
        low.companion_port = Some(1);
        low.companion_hub = Some("\\\\?\\hub-3".into());
        let mut high = candidate("KEY", "\\\\?\\HUB-3", 1, 5_000, 5_000);
        high.port_maximum = usb_speed(5_000);
        let resolved = resolve_usb(vec![low, high]);
        let link = resolved.get("key").copied().unwrap();
        assert_eq!(link.current, usb_speed(5_000));
        assert_eq!(link.usb_pairing, Some(UsbPairing::Paired));
        // A companion pointing at the wrong port does not confirm the pair.
        let mut low = candidate("KEY", "\\\\?\\HUB-2", 1, 480, 480);
        low.companion_port = Some(2);
        low.companion_hub = Some("\\\\?\\hub-3".into());
        let high = candidate("KEY", "\\\\?\\HUB-3", 1, 5_000, 5_000);
        let resolved = resolve_usb(vec![low, high]);
        assert_eq!(
            resolved.get("key").unwrap().usb_pairing,
            Some(UsbPairing::Unconfirmed)
        );
    }

    #[test]
    fn unconfirmed_split_hub_keeps_values_but_marks_pairing() {
        let low = candidate("KEY", "hub2", 1, 480, 480);
        let high = candidate("KEY", "hub3", 2, 5_000, 5_000);
        let resolved = resolve_usb(vec![low, high.clone()]);
        let link = resolved.get("key").copied().unwrap();
        assert_eq!(link.current, usb_speed(5_000));
        assert_eq!(link.usb_pairing, Some(UsbPairing::Unconfirmed));
        // A third connection for one key is also unconfirmed.
        let extra = candidate("KEY", "hub4", 3, 480, 480);
        let resolved = resolve_usb(vec![extra, candidate("KEY", "hub2", 1, 480, 480), high]);
        assert_eq!(
            resolved.get("key").unwrap().usb_pairing,
            Some(UsbPairing::Unconfirmed)
        );
    }

    #[test]
    fn connections_without_reported_speeds_are_not_attached() {
        let mut missing = candidate("KEY", "hub", 1, 0, 0);
        missing.current = None;
        missing.maximum = None;
        let resolved = resolve_usb(vec![missing]);
        assert!(!resolved.contains_key("key"));
    }

    #[test]
    fn hub_ports_become_candidates_with_connector_companions() {
        let hubs = vec![CollectedHub {
            interface: "\\\\?\\hub-3".into(),
            hub: Hub {
                ports: vec![
                    HubPort {
                        index: 1,
                        protocols: Some(7),
                        connector: Some(PortConnector {
                            user_connectable: true,
                            type_c: false,
                            companion_port: Some(2),
                            companion_hub: Some("\\\\?\\HUB-2".into()),
                        }),
                        connection: Some(Connection {
                            speed_mbps: Some(5_000),
                            maximum_mbps: Some(5_000),
                            is_hub: false,
                            driver_key: Some("USB\\KEY".into()),
                        }),
                    },
                    HubPort {
                        index: 2,
                        protocols: Some(4),
                        connector: None,
                        connection: None,
                    },
                ],
            },
        }];
        let candidates = build_candidates(hubs);
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        assert_eq!(candidate.key, "USB\\KEY");
        assert_eq!(candidate.current, usb_speed(5_000));
        assert_eq!(candidate.port_maximum, usb_speed(5_000));
        assert_eq!(candidate.companion_port, Some(2));
        assert_eq!(candidate.companion_hub.as_deref(), Some("\\\\?\\HUB-2"));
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
