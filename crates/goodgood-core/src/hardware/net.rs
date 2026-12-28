//! Network adapters: throughput from the interface table, addresses from
//! GetAdaptersAddresses.

use std::collections::{HashMap, HashSet};
use std::mem::{align_of, size_of};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST,
    GET_ADAPTERS_ADDRESSES_FLAGS, GetAdaptersAddresses, GetIfTable2, IP_ADAPTER_ADDRESSES_LH,
    MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC};

use crate::util::{AlignedBuf, from_wide};

const ADDRESS_REFRESH: Duration = Duration::from_secs(10);
/// Windows leaves the gateway list empty unless it is asked for.
const ADDRESS_FLAGS: GET_ADAPTERS_ADDRESSES_FLAGS = GET_ADAPTERS_ADDRESSES_FLAGS(
    GAA_FLAG_SKIP_ANYCAST.0 | GAA_FLAG_SKIP_MULTICAST.0 | GAA_FLAG_INCLUDE_GATEWAYS.0,
);
const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_LOOPBACK: u32 = 24;
const IF_TYPE_WIFI: u32 = 71;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NicInfo {
    /// Stable interface LUID, as a string.
    pub id: String,
    /// User-visible connection name, e.g. `이더넷`, `WLAN`.
    pub name: String,
    /// Adapter model, e.g. `Intel(R) Wi-Fi 6E AX211`.
    pub description: String,
    /// `ethernet` | `wifi` | `virtual` | `other`
    pub kind: &'static str,
    /// Link speed in bits per second.
    pub link_speed: u64,
    pub mac: Option<String>,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub ipv4_gateways: Vec<String>,
    pub ipv6_gateways: Vec<String>,
    pub dns_servers: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NicStats {
    pub info: Arc<NicInfo>,
    /// Bytes per second.
    pub rx: u64,
    pub tx: u64,
}

pub(crate) struct NicTracker {
    prev: HashMap<u64, (u64, u64)>,
    infos: HashMap<u64, Arc<NicInfo>>,
    addresses: HashMap<u64, AddressSet>,
    addresses_at: Option<Instant>,
    last: Option<Instant>,
}

impl NicTracker {
    pub fn new() -> Self {
        Self {
            prev: HashMap::new(),
            infos: HashMap::new(),
            addresses: HashMap::new(),
            addresses_at: None,
            last: None,
        }
    }

    /// Drops the previous byte counters so the first sample after Modern
    /// Standby reports no rate averaged across the sleep.
    pub fn reset_baselines(&mut self) {
        self.prev.clear();
        self.last = None;
    }

    pub fn sample(&mut self) -> Vec<NicStats> {
        let now = Instant::now();
        let secs = self.last.map(|t| now.duration_since(t).as_secs_f64());
        self.last = Some(now);

        if self
            .addresses_at
            .is_none_or(|t| t.elapsed() > ADDRESS_REFRESH)
        {
            self.addresses = adapter_addresses();
            self.addresses_at = Some(now);
            self.infos.clear(); // rebuilt below with fresh addresses
        }

        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
            return Vec::new();
        }
        let rows = unsafe {
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
        };

        let mut out = Vec::new();
        let mut next_prev = HashMap::new();
        for row in rows {
            if !wanted(row) {
                continue;
            }
            let luid = unsafe { row.InterfaceLuid.Value };
            let info = self
                .infos
                .entry(luid)
                .or_insert_with(|| Arc::new(describe(row, self.addresses.get(&luid))))
                .clone();
            let (rx, tx) = match (self.prev.get(&luid), secs) {
                (Some(&(pin, pout)), Some(s)) if s > 0.0 => (
                    (row.InOctets.saturating_sub(pin) as f64 / s) as u64,
                    (row.OutOctets.saturating_sub(pout) as f64 / s) as u64,
                ),
                _ => (0, 0),
            };
            next_prev.insert(luid, (row.InOctets, row.OutOctets));
            out.push(NicStats { info, rx, tx });
        }
        unsafe { FreeMibTable(table.cast()) };
        self.prev = next_prev;

        // Physical adapters first, busiest-capable first.
        out.sort_by_key(|n| {
            (
                n.info.kind == "virtual",
                std::cmp::Reverse(n.info.link_speed),
            )
        });
        out
    }
}

/// Connected, non-loopback interfaces, excluding the per-filter-driver
/// duplicates Windows lists for every adapter.
fn wanted(row: &MIB_IF_ROW2) -> bool {
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    let hardware = flags & 0x01 != 0;
    let filter = flags & 0x02 != 0;
    if filter || row.Type == IF_TYPE_LOOPBACK || row.OperStatus != IfOperStatusUp {
        return false;
    }
    hardware || row.InOctets + row.OutOctets > 0
}

fn describe(row: &MIB_IF_ROW2, addrs: Option<&AddressSet>) -> NicInfo {
    let hardware = row.InterfaceAndOperStatusFlags._bitfield & 0x01 != 0;
    let mac_len = (row.PhysicalAddressLength as usize).min(row.PhysicalAddress.len());
    let mac = (mac_len == 6).then(|| {
        row.PhysicalAddress[..6]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join("-")
    });
    let addrs = addrs.cloned().unwrap_or_default();
    NicInfo {
        id: unsafe { row.InterfaceLuid.Value }.to_string(),
        name: from_wide(&row.Alias),
        description: from_wide(&row.Description),
        kind: match row.Type {
            _ if !hardware => "virtual",
            IF_TYPE_ETHERNET => "ethernet",
            IF_TYPE_WIFI => "wifi",
            _ => "other",
        },
        link_speed: row.ReceiveLinkSpeed.max(row.TransmitLinkSpeed),
        mac,
        ipv4: addrs.ipv4,
        ipv6: addrs.ipv6,
        ipv4_gateways: addrs.ipv4_gateways,
        ipv6_gateways: addrs.ipv6_gateways,
        dns_servers: addrs.dns_servers,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct AddressSet {
    ipv4: Vec<String>,
    ipv6: Vec<String>,
    ipv4_gateways: Vec<String>,
    ipv6_gateways: Vec<String>,
    dns_servers: Vec<String>,
}

enum IpAddress {
    V4(Ipv4Addr),
    V6(Ipv6Addr),
}

/// Addresses, gateways and DNS servers per interface LUID, all from one
/// `GetAdaptersAddresses` call.
fn adapter_addresses() -> HashMap<u64, AddressSet> {
    adapter_addresses_with_query(|buffer, size| unsafe {
        GetAdaptersAddresses(AF_UNSPEC.0 as u32, ADDRESS_FLAGS, None, Some(buffer), size)
    })
}

fn adapter_addresses_with_query(
    mut query: impl FnMut(*mut IP_ADAPTER_ADDRESSES_LH, &mut u32) -> u32,
) -> HashMap<u64, AddressSet> {
    let map = HashMap::new();
    let mut size = 16 * 1024u32;
    let mut buf = AlignedBuf::with_capacity(size as usize);
    let mut completed = false;
    for _ in 0..3 {
        let err = query(buf.as_mut_ptr().cast(), &mut size);
        match err {
            0 => {
                completed = true;
                break;
            }
            111 => buf.grow_to(size as usize), // ERROR_BUFFER_OVERFLOW
            _ => return map,
        }
    }
    // Failed calls do not provide a valid linked list, even after resizing.
    if !completed {
        crate::diagnostics::warn("network.addresses", crate::diagnostics::code(111));
        return map;
    }
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr(), buf.len()) };
    parse_adapter_addresses(bytes)
}

/// Parses a completed `GetAdaptersAddresses` buffer without trusting any
/// linked-list pointer: every node and sockaddr must lie inside `data`.
fn parse_adapter_addresses(data: &[u8]) -> HashMap<u64, AddressSet> {
    let mut map = HashMap::new();
    let buffer = BoundBuffer { data };
    let start: *const IP_ADAPTER_ADDRESSES_LH = data.as_ptr().cast();
    let mut cur = start;
    let mut adapters = HashSet::new();
    while !cur.is_null() {
        if !adapters.insert(cur as usize) {
            break;
        }
        let Some(adapter) = buffer.read(cur) else {
            break;
        };
        let mut set = AddressSet::default();
        let mut seen = HashSet::new();
        let mut unicast = adapter.FirstUnicastAddress;
        while !unicast.is_null() {
            if !seen.insert(unicast as usize) {
                break;
            }
            let Some(node) = buffer.read(unicast) else {
                break;
            };
            if let Some(ip) = socket_address(
                &buffer,
                node.Address.lpSockaddr as *const u8,
                node.Address.iSockaddrLength,
            ) {
                let prefix = node.OnLinkPrefixLength;
                match ip {
                    IpAddress::V4(ip) => set.ipv4.push(with_prefix(ip.to_string(), prefix, 32)),
                    IpAddress::V6(ip) if !ip.is_unicast_link_local() => {
                        set.ipv6.push(with_prefix(ip.to_string(), prefix, 128));
                    }
                    IpAddress::V6(_) => {}
                }
            }
            unicast = node.Next;
        }
        let mut seen = HashSet::new();
        let mut gateway = adapter.FirstGatewayAddress;
        while !gateway.is_null() {
            if !seen.insert(gateway as usize) {
                break;
            }
            let Some(node) = buffer.read(gateway) else {
                break;
            };
            if let Some(ip) = socket_address(
                &buffer,
                node.Address.lpSockaddr as *const u8,
                node.Address.iSockaddrLength,
            ) {
                match ip {
                    IpAddress::V4(ip) => set.ipv4_gateways.push(ip.to_string()),
                    IpAddress::V6(ip) => set.ipv6_gateways.push(ip.to_string()),
                }
            }
            gateway = node.Next;
        }
        let mut seen = HashSet::new();
        let mut dns = adapter.FirstDnsServerAddress;
        while !dns.is_null() {
            if !seen.insert(dns as usize) {
                break;
            }
            let Some(node) = buffer.read(dns) else {
                break;
            };
            if let Some(ip) = socket_address(
                &buffer,
                node.Address.lpSockaddr as *const u8,
                node.Address.iSockaddrLength,
            ) {
                match ip {
                    IpAddress::V4(ip) => set.dns_servers.push(ip.to_string()),
                    IpAddress::V6(ip) => set.dns_servers.push(ip.to_string()),
                }
            }
            dns = node.Next;
        }
        map.insert(unsafe { adapter.Luid.Value }, set);
        cur = adapter.Next;
    }
    map
}

struct BoundBuffer<'a> {
    data: &'a [u8],
}

impl<'a> BoundBuffer<'a> {
    fn range(&self, ptr: *const u8, len: usize) -> Option<&'a [u8]> {
        if ptr.is_null() {
            return None;
        }
        let start = self.data.as_ptr() as usize;
        let end = start.checked_add(self.data.len())?;
        let address = ptr as usize;
        let ptr_end = address.checked_add(len)?;
        if address < start || ptr_end > end {
            return None;
        }
        let offset = address - start;
        self.data.get(offset..offset.checked_add(len)?)
    }

    fn read<T>(&self, ptr: *const T) -> Option<&'a T> {
        if ptr.is_null() || !(ptr as usize).is_multiple_of(align_of::<T>()) {
            return None;
        }
        self.range(ptr.cast::<u8>(), size_of::<T>())?;
        Some(unsafe { &*ptr })
    }
}

fn socket_address(buffer: &BoundBuffer<'_>, sa: *const u8, len: i32) -> Option<IpAddress> {
    let len = usize::try_from(len).ok()?;
    let bytes = buffer.range(sa, len)?;
    if bytes.len() < 8 {
        return None;
    }
    let family = u16::from_le_bytes([bytes[0], bytes[1]]);
    if family == AF_INET.0 {
        Some(IpAddress::V4(Ipv4Addr::new(
            bytes[4], bytes[5], bytes[6], bytes[7],
        )))
    } else if family == AF_INET6.0 && bytes.len() >= 24 {
        let mut octets = [0u8; 16];
        octets.copy_from_slice(&bytes[8..24]);
        Some(IpAddress::V6(Ipv6Addr::from(octets)))
    } else {
        None
    }
}

fn with_prefix(address: String, prefix: u8, maximum: u8) -> String {
    if prefix > 0 && prefix <= maximum {
        format!("{address}/{prefix}")
    } else {
        address
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::NetworkManagement::IpHelper::{
        IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_DNS_SERVER_ADDRESS_XP, IP_ADAPTER_GATEWAY_ADDRESS_LH,
        IP_ADAPTER_UNICAST_ADDRESS_LH,
    };

    unsafe fn node<T>(base: *mut u8, offset: usize) -> *mut T {
        unsafe {
            let pointer = base.add(offset).cast::<T>();
            pointer.write(std::mem::zeroed());
            pointer
        }
    }

    unsafe fn sockaddr(base: *mut u8, offset: usize, family: u16, address: &[u8]) -> *mut u8 {
        let code = family.to_le_bytes();
        unsafe {
            let pointer = base.add(offset);
            std::ptr::write_bytes(pointer, 0, 32);
            std::ptr::copy_nonoverlapping(code.as_ptr(), pointer, 2);
            if family == AF_INET.0 {
                std::ptr::copy_nonoverlapping(address.as_ptr(), pointer.add(4), 4);
            } else {
                std::ptr::copy_nonoverlapping(address.as_ptr(), pointer.add(8), 16);
            }
            pointer
        }
    }

    #[test]
    fn gateways_are_requested() {
        assert_ne!(
            super::ADDRESS_FLAGS.0 & super::GAA_FLAG_INCLUDE_GATEWAYS.0,
            0
        );
    }

    #[test]
    fn exhausted_retries_never_consume_failed_output() {
        let mut calls = 0;
        let addresses = adapter_addresses_with_query(|buffer, size| {
            calls += 1;
            // The error-path contents are deliberately plausible, but invalid.
            unsafe {
                *buffer = IP_ADAPTER_ADDRESSES_LH::default();
                (*buffer).Luid.Value = 123;
            }
            *size *= 2;
            111
        });
        assert_eq!(calls, 3);
        assert!(addresses.is_empty());
    }

    #[test]
    fn successful_retry_uses_only_the_completed_response() {
        let mut calls = 0;
        let addresses = adapter_addresses_with_query(|buffer, size| {
            calls += 1;
            unsafe {
                *buffer = IP_ADAPTER_ADDRESSES_LH::default();
                (*buffer).Luid.Value = if calls == 1 { 123 } else { 456 };
            }
            if calls == 1 {
                *size *= 2;
                111
            } else {
                0
            }
        });
        assert_eq!(calls, 2);
        assert_eq!(addresses.len(), 1);
        assert!(addresses.contains_key(&456));
    }

    #[test]
    fn other_errors_discard_the_output_immediately() {
        let mut calls = 0;
        let addresses = adapter_addresses_with_query(|buffer, _| {
            calls += 1;
            unsafe {
                *buffer = IP_ADAPTER_ADDRESSES_LH::default();
                (*buffer).Luid.Value = 123;
            }
            5
        });
        assert_eq!(calls, 1);
        assert!(addresses.is_empty());
    }

    #[test]
    fn one_query_reads_prefixes_gateways_and_dns_in_order() {
        let mut storage = vec![0u64; 512];
        let base = storage.as_mut_ptr().cast::<u8>();
        let v6 = |bytes: [u8; 16]| bytes;
        unsafe {
            let adapter = node::<IP_ADAPTER_ADDRESSES_LH>(base, 0);
            (*adapter).Luid.Value = 0x1234;

            let u1 = node::<IP_ADAPTER_UNICAST_ADDRESS_LH>(base, 0x400);
            (*u1).Address.lpSockaddr = sockaddr(base, 0xa00, AF_INET.0, &[192, 0, 2, 10]).cast();
            (*u1).Address.iSockaddrLength = 16;
            (*u1).OnLinkPrefixLength = 24;
            let u2 = node::<IP_ADAPTER_UNICAST_ADDRESS_LH>(base, 0x440);
            (*u2).Address.lpSockaddr = sockaddr(base, 0xa40, AF_INET.0, &[192, 0, 2, 20]).cast();
            (*u2).Address.iSockaddrLength = 16;
            (*u2).OnLinkPrefixLength = 32;
            let u3 = node::<IP_ADAPTER_UNICAST_ADDRESS_LH>(base, 0x480);
            (*u3).Address.lpSockaddr = sockaddr(
                base,
                0xa80,
                AF_INET6.0,
                &v6([
                    0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
                ]),
            )
            .cast();
            (*u3).Address.iSockaddrLength = 28;
            (*u3).OnLinkPrefixLength = 64;
            let u4 = node::<IP_ADAPTER_UNICAST_ADDRESS_LH>(base, 0x4c0);
            (*u4).Address.lpSockaddr = sockaddr(
                base,
                0xac0,
                AF_INET6.0,
                &v6([0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
            )
            .cast();
            (*u4).Address.iSockaddrLength = 28;
            (*u4).OnLinkPrefixLength = 64;
            (*u1).Next = u2;
            (*u2).Next = u3;
            (*u3).Next = u4;
            (*adapter).FirstUnicastAddress = u1;

            let g1 = node::<IP_ADAPTER_GATEWAY_ADDRESS_LH>(base, 0x600);
            (*g1).Address.lpSockaddr = sockaddr(base, 0xb00, AF_INET.0, &[192, 0, 2, 1]).cast();
            (*g1).Address.iSockaddrLength = 16;
            let g2 = node::<IP_ADAPTER_GATEWAY_ADDRESS_LH>(base, 0x640);
            (*g2).Address.lpSockaddr = sockaddr(
                base,
                0xb40,
                AF_INET6.0,
                &v6([0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
            )
            .cast();
            (*g2).Address.iSockaddrLength = 28;
            (*g1).Next = g2;
            (*adapter).FirstGatewayAddress = g1;

            let d1 = node::<IP_ADAPTER_DNS_SERVER_ADDRESS_XP>(base, 0x800);
            (*d1).Address.lpSockaddr = sockaddr(base, 0xc00, AF_INET.0, &[192, 0, 2, 53]).cast();
            (*d1).Address.iSockaddrLength = 16;
            let d2 = node::<IP_ADAPTER_DNS_SERVER_ADDRESS_XP>(base, 0x840);
            (*d2).Address.lpSockaddr = sockaddr(
                base,
                0xc40,
                AF_INET6.0,
                &v6([
                    0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x53,
                ]),
            )
            .cast();
            (*d2).Address.iSockaddrLength = 28;
            let d3 = node::<IP_ADAPTER_DNS_SERVER_ADDRESS_XP>(base, 0x880);
            (*d3).Address.lpSockaddr = sockaddr(base, 0xc80, AF_INET.0, &[192, 0, 2, 54]).cast();
            (*d3).Address.iSockaddrLength = 16;
            (*d1).Next = d2;
            (*d2).Next = d3;
            (*adapter).FirstDnsServerAddress = d1;
        }
        let data = unsafe { std::slice::from_raw_parts(base, storage.len() * 8) };
        let map = parse_adapter_addresses(data);
        let set = map.get(&0x1234).unwrap();
        assert_eq!(
            set.ipv4.iter().map(String::as_str).collect::<Vec<_>>(),
            ["192.0.2.10/24", "192.0.2.20/32"]
        );
        assert_eq!(
            set.ipv6.iter().map(String::as_str).collect::<Vec<_>>(),
            ["2001:db8::10/64"]
        );
        assert_eq!(
            set.ipv4_gateways
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["192.0.2.1"]
        );
        assert_eq!(
            set.ipv6_gateways
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["2001:db8::1"]
        );
        assert_eq!(
            set.dns_servers
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["192.0.2.53", "2001:db8::53", "192.0.2.54"]
        );
        assert_eq!(with_prefix("192.0.2.1".into(), 0, 32), "192.0.2.1");
        assert_eq!(with_prefix("192.0.2.1".into(), 33, 32), "192.0.2.1");
    }

    #[test]
    fn linked_lists_stay_inside_the_buffer_and_cycles_end() {
        let mut storage = vec![0u64; 64];
        let length = storage.len() * 8;
        let base = storage.as_mut_ptr().cast::<u8>();
        unsafe {
            let adapter = node::<IP_ADAPTER_ADDRESSES_LH>(base, 0);
            (*adapter).Luid.Value = 7;
            (*adapter).Next = adapter;
            let unicast = node::<IP_ADAPTER_UNICAST_ADDRESS_LH>(base, 0x100);
            (*adapter).FirstUnicastAddress = unicast;
            (*unicast).Next = unicast;
            (*unicast).Address.lpSockaddr = base.wrapping_add(length + 16).cast();
            (*unicast).Address.iSockaddrLength = 16;
            (*unicast).OnLinkPrefixLength = 24;
            (*adapter).FirstGatewayAddress = base.add(length - 8).cast();
            (*adapter).FirstDnsServerAddress = base.wrapping_add(length + 64).cast();
        }
        let data = unsafe { std::slice::from_raw_parts(base, length) };
        let map = parse_adapter_addresses(data);
        assert_eq!(map.len(), 1);
        let set = map.get(&7).unwrap();
        assert!(set.ipv4.is_empty());
        assert!(set.ipv4_gateways.is_empty());
        assert!(set.dns_servers.is_empty());
        // A partial adapter node does not cross the end of the buffer.
        assert!(parse_adapter_addresses(&[0u8; 8]).is_empty());
    }
}
