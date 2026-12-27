//! USB connectors, supported speeds and empty ports (HW-11).
//!
//! A physical USB connector is a 2.0 port and a 3.x port that name each other
//! as companions. The companion may be another port number on the same hub or a
//! port on a different hub. Companions are merged with the same check the link
//! judgment uses, so one connector is reported once. Interface paths can carry
//! serial numbers and are reduced to a stable hub number.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::LinkSpeed;
use super::links::{self, Companion};
use super::usb::{self, CollectedHub, HubPort};

/// Connector summary for the device page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbPorts {
    pub connectors: Vec<UsbConnector>,
    /// Confirmed connectors a user can plug into with both sides empty.
    pub empty: usize,
    /// Connectors whose port properties or companion could not be read.
    pub unconfirmed: usize,
}

/// One physical connector and its merged state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbConnector {
    /// Stable hub number in this list, assigned by sorted interface path.
    pub hub: u32,
    pub port: u32,
    pub companion_hub: Option<u32>,
    pub companion_port: Option<u32>,
    /// Fastest supported rate of either side: 1.1, 2.0 or 3.x only.
    pub maximum: Option<LinkSpeed>,
    pub type_c: bool,
    pub user_connectable: bool,
    pub in_use: bool,
    /// Position of the connected device in the device list, when matched.
    pub device: Option<usize>,
    /// Whether both port properties and the companion relation were read.
    pub confirmed: bool,
}

struct PortView<'a> {
    hub_id: u32,
    hub_key: String,
    port: &'a HubPort,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
        }
    }

    fn find(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            self.parent[index] = self.parent[self.parent[index]];
            index = self.parent[index];
        }
        index
    }

    fn union(&mut self, left: usize, right: usize) {
        let left = self.find(left);
        let right = self.find(right);
        if left != right {
            self.parent[right] = left;
        }
    }
}

fn device_indexes(driver_keys: &[Option<String>]) -> HashMap<String, Option<usize>> {
    let mut map: HashMap<String, Option<usize>> = HashMap::new();
    for (index, key) in driver_keys.iter().enumerate() {
        let Some(key) = key.as_deref().map(str::trim).filter(|key| !key.is_empty()) else {
            continue;
        };
        map.entry(key.to_ascii_lowercase())
            .and_modify(|known| *known = None)
            .or_insert(Some(index));
    }
    map
}

/// Builds connector summaries from the hubs read by the USB collector.
pub(crate) fn build(hubs: &[CollectedHub], driver_keys: &[Option<String>]) -> UsbPorts {
    if hubs.is_empty() {
        return UsbPorts::default();
    }

    let mut hub_paths: Vec<String> = hubs
        .iter()
        .map(|collected| links::normalize_hub(&collected.interface))
        .collect();
    hub_paths.sort();
    hub_paths.dedup();
    let hub_ids: HashMap<String, u32> = hub_paths
        .into_iter()
        .enumerate()
        .map(|(index, path)| (path, index as u32))
        .collect();

    let mut ports: Vec<PortView<'_>> = Vec::new();
    for collected in hubs {
        let hub_key = links::normalize_hub(&collected.interface);
        let Some(&hub_id) = hub_ids.get(&hub_key) else {
            continue;
        };
        for port in &collected.hub.ports {
            ports.push(PortView {
                hub_id,
                hub_key: hub_key.clone(),
                port,
            });
        }
    }
    ports.sort_by_key(|view| (view.hub_id, view.port.index));

    let port_map = links::port_map(hubs);
    let mut port_lookup: HashMap<(String, u32), usize> = HashMap::new();
    for (index, view) in ports.iter().enumerate() {
        port_lookup
            .entry((view.hub_key.clone(), view.port.index))
            .or_insert(index);
    }

    let mut sets = UnionFind::new(ports.len());
    let mut unread = vec![false; ports.len()];
    for (index, view) in ports.iter().enumerate() {
        if view.port.connector.is_none() || view.port.protocols.is_none() {
            unread[index] = true;
        }
        match links::companion_of(view.port, &port_map) {
            Companion::Present {
                hub,
                index: companion,
                ..
            } => match port_lookup.get(&(hub, companion)) {
                Some(&other) => sets.union(index, other),
                None => unread[index] = true,
            },
            Companion::None => {}
            Companion::Unknown => unread[index] = true,
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..ports.len() {
        let root = sets.find(index);
        groups.entry(root).or_default().push(index);
    }

    let connected_devices = device_indexes(driver_keys);
    let mut connectors = Vec::with_capacity(groups.len());
    let mut empty = 0usize;
    let mut unconfirmed = 0usize;
    for mut members in groups.into_values() {
        members.sort_by_key(|&index| (ports[index].hub_id, ports[index].port.index));
        let primary = members
            .iter()
            .copied()
            .find(|&index| ports[index].port.protocols.unwrap_or(0) & 0x4 != 0)
            .unwrap_or(members[0]);
        let companion = members.iter().copied().find(|&index| index != primary);

        let confirmed = members.iter().all(|&index| !unread[index]);
        let maximum = members
            .iter()
            .filter_map(|&index| {
                ports[index]
                    .port
                    .protocols
                    .and_then(usb::port_max_mbps)
                    .map(LinkSpeed::usb)
            })
            .max_by_key(|speed| match speed {
                LinkSpeed::Usb { mbps } => *mbps,
                LinkSpeed::Pcie { .. } => 0,
            });
        let type_c = members.iter().any(|&index| {
            ports[index]
                .port
                .connector
                .as_ref()
                .is_some_and(|connector| connector.type_c)
        });
        let user_connectable = members.iter().any(|&index| {
            ports[index]
                .port
                .connector
                .as_ref()
                .is_some_and(|connector| connector.user_connectable)
        });
        let in_use = members
            .iter()
            .any(|&index| ports[index].port.connection.is_some());
        let ordered = std::iter::once(primary)
            .chain(members.iter().copied().filter(|&index| index != primary));
        let device = ordered.into_iter().find_map(|index| {
            let connection = ports[index].port.connection.as_ref()?;
            let key = connection.driver_key.as_deref()?.to_ascii_lowercase();
            connected_devices.get(&key).copied().flatten()
        });

        if confirmed && user_connectable && !in_use {
            empty += 1;
        }
        if !confirmed {
            unconfirmed += 1;
        }

        connectors.push(UsbConnector {
            hub: ports[primary].hub_id,
            port: ports[primary].port.index,
            companion_hub: companion.map(|index| ports[index].hub_id),
            companion_port: companion.map(|index| ports[index].port.index),
            maximum,
            type_c,
            user_connectable,
            in_use,
            device,
            confirmed,
        });
    }
    connectors.sort_by_key(|connector| (connector.hub, connector.port));

    UsbPorts {
        connectors,
        empty,
        unconfirmed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::usb::{Connection, Hub, PortConnector};

    const A: &str = r"\\?\usb#hub_a#1";
    const B: &str = r"\\?\usb#hub_b#1";
    const C: &str = r"\\?\usb#hub_c#1";

    fn port(
        index: u32,
        protocols: u32,
        companion: Option<(u32, &str)>,
        connected: Option<(&str, u32)>,
        user_connectable: bool,
        type_c: bool,
    ) -> HubPort {
        HubPort {
            index,
            protocols: Some(protocols),
            connector: Some(PortConnector {
                user_connectable,
                type_c,
                companion_port: companion.map(|(port, _)| port),
                companion_hub: companion.map(|(_, hub)| hub.to_owned()),
            }),
            connection: connected.map(|(key, speed)| Connection {
                speed_mbps: Some(speed),
                maximum_mbps: Some(speed),
                is_hub: false,
                driver_key: Some(key.to_owned()),
            }),
        }
    }

    fn hub(interface: &str, ports: Vec<HubPort>) -> CollectedHub {
        CollectedHub {
            interface: interface.to_owned(),
            hub: Hub { ports },
        }
    }

    /// The real PC layout from the issue: hub A has four 3.x/2.0 pairs and six
    /// single ports; hub B's four 3.x ports pair with hub C's four 2.0 ports.
    fn measured_hubs() -> Vec<CollectedHub> {
        let mut a = Vec::new();
        for index in 1..=4 {
            a.push(port(index, 0x4, Some((index + 4, A)), None, true, false));
        }
        for index in 5..=8 {
            a.push(port(index, 0x3, Some((index - 4, A)), None, true, false));
        }
        for index in 9..=14 {
            a.push(port(index, 0x2, None, None, true, false));
        }
        let mut b = Vec::new();
        for index in 1..=4 {
            b.push(port(index, 0x4, Some((index, C)), None, true, false));
        }
        let mut c = Vec::new();
        for index in 1..=4 {
            let connected = match index {
                1 => Some(("KEY1", 480)),
                2 => Some(("KEY2", 480)),
                _ => None,
            };
            c.push(port(index, 0x3, Some((index, B)), connected, true, false));
        }
        vec![hub(A, a), hub(B, b), hub(C, c)]
    }

    fn keys() -> Vec<Option<String>> {
        vec![Some("KEY1".to_owned()), Some("KEY2".to_owned()), None]
    }

    #[test]
    fn measured_layout_merges_pairs_and_never_counts_one_connector_twice() {
        let ports = build(&measured_hubs(), &keys());
        // Hub A: 4 pairs + 6 singles. Hub B/C: 4 cross-hub pairs, one each.
        assert_eq!(ports.connectors.len(), 14);
        assert_eq!(ports.empty, 12);
        assert_eq!(ports.unconfirmed, 0);
        assert_eq!(
            ports
                .connectors
                .iter()
                .filter(|connector| connector.in_use)
                .count(),
            2
        );

        // Hub A paired connectors use both halves and reach 3.x.
        let paired = ports
            .connectors
            .iter()
            .find(|connector| connector.hub == 0 && connector.port == 1)
            .unwrap();
        assert_eq!(paired.companion_hub, Some(0));
        assert_eq!(paired.companion_port, Some(5));
        assert_eq!(paired.maximum, Some(LinkSpeed::Usb { mbps: 5_000 }));
        assert!(paired.confirmed);
        assert!(!paired.in_use);
        assert_eq!(paired.device, None);

        // Hub B's 3.x port 1 pairs with hub C's 2.0 port 1, where a device is.
        let cross = ports
            .connectors
            .iter()
            .find(|connector| connector.hub == 1 && connector.port == 1)
            .unwrap();
        assert_eq!(cross.companion_hub, Some(2));
        assert_eq!(cross.companion_port, Some(1));
        assert_eq!(cross.maximum, Some(LinkSpeed::Usb { mbps: 5_000 }));
        assert!(cross.in_use);
        assert_eq!(cross.device, Some(0));
        let second = ports
            .connectors
            .iter()
            .find(|connector| connector.hub == 1 && connector.port == 2)
            .unwrap();
        assert_eq!(second.device, Some(1));

        // No interface path or serial-bearing hub link reaches the screen type.
        let json = serde_json::to_string(&ports).unwrap();
        assert!(!json.contains("hub_a"));
        assert!(!json.contains("hub_b"));
        assert!(!json.contains("hub_c"));
    }

    #[test]
    fn unread_companion_hub_marks_connectors_unconfirmed_not_empty() {
        // Only hub B was read; hub C was skipped (timeout or removed).
        let only_b = vec![hub(B, measured_hubs()[1].hub.ports.clone())];
        let ports = build(&only_b, &keys());
        assert_eq!(ports.connectors.len(), 4);
        assert_eq!(ports.empty, 0);
        assert_eq!(ports.unconfirmed, 4);
        for connector in &ports.connectors {
            assert!(!connector.confirmed);
            assert!(!connector.in_use);
            assert_eq!(
                connector.companion_hub, None,
                "unread companion has no hub number"
            );
        }
    }

    #[test]
    fn missing_properties_are_unconfirmed_and_usb_c_is_reported() {
        let a = vec![
            HubPort {
                index: 1,
                protocols: Some(0x2),
                connector: None,
                connection: None,
            },
            HubPort {
                index: 2,
                protocols: None,
                connector: Some(PortConnector {
                    user_connectable: true,
                    type_c: true,
                    companion_port: None,
                    companion_hub: None,
                }),
                connection: None,
            },
            port(3, 0x4, None, None, true, true),
            port(4, 0x2, None, None, false, false),
        ];
        let ports = build(&[hub(A, a)], &[]);
        assert_eq!(ports.connectors.len(), 4);
        assert_eq!(ports.empty, 1);
        assert_eq!(ports.unconfirmed, 2);
        let find = |port: u32| {
            ports
                .connectors
                .iter()
                .find(|connector| connector.port == port)
                .unwrap()
        };
        assert!(!find(1).confirmed);
        assert!(!find(2).confirmed);
        assert!(find(3).confirmed);
        assert!(find(3).type_c);
        assert!(find(3).user_connectable);
        assert_eq!(find(3).maximum, Some(LinkSpeed::Usb { mbps: 5_000 }));
        assert!(find(4).confirmed);
        assert!(!find(4).user_connectable);
        assert_eq!(find(4).maximum, Some(LinkSpeed::Usb { mbps: 480 }));
    }

    #[test]
    fn one_side_type_c_and_connection_make_one_connector() {
        let pairs = vec![
            port(1, 0x4, Some((2, A)), None, false, true),
            port(2, 0x3, Some((1, A)), Some(("DEV", 480)), true, false),
        ];
        let ports = build(&[hub(A, pairs)], &[Some("dev".to_owned())]);
        assert_eq!(ports.connectors.len(), 1);
        assert_eq!(ports.empty, 0);
        assert_eq!(ports.unconfirmed, 0);
        let connector = &ports.connectors[0];
        assert_eq!(connector.port, 1);
        assert_eq!(connector.companion_port, Some(2));
        assert!(connector.type_c);
        assert!(connector.user_connectable);
        assert!(connector.in_use);
        assert_eq!(connector.device, Some(0));
        assert_eq!(connector.maximum, Some(LinkSpeed::Usb { mbps: 5_000 }));
    }

    #[test]
    fn duplicate_driver_key_gives_no_device_number() {
        let pairs = vec![port(1, 0x2, None, Some(("DUP", 480)), true, false)];
        let ports = build(
            &[hub(A, pairs)],
            &[Some("DUP".to_owned()), Some("dup".to_owned())],
        );
        assert_eq!(ports.connectors[0].device, None);
    }
}
