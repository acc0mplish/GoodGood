// Reference: Plugged (https://github.com/TriptoAfsin/plugged), commit ff614fd,
// crates/plugged-windows/src/windows/usb.rs (hub IOCTL constants and structure
// layouts only).
// Copyright (C) 2026 Plugged contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// Rewritten on 2026-12-28 for GoodGood: zero-access handles only, bounded
// response checks, and per-hub worker isolation with timeouts.

//! USB hub port speeds from the hub driver's information IOCTLs.
//!
//! Hubs are opened with access 0 only and closed as soon as their ports have
//! been read. Only the information queries are sent: no descriptor request goes
//! to a device and no port is reset or re-enumerated. Each hub is read on its
//! own worker thread; a hub that does not answer within the timeout is left out
//! and is not queried again until its previous request has finished.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{GUID, PCWSTR};

use crate::devices::LinkReadStatus;
use crate::util::{AlignedBuf, OwnedHandle};

/// GUID_DEVINTERFACE_USB_HUB.
const HUB_INTERFACE: GUID = GUID::from_u128(0xf18a0e88_c30c_11d0_8815_00a0c906bed8);

/// CTL_CODE(FILE_DEVICE_USB, function, METHOD_BUFFERED, FILE_ANY_ACCESS).
const fn usb_ioctl(function: u32) -> u32 {
    (0x22 << 16) | (function << 2)
}
const GET_NODE_INFORMATION: u32 = usb_ioctl(258);
const GET_NODE_CONNECTION_DRIVERKEY_NAME: u32 = usb_ioctl(264);
const GET_NODE_CONNECTION_INFORMATION_EX: u32 = usb_ioctl(274);
const GET_PORT_CONNECTOR_PROPERTIES: u32 = usb_ioctl(278);
const GET_NODE_CONNECTION_INFORMATION_EX_V2: u32 = usb_ioctl(279);

const MAX_HUBS: usize = 128;
const MAX_HUB_PORTS: u32 = 127;
const MAX_INTERFACE_CHARS: usize = 2_048;
const MAX_DRIVER_KEY_CHARS: usize = 512;
const MAX_COMPANION_CHARS: usize = 256;
const MAX_OPEN_PIPES: usize = 32;

const NODE_INFO_BYTES: usize = 80;
const CONNECTION_EX_BASE: usize = 35;
const CONNECTION_EX_BYTES: usize = CONNECTION_EX_BASE + MAX_OPEN_PIPES * 11;
const V2_BYTES: usize = 16;
const PORT_PROPERTIES_BYTES: usize = 16 + 2 * MAX_COMPANION_CHARS;
const DRIVER_KEY_BYTES: usize = 8 + 2 * MAX_DRIVER_KEY_CHARS;

/// Longest wait for all hubs of one list read before a slow one is skipped.
pub(crate) const HUB_TIMEOUT: Duration = Duration::from_millis(100);

// USB_NODE_CONNECTION_INFORMATION_EX_V2_FLAGS (usbioctl.h).
const OPERATING_AT_SUPER: u32 = 1 << 0;
const SUPER_CAPABLE: u32 = 1 << 1;
const OPERATING_AT_SUPER_PLUS: u32 = 1 << 2;
const SUPER_PLUS_CAPABLE: u32 = 1 << 3;

#[derive(Clone, Debug)]
pub(crate) struct CollectedHub {
    /// Device interface path, lowercase. Used to match companion hubs only.
    pub interface: String,
    pub hub: Hub,
}

#[derive(Clone, Debug)]
pub(crate) struct Hub {
    pub ports: Vec<HubPort>,
}

#[derive(Clone, Debug)]
pub(crate) struct HubPort {
    pub index: u32,
    /// USB_PROTOCOLS reported for the port: 1 = 1.1, 2 = 2.0, 4 = 3.x.
    pub protocols: Option<u32>,
    pub connector: Option<PortConnector>,
    pub connection: Option<Connection>,
}

#[derive(Clone, Debug)]
pub(crate) struct PortConnector {
    #[allow(dead_code)]
    pub user_connectable: bool,
    #[allow(dead_code)]
    pub type_c: bool,
    pub companion_port: Option<u32>,
    pub companion_hub: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Connection {
    /// Operating speed in Mbps, capped at the 10,000 "10 Gbps or faster" value.
    pub speed_mbps: Option<u32>,
    /// Fastest speed Windows says the device supports, capped likewise.
    pub maximum_mbps: Option<u32>,
    #[allow(dead_code)]
    pub is_hub: bool,
    /// The attached device's driver key, matching DEVPKEY_Device_Driver.
    pub driver_key: Option<String>,
}

#[derive(Clone, Debug)]
struct V2Info {
    protocols: u32,
    flags: u32,
}

#[derive(Clone, Copy, Debug)]
struct ConnectionRaw {
    speed: u8,
    is_hub: bool,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn parse_node_info(bytes: &[u8]) -> Option<u32> {
    // USB_NODE_INFORMATION: NodeType (ULONG), then USB_HUB_DESCRIPTOR whose
    // bLength is at offset 4 and bNumberOfPorts at offset 6.
    if bytes.len() < 7 || u32_at(bytes, 0) != 0 {
        return None;
    }
    if bytes[4] < 7 {
        return None;
    }
    let ports = u32::from(bytes[6]);
    (1..=MAX_HUB_PORTS).contains(&ports).then_some(ports)
}

fn parse_v2(bytes: &[u8]) -> Option<V2Info> {
    // USB_NODE_CONNECTION_INFORMATION_EX_V2: ConnectionIndex, Length,
    // SupportedUsbProtocols, Flags.
    if bytes.len() < V2_BYTES || u32_at(bytes, 4) < V2_BYTES as u32 {
        return None;
    }
    Some(V2Info {
        protocols: u32_at(bytes, 8) & 0x7,
        flags: u32_at(bytes, 12),
    })
}

fn parse_connection_ex(bytes: &[u8]) -> Option<ConnectionRaw> {
    // USB_NODE_CONNECTION_INFORMATION_EX (packed): ConnectionIndex @0,
    // DeviceDescriptor @4 (bLength @4), Speed @23, DeviceIsHub @24,
    // NumberOfOpenPipes @27, ConnectionStatus @31, PipeList @35.
    if bytes.len() < CONNECTION_EX_BASE || bytes[4] != 18 {
        return None;
    }
    if u32_at(bytes, 31) != 1 {
        return None; // not DeviceConnected
    }
    let speed = bytes[23];
    if speed > 3 {
        return None;
    }
    let pipes = u32_at(bytes, 27) as usize;
    if pipes > MAX_OPEN_PIPES || bytes.len() < CONNECTION_EX_BASE + pipes * 11 {
        return None;
    }
    Some(ConnectionRaw {
        speed,
        is_hub: bytes[24] != 0,
    })
}

fn parse_driver_key(bytes: &[u8]) -> Option<String> {
    // USB_NODE_CONNECTION_DRIVERKEY_NAME: ConnectionIndex, ActualLength,
    // DriverKeyName (WCHAR[]).
    if bytes.len() < 8 {
        return None;
    }
    let actual = u32_at(bytes, 4) as usize;
    if actual != 0 && actual > DRIVER_KEY_BYTES {
        return None;
    }
    let words = ((bytes.len() - 8) / 2).min(MAX_DRIVER_KEY_CHARS);
    let mut units = Vec::with_capacity(words);
    for pair in bytes[8..8 + words * 2].as_chunks::<2>().0 {
        let unit = u16::from_le_bytes(*pair);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    if units.is_empty() {
        return None;
    }
    let text = String::from_utf16_lossy(&units);
    super::text::clean(&text, MAX_DRIVER_KEY_CHARS)
}

fn parse_port_connector(bytes: &[u8]) -> Option<PortConnector> {
    // USB_PORT_CONNECTOR_PROPERTIES: ConnectionIndex, ActualLength,
    // UsbPortProperties @8 (bit 0 user-connectable, bit 3 Type-C),
    // CompanionIndex @12, CompanionPortNumber @14, CompanionHubSymLnk @16.
    if bytes.len() < 16 {
        return None;
    }
    let actual = u32_at(bytes, 4) as usize;
    if actual != 0 && actual > PORT_PROPERTIES_BYTES {
        return None;
    }
    let properties = u32_at(bytes, 8);
    let companion_port = match u16_at(bytes, 14) {
        0 => None,
        port => Some(u32::from(port)),
    };
    let words = ((bytes.len() - 16) / 2).min(MAX_COMPANION_CHARS);
    let mut units = Vec::with_capacity(words);
    for pair in bytes[16..16 + words * 2].as_chunks::<2>().0 {
        let unit = u16::from_le_bytes(*pair);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    let companion_hub = if units.is_empty() {
        None
    } else {
        super::text::clean(&String::from_utf16_lossy(&units), MAX_COMPANION_CHARS)
    };
    Some(PortConnector {
        user_connectable: properties & 1 != 0,
        type_c: properties & 8 != 0,
        companion_port,
        companion_hub,
    })
}

/// Operating speed from the hub's reported speed value and V2 flags. Hubs leave
/// a SuperSpeed connection at the high-speed value in the older structure, so
/// the flags decide first.
pub(crate) fn reported_speed_mbps(speed: u8, flags: u32) -> Option<u32> {
    if flags & OPERATING_AT_SUPER_PLUS != 0 {
        return Some(10_000);
    }
    if flags & OPERATING_AT_SUPER != 0 {
        return Some(5_000);
    }
    match speed {
        // USB_DEVICE_SPEED: 0 low (1.5 Mbps, stored as 1), 1 full, 2 high, 3 super.
        0 => Some(1),
        1 => Some(12),
        2 => Some(480),
        3 => Some(5_000),
        _ => None,
    }
}

/// Fastest speed Windows reports for the device. Only SuperSpeed support is
/// reported: the USB version in the descriptor is not a speed (most mice and
/// keyboards declare 2.0 and run at 12 Mbps by design), so any other device
/// counts as running at its own speed.
pub(crate) fn maximum_speed_mbps(flags: u32, current: Option<u32>) -> Option<u32> {
    let current = current?;
    let reported = if flags & SUPER_PLUS_CAPABLE != 0 {
        10_000
    } else if flags & SUPER_CAPABLE != 0 {
        5_000
    } else {
        current
    };
    Some(reported.max(current))
}

/// Port maximum from the reported protocols, capped at the 3.x value because
/// Windows does not distinguish faster port rates.
pub(crate) fn port_max_mbps(protocols: u32) -> Option<u32> {
    if protocols & 0x4 != 0 {
        Some(5_000)
    } else if protocols & 0x2 != 0 {
        Some(480)
    } else if protocols & 0x1 != 0 {
        Some(12)
    } else {
        None
    }
}

struct HandleSet(HDEVINFO);

impl Drop for HandleSet {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// Opens a hub with access 0. Nothing is ever written through the handle, so
/// there is no path that reopens it with write access.
fn open_hub(path: &str) -> Option<OwnedHandle> {
    let wide = crate::util::wide(path);
    unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()
    .map(OwnedHandle)
}

/// One buffered IOCTL where the input and output share `buffer`.
fn ioctl(handle: &OwnedHandle, code: u32, buffer: &mut [u8]) -> Option<usize> {
    let len = u32::try_from(buffer.len()).ok()?;
    let mut returned = 0u32;
    let pointer = buffer.as_mut_ptr().cast::<c_void>();
    unsafe {
        DeviceIoControl(
            handle.0,
            code,
            Some(pointer.cast_const()),
            len,
            Some(pointer),
            len,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    let got = returned as usize;
    (got <= buffer.len()).then_some(got)
}

fn read_driver_key(handle: &OwnedHandle, index: u32) -> Option<String> {
    let mut buffer = vec![0u8; DRIVER_KEY_BYTES];
    buffer[..4].copy_from_slice(&index.to_le_bytes());
    let got = ioctl(handle, GET_NODE_CONNECTION_DRIVERKEY_NAME, &mut buffer)?;
    parse_driver_key(&buffer[..got])
}

fn read_connection(handle: &OwnedHandle, index: u32, flags: u32) -> Option<Connection> {
    let mut buffer = vec![0u8; CONNECTION_EX_BYTES];
    buffer[..4].copy_from_slice(&index.to_le_bytes());
    let got = ioctl(handle, GET_NODE_CONNECTION_INFORMATION_EX, &mut buffer)?;
    let raw = parse_connection_ex(&buffer[..got])?;
    let speed_mbps = reported_speed_mbps(raw.speed, flags);
    let maximum_mbps = maximum_speed_mbps(flags, speed_mbps);
    Some(Connection {
        speed_mbps,
        maximum_mbps,
        is_hub: raw.is_hub,
        driver_key: read_driver_key(handle, index),
    })
}

fn read_port(handle: &OwnedHandle, index: u32) -> HubPort {
    let mut v2 = [0u8; V2_BYTES];
    v2[..4].copy_from_slice(&index.to_le_bytes());
    v2[4..8].copy_from_slice(&(V2_BYTES as u32).to_le_bytes());
    v2[8..12].copy_from_slice(&7u32.to_le_bytes());
    let info = ioctl(handle, GET_NODE_CONNECTION_INFORMATION_EX_V2, &mut v2)
        .and_then(|got| parse_v2(&v2[..got]));
    let protocols = info.as_ref().map(|value| value.protocols);
    let flags = info.as_ref().map_or(0, |value| value.flags);

    let mut connector_buffer = vec![0u8; PORT_PROPERTIES_BYTES];
    connector_buffer[..4].copy_from_slice(&index.to_le_bytes());
    let connector = ioctl(handle, GET_PORT_CONNECTOR_PROPERTIES, &mut connector_buffer)
        .and_then(|got| parse_port_connector(&connector_buffer[..got]));

    HubPort {
        index,
        protocols,
        connector,
        connection: read_connection(handle, index, flags),
    }
}

fn query_hub(path: &str) -> Option<Hub> {
    let handle = open_hub(path)?;
    let mut info = [0u8; NODE_INFO_BYTES];
    let got = ioctl(&handle, GET_NODE_INFORMATION, &mut info)?;
    let count = parse_node_info(&info[..got])?;
    let ports = (1..=count).map(|index| read_port(&handle, index)).collect();
    Some(Hub { ports })
}

fn enumerate_hub_interfaces() -> Option<Vec<String>> {
    let set = HandleSet(unsafe {
        SetupDiGetClassDevsW(
            Some(&HUB_INTERFACE),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
        .ok()?
    });
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for ordinal in 0..MAX_HUBS as u32 {
        let mut interface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe {
            SetupDiEnumDeviceInterfaces(set.0, None, &HUB_INTERFACE, ordinal, &mut interface)
        }
        .is_err()
        {
            break;
        }
        let mut needed = 0;
        unsafe {
            let _ = SetupDiGetDeviceInterfaceDetailW(
                set.0,
                &interface,
                None,
                0,
                Some(&mut needed),
                None,
            );
        }
        if !(size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32..=64 * 1024).contains(&needed) {
            continue;
        }
        let mut storage = AlignedBuf::with_capacity(needed as usize);
        let detail = storage
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(set.0, &interface, Some(detail), needed, None, None)
        }
        .is_err()
        {
            continue;
        }
        let path_offset = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        let slice = unsafe {
            std::slice::from_raw_parts(
                storage.as_ptr().add(path_offset).cast::<u16>(),
                (needed as usize - path_offset) / 2,
            )
        };
        let Some(end) = slice.iter().position(|&word| word == 0) else {
            continue;
        };
        if end == 0 || end > MAX_INTERFACE_CHARS {
            continue;
        }
        let path = String::from_utf16_lossy(&slice[..end]).to_ascii_lowercase();
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    Some(paths)
}

type Query = Arc<dyn Fn(&str) -> Option<Hub> + Send + Sync>;

#[derive(Clone)]
enum SlotStatus {
    Idle,
    InFlight,
    Ready(Option<Hub>),
}

struct Slot {
    id: u64,
    status: SlotStatus,
}

struct PoolState {
    slots: HashMap<String, Slot>,
    next_id: u64,
}

struct HubPool {
    state: Mutex<PoolState>,
    wake: Condvar,
}

impl HubPool {
    fn new() -> Self {
        Self {
            state: Mutex::new(PoolState {
                slots: HashMap::new(),
                next_id: 1,
            }),
            wake: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

fn global_pool() -> &'static Arc<HubPool> {
    static POOL: OnceLock<Arc<HubPool>> = OnceLock::new();
    POOL.get_or_init(|| Arc::new(HubPool::new()))
}

/// Reads every hub, returning those that answered within the timeout.
pub(crate) fn collect_hubs() -> (Vec<CollectedHub>, LinkReadStatus) {
    let query: Query = Arc::new(query_hub);
    collect_with(
        global_pool(),
        enumerate_hub_interfaces(),
        HUB_TIMEOUT,
        query,
    )
}

fn collect_with(
    pool: &Arc<HubPool>,
    paths: Option<Vec<String>>,
    timeout: Duration,
    query: Query,
) -> (Vec<CollectedHub>, LinkReadStatus) {
    let Some(paths) = paths else {
        return (Vec::new(), LinkReadStatus::Unavailable);
    };
    let mut seen = HashSet::new();
    let mut unique: Vec<String> = paths
        .into_iter()
        .map(|path| path.to_ascii_lowercase())
        .filter(|path| seen.insert(path.clone()))
        .collect();
    let mut timeouts = 0usize;
    if unique.len() > MAX_HUBS {
        timeouts += unique.len() - MAX_HUBS;
        unique.truncate(MAX_HUBS);
    }
    let present: HashSet<String> = unique.iter().cloned().collect();

    let mut results: HashMap<String, Option<Hub>> = HashMap::new();
    let mut failures = 0usize;
    let mut pending: Vec<(String, u64)> = Vec::new();
    let mut to_spawn: Vec<(String, u64)> = Vec::new();
    {
        let mut state = pool.lock();
        state.slots.retain(|path, slot| {
            present.contains(path) || matches!(slot.status, SlotStatus::InFlight)
        });
        for path in &unique {
            if !state.slots.contains_key(path) {
                let id = state.next_id;
                state.next_id += 1;
                state.slots.insert(
                    path.clone(),
                    Slot {
                        id,
                        status: SlotStatus::Idle,
                    },
                );
            }
            let slot = state.slots.get_mut(path).expect("slot inserted above");
            match slot.status.clone() {
                SlotStatus::Idle => {
                    slot.status = SlotStatus::InFlight;
                    to_spawn.push((path.clone(), slot.id));
                }
                SlotStatus::InFlight => {
                    // A previous request is still running: skip without waiting.
                    timeouts += 1;
                }
                SlotStatus::Ready(result) => {
                    slot.status = SlotStatus::Idle;
                    results.insert(path.clone(), result);
                }
            }
        }
    }

    for (path, id) in to_spawn {
        let pool_clone = Arc::clone(pool);
        let query_clone = Arc::clone(&query);
        let thread_path = path.clone();
        let spawned = thread::Builder::new()
            .name("goodgood-usb-hub".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| query_clone(&thread_path)))
                    .ok()
                    .flatten();
                let mut state = pool_clone.lock();
                if let Some(slot) = state.slots.get_mut(&thread_path)
                    && slot.id == id
                {
                    slot.status = SlotStatus::Ready(result);
                    pool_clone.wake.notify_all();
                }
            });
        if spawned.is_ok() {
            pending.push((path, id));
        } else {
            let mut state = pool.lock();
            if let Some(slot) = state.slots.get_mut(&path)
                && slot.id == id
            {
                slot.status = SlotStatus::Idle;
            }
            failures += 1;
        }
    }

    let deadline = Instant::now() + timeout;
    loop {
        let mut state = pool.lock();
        let mut remaining = Vec::new();
        for (path, id) in pending.drain(..) {
            let ready = {
                let Some(slot) = state.slots.get_mut(&path) else {
                    results.insert(path.clone(), None);
                    continue;
                };
                if slot.id != id {
                    results.insert(path.clone(), None);
                    continue;
                }
                match &slot.status {
                    SlotStatus::InFlight => None,
                    SlotStatus::Idle => Some(None),
                    SlotStatus::Ready(_) => {
                        let old = std::mem::replace(&mut slot.status, SlotStatus::Idle);
                        if let SlotStatus::Ready(result) = old {
                            Some(result)
                        } else {
                            Some(None)
                        }
                    }
                }
            };
            match ready {
                Some(result) => {
                    results.insert(path, result);
                }
                None => remaining.push((path, id)),
            }
        }
        pending = remaining;
        if pending.is_empty() {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let _ = pool
            .wake
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(|error| error.into_inner());
    }
    // Still-running requests keep their slots InFlight until their thread ends.
    timeouts += pending.len();

    let mut hubs = Vec::new();
    let mut successes = 0usize;
    for path in &unique {
        if let Some(result) = results.remove(path) {
            match result {
                Some(hub) => {
                    successes += 1;
                    hubs.push(CollectedHub {
                        interface: path.clone(),
                        hub,
                    });
                }
                None => failures += 1,
            }
        }
    }
    let status = if failures == 0 && timeouts == 0 {
        LinkReadStatus::Complete
    } else if successes == 0 {
        LinkReadStatus::Unavailable
    } else {
        LinkReadStatus::Partial
    };
    (hubs, status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn empty_hub() -> Hub {
        Hub { ports: Vec::new() }
    }

    #[test]
    fn reported_speed_uses_windows_values_and_10g_bucket() {
        assert_eq!(reported_speed_mbps(0, 0), Some(1));
        assert_eq!(reported_speed_mbps(1, 0), Some(12));
        assert_eq!(reported_speed_mbps(2, 0), Some(480));
        assert_eq!(reported_speed_mbps(3, 0), Some(5_000));
        // Values a USB 3.2 hub reported on a real PC: the old field says 2.
        assert_eq!(reported_speed_mbps(2, 0x3), Some(5_000));
        assert_eq!(reported_speed_mbps(2, 0xf), Some(10_000));
        // Capable of SuperSpeed but running at 480 Mbps.
        assert_eq!(reported_speed_mbps(2, 0x2), Some(480));
        assert_eq!(reported_speed_mbps(4, 0), None);
    }

    #[test]
    fn only_reported_superspeed_support_raises_the_maximum() {
        assert_eq!(maximum_speed_mbps(0x2, Some(480)), Some(5_000));
        assert_eq!(maximum_speed_mbps(0xa, Some(480)), Some(10_000));
        assert_eq!(maximum_speed_mbps(0xb, Some(5_000)), Some(10_000));
        assert_eq!(maximum_speed_mbps(0x3, Some(5_000)), Some(5_000));
        // A keyboard at 12 Mbps is as fast as it gets.
        assert_eq!(maximum_speed_mbps(0, Some(12)), Some(12));
        assert_eq!(maximum_speed_mbps(0x2, None), None);
    }

    #[test]
    fn port_maximum_distinguishes_reported_protocols_only() {
        assert_eq!(port_max_mbps(0), None);
        assert_eq!(port_max_mbps(1), Some(12));
        assert_eq!(port_max_mbps(3), Some(480));
        assert_eq!(port_max_mbps(7), Some(5_000));
        assert_eq!(port_max_mbps(4), Some(5_000));
    }

    #[test]
    fn node_info_validates_length_and_port_count() {
        let mut bytes = [0u8; NODE_INFO_BYTES];
        bytes[4] = 9; // hub descriptor bLength
        bytes[6] = 4; // bNumberOfPorts
        assert_eq!(parse_node_info(&bytes), Some(4));
        assert_eq!(parse_node_info(&bytes[..6]), None);
        bytes[6] = 0;
        assert_eq!(parse_node_info(&bytes), None);
        bytes[6] = (MAX_HUB_PORTS + 1) as u8;
        assert_eq!(parse_node_info(&bytes), None);
        bytes[6] = 4;
        bytes[0] = 1; // not a hub node
        assert_eq!(parse_node_info(&bytes), None);
        bytes[0] = 0;
        bytes[4] = 3;
        assert_eq!(parse_node_info(&bytes), None);
    }

    #[test]
    fn connection_ex_requires_full_header_and_connected_status() {
        let mut bytes = vec![0u8; CONNECTION_EX_BASE];
        bytes[4] = 18;
        bytes[23] = 2; // high speed
        bytes[31..35].copy_from_slice(&1u32.to_le_bytes());
        let raw = parse_connection_ex(&bytes).unwrap();
        assert_eq!(raw.speed, 2);
        assert!(!raw.is_hub);
        assert!(parse_connection_ex(&bytes[..CONNECTION_EX_BASE - 1]).is_none());
        bytes[31..35].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_connection_ex(&bytes).is_none());
        bytes[31..35].copy_from_slice(&1u32.to_le_bytes());
        bytes[4] = 17;
        assert!(parse_connection_ex(&bytes).is_none());
        bytes[4] = 18;
        bytes[23] = 9;
        assert!(parse_connection_ex(&bytes).is_none());
        bytes[23] = 2;
        bytes[27..31].copy_from_slice(&((MAX_OPEN_PIPES + 1) as u32).to_le_bytes());
        assert!(parse_connection_ex(&bytes).is_none());
    }

    #[test]
    fn v2_and_port_properties_check_lengths_and_bound_strings() {
        let mut v2 = [0u8; V2_BYTES];
        v2[4..8].copy_from_slice(&16u32.to_le_bytes());
        v2[8..12].copy_from_slice(&7u32.to_le_bytes());
        v2[12..16].copy_from_slice(&OPERATING_AT_SUPER.to_le_bytes());
        let parsed = parse_v2(&v2).unwrap();
        assert_eq!(parsed.protocols, 7);
        assert_eq!(parsed.flags, OPERATING_AT_SUPER);
        assert!(parse_v2(&v2[..15]).is_none());
        v2[4..8].copy_from_slice(&8u32.to_le_bytes());
        assert!(parse_v2(&v2).is_none());

        let mut connector = vec![0u8; 32];
        connector[8..12].copy_from_slice(&9u32.to_le_bytes());
        connector[14..16].copy_from_slice(&2u16.to_le_bytes());
        for (slot, unit) in "HUB".encode_utf16().enumerate() {
            connector[16 + slot * 2..18 + slot * 2].copy_from_slice(&unit.to_le_bytes());
        }
        let parsed = parse_port_connector(&connector).unwrap();
        assert!(parsed.user_connectable);
        assert!(parsed.type_c);
        assert_eq!(parsed.companion_port, Some(2));
        assert_eq!(parsed.companion_hub.as_deref(), Some("HUB"));
        assert!(parse_port_connector(&connector[..15]).is_none());
        connector[4..8].copy_from_slice(&(PORT_PROPERTIES_BYTES as u32 + 1).to_le_bytes());
        assert!(parse_port_connector(&connector).is_none());
    }

    #[test]
    fn driver_key_is_bounded_by_returned_bytes() {
        let mut bytes = vec![0u8; DRIVER_KEY_BYTES];
        let key = "{4d36e967-e325-11ce-bfc1-08002be10318}\\0001";
        for (slot, unit) in key.encode_utf16().enumerate() {
            bytes[8 + slot * 2..10 + slot * 2].copy_from_slice(&unit.to_le_bytes());
        }
        let got = 8 + key.encode_utf16().count() * 2 + 2;
        assert_eq!(parse_driver_key(&bytes[..got]).as_deref(), Some(key));
        assert!(parse_driver_key(&bytes[..7]).is_none());
        bytes[4..8].copy_from_slice(&(DRIVER_KEY_BYTES as u32 + 1).to_le_bytes());
        assert!(parse_driver_key(&bytes[..got]).is_none());
    }

    #[test]
    fn slow_hub_is_skipped_and_not_queried_again_until_it_finishes() {
        let pool = Arc::new(HubPool::new());
        let calls = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
        let release = Arc::new(AtomicBool::new(false));
        let query: Query = {
            let calls = Arc::clone(&calls);
            let release = Arc::clone(&release);
            Arc::new(move |path: &str| {
                *calls
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .entry(path.to_owned())
                    .or_insert(0) += 1;
                if path == "slow" {
                    while !release.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
                Some(empty_hub())
            })
        };
        let paths = || Some(vec!["fast".to_owned(), "slow".to_owned()]);
        let count = |path: &str| {
            *calls
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(path)
                .unwrap_or(&0)
        };

        let (hubs, status) = collect_with(
            &pool,
            paths(),
            Duration::from_millis(30),
            Arc::clone(&query),
        );
        assert_eq!(status, LinkReadStatus::Partial);
        assert_eq!(hubs.len(), 1);
        assert_eq!(hubs[0].interface, "fast");
        assert_eq!(count("slow"), 1);

        // The slow hub is still running: it is skipped without a new request.
        let (hubs, status) = collect_with(
            &pool,
            paths(),
            Duration::from_millis(30),
            Arc::clone(&query),
        );
        assert_eq!(status, LinkReadStatus::Partial);
        assert_eq!(hubs.len(), 1);
        assert_eq!(count("slow"), 1);

        release.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let ready = {
                let state = pool.lock();
                matches!(
                    state.slots.get("slow").map(|slot| &slot.status),
                    Some(SlotStatus::Ready(_))
                )
            };
            if ready {
                break;
            }
            assert!(Instant::now() < deadline, "slow hub did not finish");
            thread::sleep(Duration::from_millis(5));
        }

        // The finished result is used, and the hub was not queried a second time.
        let (hubs, status) = collect_with(
            &pool,
            paths(),
            Duration::from_millis(300),
            Arc::clone(&query),
        );
        assert_eq!(status, LinkReadStatus::Complete);
        assert_eq!(hubs.len(), 2);
        assert_eq!(count("slow"), 1);

        // Only a later read after completion asks the hub again.
        let (hubs, status) = collect_with(
            &pool,
            paths(),
            Duration::from_millis(300),
            Arc::clone(&query),
        );
        assert_eq!(status, LinkReadStatus::Complete);
        assert_eq!(hubs.len(), 2);
        assert_eq!(count("slow"), 2);
    }

    #[test]
    fn failures_are_partial_until_no_hub_answers() {
        let pool = Arc::new(HubPool::new());
        let query: Query = Arc::new(|path: &str| (path != "bad").then(empty_hub));
        let (hubs, status) = collect_with(
            &pool,
            Some(vec!["bad".to_owned(), "good".to_owned()]),
            Duration::from_millis(100),
            Arc::clone(&query),
        );
        assert_eq!(status, LinkReadStatus::Partial);
        assert_eq!(hubs.len(), 1);
        let (hubs, status) = collect_with(
            &pool,
            Some(vec!["bad".to_owned()]),
            Duration::from_millis(100),
            Arc::clone(&query),
        );
        assert_eq!(status, LinkReadStatus::Unavailable);
        assert!(hubs.is_empty());
        let (_, status) = collect_with(&pool, None, Duration::from_millis(100), query);
        assert_eq!(status, LinkReadStatus::Unavailable);
    }

    #[test]
    fn capped_hub_list_is_reported_as_partial() {
        let pool = Arc::new(HubPool::new());
        let query: Query = Arc::new(|_| Some(empty_hub()));
        let paths: Vec<String> = (0..MAX_HUBS + 2)
            .map(|index| format!("hub{index}"))
            .collect();
        let (hubs, status) = collect_with(&pool, Some(paths), Duration::from_millis(500), query);
        assert_eq!(hubs.len(), MAX_HUBS);
        assert_eq!(status, LinkReadStatus::Partial);
    }
}
