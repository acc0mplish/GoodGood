//! Performance identifiers attached to present devices on screen only.
//!
//! Devices are matched to the performance collector's disks, GPUs and network
//! adapters by identifiers that collection already has: a disk number, an
//! adapter LUID or an interface LUID. These values never enter saved reports or
//! diagnostic logs; a match is only used to offer navigation between pages
//! when it is unique.
//!
//! Disk interface enumeration is zero-I/O. Reading a disk number uses the same
//! protected device handle as the disk collector and runs on one isolated
//! worker per interface; a disk that does not answer within the timeout is
//! left without a number and its still-running worker is skipped until it
//! returns, so one stalled disk never delays the rest of the list.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::NetworkManagement::IpHelper::ConvertInterfaceGuidToLuid;
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::core::{GUID, PCWSTR};

use super::inventory::ListedDevice;
use super::{DEVICE_DRIVER, DeviceKind, property};
use crate::util::wide;

/// Time one disk number read may take before that disk is left without one.
const DISK_NUMBER_TIMEOUT: Duration = Duration::from_millis(100);

/// Identifiers from the performance snapshot that may identify a device row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PerformanceIdentity {
    pub disk_number: Option<u32>,
    pub adapter_luid: Option<String>,
    pub interface_id: Option<String>,
}

type DiskQuery = Arc<dyn Fn(&str) -> Result<u32, u32> + Send + Sync>;

enum DiskSlotState {
    Idle,
    InFlight,
    Ready(Option<u32>),
}

struct DiskSlot {
    id: u64,
    state: DiskSlotState,
}

struct DiskPoolState {
    slots: HashMap<String, DiskSlot>,
    next_id: u64,
}

struct DiskPool {
    state: Mutex<DiskPoolState>,
    wake: Condvar,
}

impl DiskPool {
    fn new() -> Self {
        Self {
            state: Mutex::new(DiskPoolState {
                slots: HashMap::new(),
                next_id: 1,
            }),
            wake: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, DiskPoolState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

fn global_disk_pool() -> &'static Arc<DiskPool> {
    static POOL: LazyLock<Arc<DiskPool>> = LazyLock::new(|| Arc::new(DiskPool::new()));
    &POOL
}

/// Collects numbers for every interface that answers within `timeout`. The
/// result is keyed by lowercase interface path; a timed-out or failed read
/// simply has no entry.
fn collect_numbers_with(
    pool: &Arc<DiskPool>,
    paths: Option<Vec<String>>,
    timeout: Duration,
    query: DiskQuery,
) -> HashMap<String, u32> {
    let Some(paths) = paths else {
        return HashMap::new();
    };
    let mut seen = HashSet::new();
    let unique: Vec<String> = paths
        .into_iter()
        .map(|path| path.to_ascii_lowercase())
        .filter(|path| seen.insert(path.clone()))
        .collect();
    if unique.is_empty() {
        return HashMap::new();
    }
    let present: HashSet<String> = unique.iter().cloned().collect();
    let mut results: HashMap<String, Option<u32>> = HashMap::new();
    let mut pending: Vec<(String, u64)> = Vec::new();
    let mut to_spawn: Vec<(String, u64)> = Vec::new();
    {
        let mut state = pool.lock();
        state.slots.retain(|path, slot| {
            present.contains(path) || matches!(slot.state, DiskSlotState::InFlight)
        });
        for path in &unique {
            if !state.slots.contains_key(path) {
                let id = state.next_id;
                state.next_id += 1;
                state.slots.insert(
                    path.clone(),
                    DiskSlot {
                        id,
                        state: DiskSlotState::Idle,
                    },
                );
            }
            let slot = state.slots.get_mut(path).expect("slot inserted above");
            match slot.state {
                DiskSlotState::Idle => {
                    slot.state = DiskSlotState::InFlight;
                    to_spawn.push((path.clone(), slot.id));
                }
                // A previous read is still stuck: leave this disk without a number.
                DiskSlotState::InFlight => {}
                DiskSlotState::Ready(_) => {
                    let old = std::mem::replace(&mut slot.state, DiskSlotState::Idle);
                    if let DiskSlotState::Ready(result) = old {
                        results.insert(path.clone(), result);
                    }
                }
            }
        }
    }
    for (path, id) in to_spawn {
        let pool_clone = Arc::clone(pool);
        let query_clone = Arc::clone(&query);
        let thread_path = path.clone();
        let spawned = thread::Builder::new()
            .name("goodgood-disk-number".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| query_clone(&thread_path)))
                    .ok()
                    .and_then(Result::ok);
                let mut state = pool_clone.lock();
                if let Some(slot) = state.slots.get_mut(&thread_path)
                    && slot.id == id
                {
                    slot.state = DiskSlotState::Ready(result);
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
                slot.state = DiskSlotState::Idle;
            }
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
                match &slot.state {
                    DiskSlotState::InFlight => None,
                    DiskSlotState::Idle => Some(None),
                    DiskSlotState::Ready(_) => {
                        let old = std::mem::replace(&mut slot.state, DiskSlotState::Idle);
                        if let DiskSlotState::Ready(result) = old {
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
    let mut numbers = HashMap::new();
    for path in &unique {
        if let Some(Some(number)) = results.remove(path) {
            numbers.insert(path.clone(), number);
        }
    }
    numbers
}

fn disk_numbers() -> HashMap<String, u32> {
    let query: DiskQuery = Arc::new(crate::hardware::interface_number);
    let by_path = collect_numbers_with(
        global_disk_pool(),
        crate::hardware::interface_paths(),
        DISK_NUMBER_TIMEOUT,
        query,
    );
    let mut numbers = HashMap::new();
    for (path, number) in by_path {
        if let Some(instance) = super::removal::instance_id_from_interface(&path) {
            numbers.insert(instance.to_ascii_lowercase(), number);
        }
    }
    numbers
}

fn gpu_luid(node: u32) -> Option<String> {
    crate::hardware::adapter_luid_for_node(node).map(|value| value.to_string())
}

fn registry_string(subkey: &str, name: &str) -> Option<String> {
    let subkey = wide(subkey);
    let mut key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    } != ERROR_SUCCESS
    {
        return None;
    }
    let name = wide(name);
    let name = PCWSTR(name.as_ptr());
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    let mut result = None;
    let code = unsafe { RegQueryValueExW(key, name, None, Some(&mut kind), None, Some(&mut size)) };
    if code == ERROR_SUCCESS && size > 0 && size <= 4096 {
        let mut data = vec![0u8; size as usize];
        let code = unsafe {
            RegQueryValueExW(
                key,
                name,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut size),
            )
        };
        if code == ERROR_SUCCESS && kind == REG_SZ {
            data.truncate(size as usize);
            if let Some(value) = property::decode_string_lossy(&data) {
                let value = value.trim();
                if !value.is_empty() {
                    result = Some(value.to_owned());
                }
            }
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

fn parse_guid(value: &str) -> Option<GUID> {
    let trimmed = value.trim().trim_start_matches('{').trim_end_matches('}');
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 5 || parts.iter().map(|part| part.len()).sum::<usize>() != 32 {
        return None;
    }
    let hex: String = parts.concat();
    let value = u128::from_str_radix(&hex, 16).ok()?;
    Some(GUID::from_u128(value))
}

fn network_interface_id(node: u32) -> Option<String> {
    let driver_key = property::string(node, &DEVICE_DRIVER)?;
    let subkey = format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver_key}");
    let guid = parse_guid(&registry_string(&subkey, "NetCfgInstanceId")?)?;
    let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
    let status = unsafe { ConvertInterfaceGuidToLuid(&guid, &mut luid) };
    if status != WIN32_ERROR(0) {
        return None;
    }
    let value = unsafe { luid.Value };
    (value != 0).then(|| value.to_string())
}

fn apply_identities(
    devices: &mut [ListedDevice],
    disks: &HashMap<String, u32>,
    mut gpu: impl FnMut(&str) -> Option<String>,
    mut network: impl FnMut(&str) -> Option<String>,
) {
    for listed in devices {
        if listed.device.software {
            continue;
        }
        match listed.device.kind {
            DeviceKind::Storage => {
                listed.performance.disk_number = disks
                    .get(&listed.device.instance_id.as_str().to_ascii_lowercase())
                    .copied();
            }
            DeviceKind::Graphics => {
                listed.performance.adapter_luid = gpu(listed.device.instance_id.as_str());
            }
            DeviceKind::Network => {
                listed.performance.interface_id = network(listed.device.instance_id.as_str());
            }
            _ => {}
        }
    }
}

pub(super) fn attach(devices: &mut [ListedDevice]) {
    let needs_disks = devices
        .iter()
        .any(|listed| listed.device.kind == DeviceKind::Storage && !listed.device.software);
    let disks = if needs_disks {
        disk_numbers()
    } else {
        HashMap::new()
    };
    apply_identities(
        devices,
        &disks,
        |instance_id| super::locate(instance_id).and_then(gpu_luid),
        |instance_id| super::locate(instance_id).and_then(network_interface_id),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::inventory::ListedDevice;
    use crate::devices::{Device, DeviceBus, PrivateText};

    fn listed(instance_id: &str, kind: DeviceKind, software: bool) -> ListedDevice {
        ListedDevice {
            device: Device {
                group: 0,
                kind,
                bus: DeviceBus::Other,
                display_name: None,
                manufacturer: None,
                description: None,
                hardware_id: None,
                parent: None,
                instance_id: PrivateText::new(instance_id.to_owned()),
                problem_code: None,
                software,
                driver: None,
                link: None,
            },
            problem: None,
            judgment: None,
            wireless: false,
            integrated_graphics: false,
            virtual_machine: false,
            performance: PerformanceIdentity::default(),
        }
    }

    #[test]
    fn stalled_disk_number_read_leaves_the_disk_without_a_number() {
        let pool = Arc::new(DiskPool::new());
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release = Arc::new(Mutex::new(Some(release_rx)));
        let query: DiskQuery = Arc::new(move |path| match path {
            "fast" => Ok(7),
            "slow" => {
                let rx = release.lock().unwrap().take();
                if let Some(rx) = rx {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(9)
            }
            _ => Err(1),
        });
        let paths = Some(vec!["fast".to_owned(), "slow".to_owned()]);
        let started = Instant::now();
        let numbers = collect_numbers_with(
            &pool,
            paths.clone(),
            Duration::from_millis(50),
            query.clone(),
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "stalled disk blocked the whole read"
        );
        assert_eq!(numbers.get("fast"), Some(&7));
        assert!(!numbers.contains_key("slow"));
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let numbers = collect_numbers_with(
                &pool,
                paths.clone(),
                Duration::from_millis(20),
                query.clone(),
            );
            if numbers.get("slow") == Some(&9) {
                break;
            }
            assert!(Instant::now() < deadline, "slow disk never recovered");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn identities_match_only_their_hardware_kind_and_skip_software() {
        let mut devices = vec![
            listed(r"SCSI\DISK\1", DeviceKind::Storage, false),
            listed(r"SCSI\DISK\SOFT", DeviceKind::Storage, true),
            listed(r"PCI\GPU\1", DeviceKind::Graphics, false),
            listed(r"PCI\NET\1", DeviceKind::Network, false),
            listed(r"PCI\OTHER\1", DeviceKind::Other, false),
        ];
        let disks = HashMap::from([
            (r"scsi\disk\1".to_owned(), 3u32),
            (r"scsi\disk\soft".to_owned(), 4),
        ]);
        apply_identities(
            &mut devices,
            &disks,
            |id| (id == r"PCI\GPU\1").then(|| "7001".to_owned()),
            |id| (id == r"PCI\NET\1").then(|| "2".to_owned()),
        );
        assert_eq!(devices[0].performance.disk_number, Some(3));
        assert_eq!(devices[1].performance, PerformanceIdentity::default());
        assert_eq!(devices[2].performance.adapter_luid.as_deref(), Some("7001"));
        assert_eq!(devices[3].performance.interface_id.as_deref(), Some("2"));
        assert_eq!(devices[4].performance, PerformanceIdentity::default());
    }

    #[test]
    fn guid_text_parses_with_or_without_braces() {
        let expected = GUID::from_u128(0x4d36e972_e325_11ce_bfc1_08002be10318);
        assert_eq!(
            parse_guid("{4d36e972-e325-11ce-bfc1-08002be10318}"),
            Some(expected)
        );
        assert_eq!(
            parse_guid("4D36E972-E325-11CE-BFC1-08002BE10318"),
            Some(expected)
        );
        assert_eq!(parse_guid("{short}"), None);
    }
}
