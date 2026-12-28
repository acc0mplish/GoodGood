//! Device list reads, change notifications and Device Manager launch.
//!
//! The core returns devices whose display name and instance ID are private
//! text. The screen needs both, so the adapter copies them into a screen-only
//! record here; the record is sent with the command response and is never
//! written to preferences or diagnostic logs. Instance IDs and user-given
//! names stay out of the list copy and the hardware ID copy built by the
//! frontend.

use std::collections::HashMap;
use std::mem::{offset_of, size_of};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use goodgood_core::devices::dropout::{self, DropoutRecord, DropoutStore};
use goodgood_core::devices::export::{self, Options, Report};
use goodgood_core::devices::inventory::{self as shared, Counts, Inventory, ListedDevice};
use goodgood_core::devices::judge::{Judgment, Outcome, Reason};
use goodgood_core::devices::removal::DropoutWatcher;
use goodgood_core::devices::{
    self, Device, DeviceBus, DeviceKind, DeviceLink, DeviceWatchStop, DriverInfo, LinkReadStatus,
};
use goodgood_core::smbios::{Bios, Board, MemoryModule, Processor, Smbios, VmKind};
use serde::{Deserialize, Serialize};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_IDW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW,
    CR_BUFFER_SMALL, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Devices::Display::DEVPKEY_Device_AdapterLuid;
use windows::Win32::Devices::Properties::{
    DEVPROP_TYPE_BINARY, DEVPROP_TYPE_INT64, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT64, DEVPROPTYPE,
};
use windows::Win32::Foundation::{CloseHandle, DEVPROPKEY, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::ConvertInterfaceGuidToLuid;
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_GET_DEVICE_NUMBER};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{GUID, PCWSTR};

/// One devnode as the screen receives it, with its private display text.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceView {
    pub group: u32,
    pub kind: DeviceKind,
    pub bus: DeviceBus,
    /// Friendly name Windows shows; it can be a name the user gave the device.
    pub display_name: Option<String>,
    /// The devnode's instance ID, which can carry a serial number or address.
    pub instance_id: String,
    /// The parent devnode's instance ID, which can carry a serial number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub manufacturer: Option<String>,
    pub description: Option<String>,
    pub hardware_id: Option<String>,
    pub problem_code: Option<u32>,
    pub software: bool,
    pub driver: Option<DriverInfo>,
    pub link: Option<DeviceLink>,
    /// Physical disk number reported by the performance collector, when matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_number: Option<u32>,
    /// Display adapter LUID reported by the performance collector, when matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_luid: Option<String>,
    /// Network interface LUID reported by the performance collector, when matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_id: Option<String>,
}

impl From<Device> for DeviceView {
    fn from(device: Device) -> Self {
        Self {
            group: device.group,
            kind: device.kind,
            bus: device.bus,
            display_name: device.display_name.map(|name| name.as_str().to_owned()),
            instance_id: device.instance_id.as_str().to_owned(),
            parent: device.parent.map(|parent| parent.as_str().to_owned()),
            manufacturer: device.manufacturer,
            description: device.description,
            hardware_id: device.hardware_id,
            problem_code: device.problem_code,
            software: device.software,
            driver: device.driver,
            link: device.link,
            disk_number: None,
            adapter_luid: None,
            interface_id: None,
        }
    }
}

impl std::fmt::Debug for DeviceView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceView")
            .field("group", &self.group)
            .field("kind", &self.kind)
            .field("bus", &self.bus)
            .field(
                "display_name",
                &self.display_name.as_ref().map(|_| "PrivateText(<hidden>)"),
            )
            .field("instance_id", &"PrivateText(<hidden>)")
            .field("manufacturer", &self.manufacturer)
            .field("description", &self.description)
            .field("hardware_id", &self.hardware_id)
            .field("problem_code", &self.problem_code)
            .field("software", &self.software)
            .field("driver", &self.driver)
            .field("link", &self.link)
            .finish()
    }
}

/// A Device Manager problem code with its localized explanation keys.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProblemView {
    pub code: u32,
    pub meaning_key: String,
    pub check_key: String,
    pub is_error: bool,
    pub is_disabled: bool,
}

/// The shared inventory's slow-link judgment for one devnode.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JudgmentView {
    pub outcome: Outcome,
    pub reason: Reason,
    pub meaning_key: String,
    pub check_key: String,
}

/// One devnode as the screen receives it: private display text plus the
/// inventory's judgment and problem explanation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceEntry {
    #[serde(flatten)]
    pub device: DeviceView,
    #[serde(default)]
    pub judgment: Option<JudgmentView>,
    #[serde(default)]
    pub problem: Option<ProblemView>,
    #[serde(default)]
    pub hidden_by_default: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BoardView {
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub version: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BiosView {
    pub manufacturer: Option<String>,
    pub version: Option<String>,
    pub release_date: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProcessorView {
    pub manufacturer: Option<String>,
    pub name: Option<String>,
    pub socket: Option<String>,
    pub cores: u32,
    pub threads: u32,
    pub base_mhz: u32,
    pub max_mhz: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MemoryNoteView {
    pub meaning_key: String,
    pub check_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MemoryModuleView {
    pub slot: Option<String>,
    pub bank: Option<String>,
    pub size_mb: u64,
    pub kind: Option<String>,
    pub form_factor: Option<String>,
    pub rated_mts: u32,
    pub configured_mts: u32,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    pub speed_note: Option<MemoryNoteView>,
}

/// Serde form of `VmKind`; core's `VmKind` is serialize-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum VmView {
    HyperV,
    VMware,
    VirtualBox,
    Kvm,
    Qemu,
    Xen,
    Parallels,
    Unknown,
}

impl VmView {
    fn from_core(vm: VmKind) -> Self {
        match vm {
            VmKind::HyperV => Self::HyperV,
            VmKind::VMware => Self::VMware,
            VmKind::VirtualBox => Self::VirtualBox,
            VmKind::Kvm => Self::Kvm,
            VmKind::Qemu => Self::Qemu,
            VmKind::Xen => Self::Xen,
            VmKind::Parallels => Self::Parallels,
            VmKind::Unknown => Self::Unknown,
        }
    }

    fn to_core(self) -> VmKind {
        match self {
            Self::HyperV => VmKind::HyperV,
            Self::VMware => VmKind::VMware,
            Self::VirtualBox => VmKind::VirtualBox,
            Self::Kvm => VmKind::Kvm,
            Self::Qemu => VmKind::Qemu,
            Self::Xen => VmKind::Xen,
            Self::Parallels => VmKind::Parallels,
            Self::Unknown => VmKind::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VirtualMachineView {
    pub kind: VmView,
    pub name_key: String,
    pub meaning_key: String,
    pub check_key: String,
}

impl VirtualMachineView {
    fn from_core(vm: VmKind) -> Self {
        let (meaning_key, check_key) = shared::reason_keys(Reason::VirtualMachine);
        Self {
            kind: VmView::from_core(vm),
            name_key: vm.key().to_owned(),
            meaning_key: meaning_key.to_owned(),
            check_key: check_key.to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemView {
    #[serde(default)]
    pub board: BoardView,
    #[serde(default)]
    pub bios: BiosView,
    #[serde(default)]
    pub processor: ProcessorView,
    #[serde(default)]
    pub memory_modules: Vec<MemoryModuleView>,
    #[serde(default)]
    pub virtual_machine: Option<VirtualMachineView>,
}

/// The one answer `list_devices` gives the screen: devices, judgments, problem
/// explanations, counts, system information and link read state.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceListView {
    pub devices: Vec<DeviceEntry>,
    pub counts: Counts,
    pub links: LinkReadStatus,
    pub system: SystemView,
    #[serde(default)]
    pub ports: goodgood_core::devices::ports::UsbPorts,
}

fn clean(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

impl DeviceListView {
    /// Converts one shared inventory into what the screen reads.
    pub(crate) fn from_inventory(inventory: &Inventory) -> Self {
        let devices = inventory.devices.iter().map(entry_from_listed).collect();
        let smbios = &inventory.smbios;
        let memory_modules = smbios
            .memory_modules
            .iter()
            .map(|module| {
                let speed_note = module.speed_note().map(|note| {
                    let (meaning_key, check_key) = shared::memory_note_keys(note);
                    MemoryNoteView {
                        meaning_key: meaning_key.to_owned(),
                        check_key: check_key.to_owned(),
                    }
                });
                MemoryModuleView {
                    slot: clean(&module.slot),
                    bank: clean(&module.bank),
                    size_mb: module.size_mb,
                    kind: module.kind.as_deref().and_then(clean),
                    form_factor: module.form_factor.as_deref().and_then(clean),
                    rated_mts: module.rated_mts,
                    configured_mts: module.configured_mts,
                    manufacturer: clean(&module.manufacturer),
                    part_number: clean(&module.part_number),
                    speed_note,
                }
            })
            .collect();
        let processor = &smbios.processor;
        let system = SystemView {
            board: BoardView {
                manufacturer: clean(&smbios.board.manufacturer),
                product: clean(&smbios.board.product),
                version: clean(&smbios.board.version),
            },
            bios: BiosView {
                manufacturer: clean(&smbios.bios.manufacturer),
                version: clean(&smbios.bios.version),
                release_date: clean(&smbios.bios.release_date),
            },
            processor: ProcessorView {
                manufacturer: clean(&processor.manufacturer),
                name: clean(&processor.name),
                socket: clean(&processor.socket),
                cores: processor.cores,
                threads: processor.threads,
                base_mhz: processor.base_mhz,
                max_mhz: processor.max_mhz,
            },
            memory_modules,
            virtual_machine: inventory.virtual_machine.map(VirtualMachineView::from_core),
        };
        Self {
            devices,
            counts: inventory.counts,
            links: inventory.links,
            system,
            ports: inventory.ports.clone(),
        }
    }
}

struct Aligned {
    words: Vec<u64>,
    length: usize,
}

impl Aligned {
    fn new(length: usize) -> Self {
        Self {
            words: vec![0u64; length.div_ceil(8).max(1)],
            length,
        }
    }

    fn as_ptr(&self) -> *const u8 {
        self.words.as_ptr().cast()
    }

    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.words.as_mut_ptr().cast()
    }

    fn length(&self) -> usize {
        self.length
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn decode_utf16_bytes(bytes: &[u8]) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    let value = String::from_utf16_lossy(&units[..end]);
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

const fn property_key(fmtid: u128, pid: u32) -> DEVPROPKEY {
    DEVPROPKEY {
        fmtid: GUID::from_u128(fmtid),
        pid,
    }
}

const DISPLAY_ADAPTER_LUID: DEVPROPKEY = property_key(0x60b193cb_5276_4d0f_96fc_f173abad3ec6, 2);
const DEVICE_DRIVER: DEVPROPKEY = property_key(0xa45c254e_df1c_4efd_8020_67d146a850e0, 11);

fn fetch_property(node: u32, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    let mut kind = DEVPROPTYPE::default();
    let mut size = 0u32;
    let status = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, None, &mut size, 0) };
    if status != CR_BUFFER_SMALL && status != CR_SUCCESS {
        return None;
    }
    let needed = size as usize;
    if needed == 0 || needed > 64 * 1024 {
        return None;
    }
    let mut bytes = vec![0u8; needed];
    let mut used = size;
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            key,
            &mut kind,
            Some(bytes.as_mut_ptr().cast()),
            &mut used,
            0,
        )
    };
    if status != CR_SUCCESS || used as usize > bytes.len() {
        return None;
    }
    bytes.truncate(used as usize);
    Some((kind, bytes))
}

fn property_string(node: u32, key: &DEVPROPKEY) -> Option<String> {
    let (kind, bytes) = fetch_property(node, key)?;
    (kind == DEVPROP_TYPE_STRING)
        .then(|| decode_utf16_bytes(&bytes))
        .flatten()
}

fn devnode_for(instance_id: &str) -> Option<u32> {
    let instance_id = wide(instance_id);
    let mut node = 0u32;
    let status = unsafe {
        CM_Locate_DevNodeW(
            &mut node,
            PCWSTR(instance_id.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    (status == CR_SUCCESS).then_some(node)
}

fn gpu_luid(node: u32) -> Option<String> {
    for key in [&DISPLAY_ADAPTER_LUID, &DEVPKEY_Device_AdapterLuid] {
        let Some((kind, bytes)) = fetch_property(node, key) else {
            continue;
        };
        if !matches!(
            kind,
            DEVPROP_TYPE_BINARY | DEVPROP_TYPE_INT64 | DEVPROP_TYPE_UINT64
        ) {
            continue;
        }
        let Ok(bytes) = <[u8; 8]>::try_from(bytes.as_slice()) else {
            continue;
        };
        let value = u64::from_le_bytes(bytes);
        if value != 0 {
            return Some(value.to_string());
        }
    }
    None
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
            result = decode_utf16_bytes(&data);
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

fn network_interface_id(devinst: u32) -> Option<String> {
    let driver_key = property_string(devinst, &DEVICE_DRIVER)?;
    let subkey = format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver_key}");
    let guid = parse_guid(&registry_string(&subkey, "NetCfgInstanceId")?)?;
    let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
    let status = unsafe { ConvertInterfaceGuidToLuid(&guid, &mut luid) };
    if status != windows::Win32::Foundation::WIN32_ERROR(0) {
        return None;
    }
    let value = unsafe { luid.Value };
    (value != 0).then(|| value.to_string())
}

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// Maps present disk interface instance IDs (lowercase) to their physical disk numbers.
fn disk_numbers() -> HashMap<String, u32> {
    let mut map = HashMap::new();
    let Ok(set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_DISK),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return map;
    };
    let set = DeviceSet(set);
    for ordinal in 0..256u32 {
        let mut interface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe {
            SetupDiEnumDeviceInterfaces(
                set.0,
                None,
                &GUID_DEVINTERFACE_DISK,
                ordinal,
                &mut interface,
            )
        }
        .is_err()
        {
            break;
        }
        let mut needed = 0u32;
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
        let mut buffer = Aligned::new(needed as usize);
        let detail = buffer
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                set.0,
                &interface,
                Some(detail),
                needed,
                None,
                Some(&mut info),
            )
        }
        .is_err()
        {
            continue;
        }
        let mut id = [0u16; 512];
        if unsafe { CM_Get_Device_IDW(info.DevInst, &mut id, 0) } != CR_SUCCESS {
            continue;
        }
        let instance = from_wide(&id);
        if instance.is_empty() {
            continue;
        }
        let path_offset = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        let path = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().add(path_offset).cast::<u16>(),
                (buffer.length() - path_offset) / 2,
            )
        };
        if !path.contains(&0) {
            continue;
        }
        let path = wide(&from_wide(path));
        let Ok(handle) = (unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }) else {
            continue;
        };
        let handle = OwnedHandle(handle);
        let mut raw = [0u8; 12];
        let mut returned = 0u32;
        if unsafe {
            DeviceIoControl(
                handle.0,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                None,
                0,
                Some(raw.as_mut_ptr().cast()),
                raw.len() as u32,
                Some(&mut returned),
                None,
            )
        }
        .is_err()
            || returned != 12
        {
            continue;
        }
        let kind = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let index = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        if kind == 7 && index <= 4095 {
            map.insert(instance.to_ascii_lowercase(), index);
        }
    }
    map
}

/// Adds the identifiers the performance collector already holds so the devices
/// page can link a device only on matching evidence, never on equal names.
fn attach_hardware_ids(view: &mut DeviceListView) {
    let needs_disks = view
        .devices
        .iter()
        .any(|entry| entry.device.kind == DeviceKind::Storage && !entry.device.software);
    let disks = if needs_disks {
        disk_numbers()
    } else {
        HashMap::new()
    };
    for entry in &mut view.devices {
        let device = &mut entry.device;
        if device.software {
            continue;
        }
        match device.kind {
            DeviceKind::Storage => {
                if let Some(index) = disks.get(&device.instance_id.to_ascii_lowercase()) {
                    device.disk_number = Some(*index);
                }
            }
            DeviceKind::Graphics => {
                if let Some(node) = devnode_for(&device.instance_id) {
                    device.adapter_luid = gpu_luid(node);
                }
            }
            DeviceKind::Network => {
                if let Some(node) = devnode_for(&device.instance_id) {
                    device.interface_id = network_interface_id(node);
                }
            }
            _ => {}
        }
    }
}

fn entry_from_listed(listed: &ListedDevice) -> DeviceEntry {
    let judgment = listed.judgment.map(|judgment| {
        let (meaning_key, check_key) = shared::reason_keys(judgment.reason);
        JudgmentView {
            outcome: judgment.outcome,
            reason: judgment.reason,
            meaning_key: meaning_key.to_owned(),
            check_key: check_key.to_owned(),
        }
    });
    let problem = listed.problem.map(|problem| ProblemView {
        code: problem.code,
        meaning_key: problem.meaning_key.to_owned(),
        check_key: problem.check_key.to_owned(),
        is_error: problem.is_error,
        is_disabled: problem.is_disabled,
    });
    DeviceEntry {
        device: DeviceView::from(listed.device.clone()),
        judgment,
        problem,
        hidden_by_default: listed.hidden_by_default(),
    }
}

/// Rebuilds the shared inventory from the screen's shown data without reading
/// the operating system again. Private names and IDs stay in `Device` and the
/// safe report drops them.
fn inventory_from_view(view: &DeviceListView) -> Inventory {
    let smbios = Smbios {
        board: Board {
            manufacturer: view.system.board.manufacturer.clone().unwrap_or_default(),
            product: view.system.board.product.clone().unwrap_or_default(),
            version: view.system.board.version.clone().unwrap_or_default(),
        },
        bios: Bios {
            manufacturer: view.system.bios.manufacturer.clone().unwrap_or_default(),
            version: view.system.bios.version.clone().unwrap_or_default(),
            release_date: view.system.bios.release_date.clone().unwrap_or_default(),
        },
        processor: Processor {
            socket: view.system.processor.socket.clone().unwrap_or_default(),
            manufacturer: view
                .system
                .processor
                .manufacturer
                .clone()
                .unwrap_or_default(),
            name: view.system.processor.name.clone().unwrap_or_default(),
            cores: view.system.processor.cores,
            threads: view.system.processor.threads,
            base_mhz: view.system.processor.base_mhz,
            max_mhz: view.system.processor.max_mhz,
            ..Processor::default()
        },
        memory_modules: view
            .system
            .memory_modules
            .iter()
            .map(|module| MemoryModule {
                slot: module.slot.clone().unwrap_or_default(),
                bank: module.bank.clone().unwrap_or_default(),
                size_mb: module.size_mb,
                kind: module.kind.clone(),
                rated_mts: module.rated_mts,
                configured_mts: module.configured_mts,
                manufacturer: module.manufacturer.clone().unwrap_or_default(),
                part_number: module.part_number.clone().unwrap_or_default(),
                form_factor: module.form_factor.clone(),
            })
            .collect(),
        ..Smbios::default()
    };
    let virtual_machine = view
        .system
        .virtual_machine
        .as_ref()
        .map(|vm| vm.kind.to_core());
    let devices = view
        .devices
        .iter()
        .map(|entry| {
            let source = &entry.device;
            let problem = source.problem_code.and_then(shared::problem_info);
            ListedDevice {
                device: Device {
                    group: source.group,
                    kind: source.kind,
                    bus: source.bus,
                    display_name: source.display_name.clone().map(shared::private_text),
                    manufacturer: source.manufacturer.clone(),
                    description: source.description.clone(),
                    hardware_id: source.hardware_id.clone(),
                    parent: source.parent.clone().map(shared::private_text),
                    instance_id: shared::private_text(source.instance_id.clone()),
                    problem_code: source.problem_code,
                    software: source.software,
                    driver: source.driver.clone(),
                    link: source.link,
                },
                problem,
                judgment: entry.judgment.as_ref().map(|judgment| Judgment {
                    outcome: judgment.outcome,
                    reason: judgment.reason,
                }),
                wireless: false,
                integrated_graphics: false,
                virtual_machine: virtual_machine.is_some(),
            }
        })
        .collect();
    Inventory {
        devices,
        counts: view.counts,
        links: view.links,
        ports: view.ports.clone(),
        smbios,
        virtual_machine,
    }
}

/// Builds the safe save report from the data already on screen.
pub(crate) fn report_from_view(
    view: &DeviceListView,
    include_software: bool,
    created_at: i64,
) -> Report {
    export::build(&inventory_from_view(view), include_software, created_at)
}

/// Reads every present device, SMBIOS information and link state once on the
/// caller's worker thread.
///
/// A panic inside a native read becomes a read failure instead of taking the
/// command thread down without an answer.
pub(crate) fn list_devices() -> Result<DeviceListView, String> {
    let inventory = std::panic::catch_unwind(shared::read).map_err(|_| "readFailed".to_owned())?;
    let mut view = DeviceListView::from_inventory(&inventory);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        attach_hardware_ids(&mut view);
    }));
    Ok(view)
}

/// What came of choosing a file and writing the saved device report.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
#[allow(clippy::enum_variant_names)]
pub enum Saved {
    Cancelled,
    Saved {
        path: String,
    },
    Failed {
        reason: &'static str,
        code: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReportFormat {
    Csv,
    Html,
}

impl ReportFormat {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "csv" => Some(Self::Csv),
            "html" => Some(Self::Html),
            _ => None,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Html => "html",
        }
    }

    fn filter(self) -> String {
        match self {
            Self::Csv => goodgood_core::tr!("devicesPage.save.csvFilter"),
            Self::Html => goodgood_core::tr!("devicesPage.save.htmlFilter"),
        }
    }
}

fn failed(reason: &'static str, code: Option<u32>) -> Saved {
    Saved::Failed { reason, code }
}

fn io_failure(error: &std::io::Error) -> Saved {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        failed("denied", None)
    } else {
        failed("other", error.raw_os_error().map(|code| code as u32))
    }
}

fn finish(outcome: Saved) -> Saved {
    match &outcome {
        Saved::Cancelled => log::info!("devices report; ok=false; reason=cancelled; code=none"),
        Saved::Saved { .. } => log::info!("devices report; ok=true; reason=none; code=none"),
        Saved::Failed { reason, code } => {
            let code = match code {
                Some(code) => code.to_string(),
                None => "none".to_owned(),
            };
            log::warn!("devices report; ok=false; reason={reason}; code={code}");
        }
    }
    outcome
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Saves the shown device list as CSV or HTML to a file chosen with the native
/// save dialog. The list is not read from the operating system again.
pub(crate) fn save(view: &DeviceListView, include_software: bool, format: &str) -> Saved {
    let Some(format) = ReportFormat::parse(format) else {
        return finish(failed("invalid", None));
    };
    let Some(target) = rfd::FileDialog::new()
        .set_title(goodgood_core::tr!("devicesPage.save.title"))
        .add_filter(format.filter(), &[format.extension()])
        .set_file_name(format!("devices.{}", format.extension()))
        .save_file()
    else {
        return finish(Saved::Cancelled);
    };
    let created_at = now_ms();
    let report = report_from_view(view, include_software, created_at);
    // Local time, as the command line writes it.
    let options = Options {
        created_at: crate::cli::local_time(created_at),
    };
    let text = &goodgood_core::i18n::text;
    let contents = match format {
        ReportFormat::Csv => export::csv(&report, text, &options),
        ReportFormat::Html => export::html(&report, text, &options),
    };
    let outcome = match export::save(&target, &contents, true) {
        Ok(()) => Saved::Saved {
            path: target.display().to_string(),
        },
        Err(error) => io_failure(&error),
    };
    finish(outcome)
}

fn system_directory() -> Option<String> {
    let mut buffer = [0u16; 1024];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    (length > 0 && length < buffer.len()).then(|| String::from_utf16_lossy(&buffer[..length]))
}

fn device_manager_command(system: &str) -> String {
    let base = system.trim_end_matches(['\\', '/']);
    let mmc = format!(r"{base}\mmc.exe");
    let console = format!(r"{base}\devmgmt.msc");
    format!(
        "{} {}",
        crate::tasks::quote(&mmc),
        crate::tasks::quote(&console)
    )
}

/// Opens Device Manager with standard rights through the shared task launch
/// path, using the full paths of mmc.exe and devmgmt.msc in the system folder.
pub(crate) fn open_device_manager(host: crate::native_runtime::Host) -> Result<(), String> {
    let system =
        system_directory().ok_or_else(|| goodgood_core::tr!("devicesPage.openFailed", code = 0))?;
    let owner = host
        .get_window("main")
        .and_then(|window| window.hwnd().ok())
        .map_or(0, |handle| handle.0 as usize);
    crate::tasks::launch(owner, device_manager_command(&system), false)
        .map_err(|error| goodgood_core::tr!("devicesPage.openFailed", code = error.code))
}

/// Folder under the app's local data directory holding dropout records, beside
/// the history folder.
const DROPOUT_FOLDER: &str = "device-dropouts";
/// The records shown at most; the store keeps more for the 30-day window.
const DROPOUT_ROWS: usize = 50;

fn dropout_folder_for(local_data: &Path) -> PathBuf {
    local_data.join(DROPOUT_FOLDER)
}

/// One recorded dropout list as the screen receives it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DropoutListView {
    /// Newest first, at most [`DROPOUT_ROWS`].
    pub records: Vec<DropoutRecord>,
    /// All valid records before the display cap.
    pub total: usize,
}

/// Sorts newest first and keeps at most the display cap.
pub(super) fn dropout_view(mut records: Vec<DropoutRecord>) -> DropoutListView {
    records.sort_by(|left, right| {
        right
            .returned_at
            .cmp(&left.returned_at)
            .then_with(|| right.disappeared_at.cmp(&left.disappeared_at))
    });
    let total = records.len();
    records.truncate(DROPOUT_ROWS);
    DropoutListView { records, total }
}

/// What a live dropout watcher must do for power transitions.
pub(crate) trait DropoutWatch: Send {
    fn sleep_enter(&self);
    fn sleep_resume(&self);
}

impl DropoutWatch for DropoutWatcher {
    fn sleep_enter(&self) {
        DropoutWatcher::sleep_enter(self);
    }

    fn sleep_resume(&self) {
        DropoutWatcher::sleep_resume(self);
    }
}

/// Owns the one watcher and serializes creation and removal without holding
/// the slot lock across disk I/O or a thread join; the window procedure only
/// briefly locks the slot to send a sleep transition.
pub(crate) struct DropoutSlots<W> {
    active: Mutex<Option<W>>,
    ops: Mutex<()>,
}

impl<W> DropoutSlots<W> {
    pub(crate) fn new() -> Self {
        Self {
            active: Mutex::new(None),
            ops: Mutex::new(()),
        }
    }

    #[cfg(test)]
    fn active(&self) -> bool {
        locked(&self.active).is_some()
    }

    fn take(&self) -> Option<W> {
        let _ops = locked(&self.ops);
        locked(&self.active).take()
    }
}

impl<W: DropoutWatch> DropoutSlots<W> {
    fn enable(&self, create: impl FnOnce() -> Option<W>) -> bool {
        let _ops = locked(&self.ops);
        if locked(&self.active).is_some() {
            return true;
        }
        let Some(watcher) = create() else {
            return false;
        };
        *locked(&self.active) = Some(watcher);
        true
    }

    fn disable(&self) {
        let _ops = locked(&self.ops);
        let watcher = locked(&self.active).take();
        drop(watcher);
    }

    fn sleep_enter(&self) {
        if let Some(watcher) = &*locked(&self.active) {
            watcher.sleep_enter();
        }
    }

    fn sleep_resume(&self) {
        if let Some(watcher) = &*locked(&self.active) {
            watcher.sleep_resume();
        }
    }
}

/// Whether recording should run: on only when both the page and its setting are on.
pub(crate) fn dropout_target(page_enabled: bool, preference: bool) -> bool {
    page_enabled && preference
}

/// Applies a target state to a watcher slot. Only one watcher is ever live.
fn update_dropout<W: DropoutWatch>(
    slots: &DropoutSlots<W>,
    folder: &Path,
    target: bool,
    create: impl FnOnce(&Path) -> Option<W>,
) -> bool {
    if !target {
        slots.disable();
        return true;
    }
    slots.enable(|| create(folder))
}

static DROPOUT: LazyLock<DropoutSlots<DropoutWatcher>> = LazyLock::new(DropoutSlots::new);

/// Starts or stops dropout recording. Creating and dropping the watcher runs
/// on the command's worker thread, never the screen thread.
pub(crate) fn set_device_dropout(
    host: &crate::native_runtime::Host,
    enabled: bool,
) -> Result<(), String> {
    if !enabled {
        DROPOUT.disable();
        return Ok(());
    }
    let folder = host
        .path()
        .app_local_data_dir()
        .map(|dir| dropout_folder_for(&dir))
        .map_err(|_| "folderUnavailable".to_owned())?;
    if update_dropout(&DROPOUT, &folder, true, |folder| {
        DropoutWatcher::start(folder)
    }) {
        Ok(())
    } else {
        log::warn!("device dropout watcher could not start");
        Err("startFailed".to_owned())
    }
}

/// Reads the kept records, removing expired ones first.
pub(crate) fn device_dropouts(host: &crate::native_runtime::Host) -> DropoutListView {
    let Ok(local_data) = host.path().app_local_data_dir() else {
        return DropoutListView::default();
    };
    let store = DropoutStore::new(dropout_folder_for(&local_data));
    let records = match store.retain(now_ms()) {
        Ok(records) => records,
        Err(_) => {
            log::warn!("device dropout records could not be read");
            store.load()
        }
    };
    dropout_view(records)
}

/// Deletes the saved dropout records.
pub(crate) fn clear_device_dropouts(host: &crate::native_runtime::Host) -> Result<(), String> {
    let local_data = host
        .path()
        .app_local_data_dir()
        .map_err(|_| "folderUnavailable".to_owned())?;
    dropout::delete_records(&dropout_folder_for(&local_data)).map_err(|error| {
        log::warn!(
            "device dropout clear; {}",
            goodgood_core::diagnostics::io(&error)
        );
        "io".to_owned()
    })
}

/// Called from the window's power broadcast handler; sends only.
pub(crate) fn dropout_sleep_enter() {
    DROPOUT.sleep_enter();
}

/// Called from the window's power broadcast handler; sends only.
pub(crate) fn dropout_sleep_resume() {
    DROPOUT.sleep_resume();
}

static DROPOUT_STOP: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// Moves the live watcher to a background thread so releasing its handles
/// and joining its thread never waits on the screen thread during quit.
pub(crate) fn stop_dropout_watcher_async() {
    if let Some(watcher) = DROPOUT.take() {
        let handle = std::thread::Builder::new()
            .name("goodgood-dropout-stop".into())
            .spawn(move || drop(watcher))
            .ok();
        if let Some(handle) = handle {
            *locked(&DROPOUT_STOP) = Some(handle);
        }
    }
}

/// Waits for the watcher release started at quit once the interface loop has
/// ended, so registrations are gone before the process exits.
pub(crate) fn finish_dropout_stop() {
    if let Some(handle) = locked(&DROPOUT_STOP).take() {
        let _ = handle.join();
    }
}

/// One subscription: whether it was told to stop, and how to end its wait once
/// Windows has accepted it.
#[derive(Default)]
struct Watch {
    stopped: bool,
    stop: Option<DeviceWatchStop>,
}

type SharedWatch = Arc<Mutex<Watch>>;

static WATCH: Mutex<Option<SharedWatch>> = Mutex::new(None);

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

/// Starts the single device change subscription. The thread sleeps until
/// Windows reports a change and unregisters on its own, so stopping never
/// blocks the screen thread.
pub(crate) fn watch_devices(host: crate::native_runtime::Host) -> Result<(), String> {
    let mut slot = locked(&WATCH);
    if slot.is_some() {
        return Ok(());
    }
    let watch = SharedWatch::default();
    let own = watch.clone();
    std::thread::Builder::new()
        .name("goodgood-device-watch-ui".into())
        .spawn(move || {
            let Some(devices) = devices::DeviceWatch::subscribe() else {
                // Another visit to the page tries again.
                locked(&WATCH).take_if(|current| Arc::ptr_eq(current, &own));
                return;
            };
            {
                let mut state = locked(&own);
                if state.stopped {
                    return;
                }
                state.stop = Some(devices.stopper());
            }
            while devices.changed() {
                if locked(&own).stopped {
                    return;
                }
                let _ = host.emit("devices-changed", serde_json::json!({}));
            }
        })
        .map_err(|_| "watchFailed".to_owned())?;
    *slot = Some(watch);
    Ok(())
}

/// Tells the watch thread to end its subscription; it does not wait for it.
pub(crate) fn stop_watch() {
    if let Some(watch) = locked(&WATCH).take() {
        let mut state = locked(&watch);
        state.stopped = true;
        if let Some(stop) = &state.stop {
            stop.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DeviceListView, DeviceView, device_manager_command, export, list_devices, report_from_view,
        stop_watch,
    };
    use goodgood_core::devices::inventory;
    use goodgood_core::devices::{
        Device, DeviceBus, DeviceKind, DeviceList, LinkReadStatus, LinkSpeed,
    };
    use goodgood_core::smbios::Smbios;
    use serde_json::json;

    fn sample_inventory() -> inventory::Inventory {
        let mut mouse = Device {
            group: 1,
            kind: DeviceKind::Mouse,
            bus: DeviceBus::Usb,
            display_name: Some(inventory::private_text("Emily's Optical Mouse".to_owned())),
            manufacturer: Some("Contoso".to_owned()),
            description: Some("USB Optical Mouse".to_owned()),
            hardware_id: Some(r"USB\VID_045E&PID_0825".to_owned()),
            parent: None,
            instance_id: inventory::private_text(
                r"USB\VID_045E&PID_0825\EMILYSERIAL123".to_owned(),
            ),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
        };
        mouse.link = Some(goodgood_core::devices::DeviceLink {
            current: Some(LinkSpeed::Usb { mbps: 480 }),
            maximum: Some(LinkSpeed::Usb { mbps: 5_000 }),
            port_maximum: Some(LinkSpeed::Usb { mbps: 480 }),
            usb_pairing: Some(goodgood_core::devices::UsbPairing::Single),
        });
        let mut bluetooth = Device {
            group: 2,
            kind: DeviceKind::Earbuds,
            bus: DeviceBus::Bluetooth,
            display_name: Some(inventory::private_text("Hong의 이어폰".to_owned())),
            manufacturer: Some("Contoso".to_owned()),
            description: Some("Hong의 이어폰".to_owned()),
            hardware_id: Some("BTHENUM\\DEV_001122334455".to_owned()),
            parent: None,
            instance_id: inventory::private_text(
                "BTHENUM\\{0000110b}_VID&0001000f\\8&1&0&001122334455".to_owned(),
            ),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
        };
        bluetooth.problem_code = Some(0);
        let software = Device {
            group: 3,
            kind: DeviceKind::Other,
            bus: DeviceBus::Other,
            display_name: Some(inventory::private_text("Jane's Software".to_owned())),
            manufacturer: Some("Contoso".to_owned()),
            description: Some("Hidden Software".to_owned()),
            hardware_id: None,
            parent: None,
            instance_id: inventory::private_text(r"SWD\SOFTWARE\JANESERIAL".to_owned()),
            problem_code: Some(0),
            software: true,
            driver: None,
            link: None,
        };
        inventory::build(
            DeviceList {
                devices: vec![mouse, bluetooth, software],
                links: LinkReadStatus::Partial,
                ports: Default::default(),
            },
            Smbios::default(),
            None,
        )
    }

    fn identity(key: &str) -> String {
        key.to_owned()
    }

    #[test]
    fn saved_report_uses_shown_counts_and_leaves_private_names_out() {
        let inventory = sample_inventory();
        let view = DeviceListView::from_inventory(&inventory);
        assert_eq!(view.counts, inventory.counts);
        let all = report_from_view(&view, true, 0);
        assert_eq!(all.summary.total, inventory.counts.total);
        assert_eq!(all.summary.problems, inventory.counts.problems);
        assert_eq!(all.summary.slow, inventory.counts.slow);
        assert_eq!(all.summary.included, 3);
        let default = report_from_view(&view, false, 0);
        assert_eq!(default.summary.excluded_software, 1);
        assert_eq!(default.summary.included, 2);
        for contents in [
            export::csv(&all, &identity, &export::Options::default()),
            export::html(&all, &identity, &export::Options::default()),
            export::csv(&default, &identity, &export::Options::default()),
        ] {
            for hidden in [
                "Emily",
                "Hong",
                "Jane",
                "EMILYSERIAL123",
                "JANESERIAL",
                "001122334455",
                "displayName",
                "instanceId",
            ] {
                assert!(!contents.contains(hidden), "saved report leaked {hidden}");
            }
        }
        // The shown row keeps the user-given name.
        let mouse = view
            .devices
            .iter()
            .find(|entry| entry.device.kind == DeviceKind::Mouse)
            .unwrap();
        assert_eq!(
            mouse.device.display_name.as_deref(),
            Some("Emily's Optical Mouse")
        );
        assert_eq!(
            mouse.device.instance_id,
            r"USB\VID_045E&PID_0825\EMILYSERIAL123"
        );
        assert!(mouse.device.hardware_id.is_some());
    }

    #[test]
    fn read_view_round_trips_through_the_save_payload() {
        let view = DeviceListView::from_inventory(&sample_inventory());
        let encoded = serde_json::to_value(&view).unwrap();
        let decoded: DeviceListView = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, view);
        let report = report_from_view(&decoded, false, 0);
        assert_eq!(report.summary.slow, 1);
        assert_eq!(report.links, LinkReadStatus::Partial);
    }

    #[test]
    fn live_list_builds_a_view_with_matching_counts() {
        let view = list_devices().expect("device list read");
        assert_eq!(view.counts.total, view.devices.len());
        assert_eq!(
            view.counts.software,
            view.devices
                .iter()
                .filter(|entry| entry.hidden_by_default)
                .count()
        );
    }

    #[test]
    fn device_manager_uses_full_system_paths() {
        assert_eq!(
            device_manager_command(r"C:\Windows\System32"),
            r#""C:\Windows\System32\mmc.exe" "C:\Windows\System32\devmgmt.msc""#
        );
        assert_eq!(
            device_manager_command(r"C:\Windows\System32\\"),
            r#""C:\Windows\System32\mmc.exe" "C:\Windows\System32\devmgmt.msc""#
        );
    }

    #[test]
    fn screen_record_carries_private_text_but_debug_output_does_not() {
        let view = DeviceView {
            group: 3,
            kind: DeviceKind::Mouse,
            bus: DeviceBus::Usb,
            display_name: Some("Emily's Mouse".into()),
            instance_id: r"USB\VID_045E&PID_0825\EMILYSERIAL".into(),
            parent: None,
            manufacturer: Some("Contoso".into()),
            description: Some("USB Optical Mouse".into()),
            hardware_id: Some(r"USB\VID_045E&PID_0825".into()),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
            disk_number: None,
            adapter_luid: None,
            interface_id: None,
        };
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["displayName"], "Emily's Mouse");
        assert_eq!(json["instanceId"], r"USB\VID_045E&PID_0825\EMILYSERIAL");
        let debug = format!("{view:?}");
        for hidden in ["Emily", "EMILYSERIAL"] {
            assert!(!debug.contains(hidden), "Debug leaked {hidden}");
        }
        assert_eq!(
            serde_json::to_value(json!({
                "group": 3,
                "kind": "mouse",
                "bus": "usb",
            }))
            .unwrap()["kind"],
            "mouse"
        );
    }

    #[test]
    fn stopping_without_a_watch_is_safe() {
        stop_watch();
        stop_watch();
    }

    #[derive(Default)]
    struct FakeLog {
        created: usize,
        dropped: usize,
        live: usize,
        max_live: usize,
        sleep_enter: usize,
        sleep_resume: usize,
    }

    struct FakeWatcher {
        log: std::sync::Arc<std::sync::Mutex<FakeLog>>,
    }

    impl super::DropoutWatch for FakeWatcher {
        fn sleep_enter(&self) {
            self.log.lock().unwrap().sleep_enter += 1;
        }

        fn sleep_resume(&self) {
            self.log.lock().unwrap().sleep_resume += 1;
        }
    }

    impl Drop for FakeWatcher {
        fn drop(&mut self) {
            let mut log = self.log.lock().unwrap();
            log.dropped += 1;
            log.live -= 1;
        }
    }

    #[test]
    fn dropout_setting_page_toggle_keeps_one_watcher_and_forwards_sleep() {
        use super::{DropoutSlots, dropout_target, update_dropout};
        use std::path::Path;
        use std::sync::{Arc, Mutex};

        let log = Arc::new(Mutex::new(FakeLog::default()));
        let slots = DropoutSlots::new();
        let create = |log: &Arc<Mutex<FakeLog>>| {
            let log = log.clone();
            move |_: &Path| {
                let mut state = log.lock().unwrap();
                state.created += 1;
                state.live += 1;
                state.max_live = state.max_live.max(state.live);
                Some(FakeWatcher { log: log.clone() })
            }
        };
        let apply = |slots: &DropoutSlots<FakeWatcher>,
                     page: bool,
                     preference: bool,
                     log: &Arc<Mutex<FakeLog>>| {
            assert!(update_dropout(
                slots,
                Path::new("unused"),
                dropout_target(page, preference),
                create(log),
            ));
        };
        // Off by default: no watcher until enabled.
        apply(&slots, true, false, &log);
        assert!(!slots.active());
        assert_eq!(log.lock().unwrap().created, 0);
        // Turning the setting on creates one; repeating creates no second.
        apply(&slots, true, true, &log);
        apply(&slots, true, true, &log);
        assert!(slots.active());
        {
            let state = log.lock().unwrap();
            assert_eq!(state.created, 1);
            assert_eq!(state.live, 1);
            assert_eq!(state.max_live, 1);
        }
        slots.sleep_enter();
        slots.sleep_resume();
        {
            let state = log.lock().unwrap();
            assert_eq!(state.sleep_enter, 1);
            assert_eq!(state.sleep_resume, 1);
        }
        // Turning the page off stops recording; sleep no longer reaches a watcher.
        apply(&slots, false, true, &log);
        assert!(!slots.active());
        slots.sleep_enter();
        {
            let state = log.lock().unwrap();
            assert_eq!(state.dropped, 1);
            assert_eq!(state.live, 0);
            assert_eq!(state.sleep_enter, 1);
        }
        // Turning the page back on resumes one watcher, still at most one live.
        apply(&slots, true, true, &log);
        assert!(slots.active());
        {
            let state = log.lock().unwrap();
            assert_eq!(state.created, 2);
            assert_eq!(state.max_live, 1);
        }
        // Turning the setting off removes the watcher.
        apply(&slots, true, false, &log);
        assert!(!slots.active());
        assert_eq!(log.lock().unwrap().dropped, 2);
        apply(&slots, true, false, &log);
        assert_eq!(log.lock().unwrap().dropped, 2);
    }

    #[test]
    fn dropout_list_is_newest_first_capped_and_counts_every_record() {
        use super::dropout_view;
        use goodgood_core::devices::dropout::DropoutRecord;
        let now = 1_800_000_000_000i64;
        let records: Vec<DropoutRecord> = (0..60)
            .map(|index| DropoutRecord {
                id: format!("r{index}"),
                disappeared_at: now - (60 - index) * 1_000,
                returned_at: now - (60 - index) * 1_000 + 500,
                kind: goodgood_core::devices::DeviceKind::Storage,
                model: Some("External Disk".into()),
            })
            .collect();
        let view = dropout_view(records);
        assert_eq!(view.total, 60);
        assert_eq!(view.records.len(), 50);
        assert_eq!(view.records[0].id, "r59");
        assert_eq!(view.records[49].id, "r10");
        assert!(
            view.records
                .windows(2)
                .all(|pair| pair[0].returned_at >= pair[1].returned_at)
        );
        assert_eq!(
            super::dropout_folder_for(std::path::Path::new(r"C:\data")),
            std::path::Path::new(r"C:\data").join("device-dropouts")
        );
    }
}
