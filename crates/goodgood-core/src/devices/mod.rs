//! Connected PnP devices and their drivers, read through CfgMgr32.
//!
//! The list has one entry per present devnode. A physical device can expose
//! several devnodes (a gaming mouse also has keyboard interfaces), so the kind
//! is chosen for the device's container group and assigned to each of its
//! devnodes. Values Windows does not report stay `None`; nothing is inferred.
//! Instance IDs, parent IDs and user-given names are wrapped in [`PrivateText`]
//! so they never reach serialized or debug output. Diagnostic logs must not
//! include names or IDs.

mod classify;
pub mod driver_store;
pub mod dropout;
pub mod export;
pub mod group;
mod identity;
pub use identity::PerformanceIdentity;
pub mod inventory;
pub mod judge;
mod links;
mod notify;
pub mod ports;
pub(crate) mod property;
pub mod removal;
mod text;
pub mod tree;
mod usb;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows::Win32::Foundation::DEVPROPKEY;
use windows::core::{GUID, PCWSTR};

use self::classify::{KindNode, bus_for, classify, is_software_enumerator};
pub use self::notify::{DeviceWatch, DeviceWatchStop};
pub use self::text::PrivateText;
use self::text::{clean_id, clean_text, public_hardware_id};

/// Device kinds, grouped on the device page by [`DeviceKind::category`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    Motherboard,
    Processor,
    Firmware,
    Memory,
    Storage,
    Graphics,
    Monitor,
    Mouse,
    Keyboard,
    Gamepad,
    Receiver,
    Pen,
    Microphone,
    Speaker,
    Headphones,
    Earbuds,
    SoundCard,
    Camera,
    Network,
    BluetoothRadio,
    Phone,
    Printer,
    Hub,
    Controller,
    Other,
    Unknown,
}

/// The page's top-level device groups (HW-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceCategory {
    System,
    Memory,
    Storage,
    Graphics,
    Usb,
    Network,
    Audio,
    Input,
    Bluetooth,
    Other,
}

impl DeviceKind {
    /// Top-level category shown on the device page.
    pub fn category(self) -> DeviceCategory {
        match self {
            Self::Motherboard | Self::Processor | Self::Firmware => DeviceCategory::System,
            Self::Memory => DeviceCategory::Memory,
            Self::Storage => DeviceCategory::Storage,
            Self::Graphics | Self::Monitor => DeviceCategory::Graphics,
            Self::Hub => DeviceCategory::Usb,
            Self::Network => DeviceCategory::Network,
            Self::Microphone
            | Self::Speaker
            | Self::Headphones
            | Self::Earbuds
            | Self::SoundCard => DeviceCategory::Audio,
            Self::Mouse | Self::Keyboard | Self::Gamepad | Self::Receiver | Self::Pen => {
                DeviceCategory::Input
            }
            Self::BluetoothRadio => DeviceCategory::Bluetooth,
            Self::Camera
            | Self::Phone
            | Self::Printer
            | Self::Controller
            | Self::Other
            | Self::Unknown => DeviceCategory::Other,
        }
    }
}

/// How a device is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceBus {
    System,
    Memory,
    Usb,
    Pcie,
    Storage,
    Bluetooth,
    Display,
    Audio,
    Network,
    Other,
}

/// Driver fields as Device Manager reports them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverInfo {
    pub service: Option<String>,
    pub version: Option<String>,
    /// Calendar date in `YYYY-MM-DD` form, from the INF FILETIME.
    pub date: Option<String>,
    pub provider: Option<String>,
    pub inf: Option<String>,
}

/// Bus link speeds reported by Windows, filled by the USB and PCIe collector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLink {
    pub current: Option<LinkSpeed>,
    pub maximum: Option<LinkSpeed>,
    /// USB only: the fastest speed Windows reports for the port. Windows only
    /// tells 1.1, 2.0 and 3.x support, so the 3.x value stays at 5,000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_maximum: Option<LinkSpeed>,
    /// USB only: what is known of the port sharing this device's connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb_pairing: Option<UsbPairing>,
}

/// A USB 3.x connector is a 2.0 port and a 3.x port. This says what was found
/// on the other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsbPairing {
    /// Nothing else is connected there, or the connector has one port.
    Single,
    /// The other half of the same device: this is one side of a 3.x hub.
    Paired,
    /// It could not be read, so a slower speed may only be one half's.
    Unconfirmed,
}

/// A reported link speed. USB low speed (1.5 Mbps) is stored as 1, and any
/// speed faster than 5 Gbps is stored as 10,000, meaning 10 Gbps or faster,
/// because Windows does not distinguish the faster rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "bus", rename_all = "camelCase")]
pub enum LinkSpeed {
    Pcie { generation: u32, lanes: u32 },
    Usb { mbps: u32 },
}

impl LinkSpeed {
    /// A USB speed from a Windows-reported value, capping faster rates at the
    /// 10 Gbps-or-faster value.
    pub fn usb(mbps: u32) -> Self {
        Self::Usb {
            mbps: if mbps > 5_000 { 10_000 } else { mbps },
        }
    }
}

/// Whether the link speeds of a list could all be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkReadStatus {
    Complete,
    /// Some links could not be read in time; the returned ones are included.
    Partial,
    Unavailable,
}

/// A device list together with the completeness of its link read (HW-04) and
/// USB connectors read from the same hub pass (HW-11).
#[derive(Clone, Debug)]
pub struct DeviceList {
    pub devices: Vec<Device>,
    pub links: LinkReadStatus,
    pub ports: ports::UsbPorts,
}

/// One present devnode and its driver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Devnodes of one physical device share this number. It only holds within
    /// one list and says nothing about the device.
    pub group: u32,
    pub kind: DeviceKind,
    pub bus: DeviceBus,
    /// Friendly name Windows shows; may be a name the user gave the device.
    #[serde(skip)]
    pub display_name: Option<PrivateText>,
    pub manufacturer: Option<String>,
    /// Product or model string from the bus, otherwise the driver description.
    pub description: Option<String>,
    /// Public identifier reduced to the manufacturer and product number only.
    pub hardware_id: Option<String>,
    /// Parent devnode's instance ID, which may contain a serial or address.
    #[serde(skip)]
    pub parent: Option<PrivateText>,
    /// The devnode's instance ID, which may contain a serial or address.
    #[serde(skip)]
    pub instance_id: PrivateText,
    /// Device Manager problem code; `Some(0)` means working, `None` unread.
    pub problem_code: Option<u32>,
    pub software: bool,
    pub driver: Option<DriverInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<DeviceLink>,
}

impl Device {
    pub fn category(&self) -> DeviceCategory {
        self.kind.category()
    }
}

const fn key(fmtid: u128, pid: u32) -> DEVPROPKEY {
    DEVPROPKEY {
        fmtid: GUID::from_u128(fmtid),
        pid,
    }
}

// devpkey.h and cfg.h device property keys.
const DEVICE: u128 = 0xa45c254e_df1c_4efd_8020_67d146a850e0;
const DEVICE_DESC: DEVPROPKEY = key(DEVICE, 2);
const HARDWARE_IDS: DEVPROPKEY = key(DEVICE, 3);
const SERVICE: DEVPROPKEY = key(DEVICE, 6);
const CLASS: DEVPROPKEY = key(DEVICE, 9);
const MANUFACTURER: DEVPROPKEY = key(DEVICE, 13);
const FRIENDLY_NAME: DEVPROPKEY = key(DEVICE, 14);
const ENUMERATOR: DEVPROPKEY = key(DEVICE, 24);
const NODE: u128 = 0x4340a6c5_93fa_4706_972c_7b648008a5a7;
const PROBLEM_CODE: DEVPROPKEY = key(NODE, 3);
const PARENT: DEVPROPKEY = key(NODE, 8);
const BUS: u128 = 0x540b947e_8b40_45bc_a8a2_6a0b894cbda2;
const BUS_REPORTED_DESC: DEVPROPKEY = key(BUS, 4);
const CONTAINER_ID: DEVPROPKEY = key(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c, 2);
const DRIVER: u128 = 0xa8b865dd_2e3d_4094_ad97_e593a70c75d6;
const DRIVER_DATE: DEVPROPKEY = key(DRIVER, 2);
const DRIVER_VERSION: DEVPROPKEY = key(DRIVER, 3);
const DRIVER_INF: DEVPROPKEY = key(DRIVER, 5);
const DRIVER_PROVIDER: DEVPROPKEY = key(DRIVER, 9);
// DEVPKEY_Device_Driver, the driver key name the USB hub IOCTL also reports.
const DEVICE_DRIVER: DEVPROPKEY = key(DEVICE, 11);

/// The container Windows gives every built-in device; each built-in devnode is
/// its own group.
const LOCAL_CONTAINER: &str = "00000000-0000-0000-ffff-ffffffffffff";

/// Maximum UTF-16 units accepted for the device ID list.
const MAX_ID_LIST_UNITS: usize = 2 * 1024 * 1024;

/// Reads every present devnode and its driver in one pass.
///
/// The function completes on the calling thread. CfgMgr32 property queries have
/// no timeout, so a driver that does not answer holds that thread; run `list`
/// on a dedicated worker thread, keep the last list visible until it returns,
/// and do not start another read while one is still running.
///
/// A property that cannot be read becomes `None`, one failing device does not
/// stop the others, and a device that disappears while being read is dropped
/// silently.
pub fn list() -> Vec<Device> {
    list_detailed().devices
}

/// Reads the present devices and fills reported USB and PCIe link speeds.
///
/// A hub that does not answer within its timeout is left out and reported in
/// `links` as partial; it is not queried again until its earlier request ends,
/// so a slow hub does not delay the device list itself.
pub fn list_detailed() -> DeviceList {
    let mut nodes: Vec<Node> = present_device_ids()
        .into_iter()
        .filter_map(read_node)
        .collect();
    assign_kinds(&mut nodes);
    let collection = links::apply(&mut nodes);
    let driver_keys: Vec<Option<String>> =
        nodes.iter().map(|node| node.driver_key.clone()).collect();
    let ports = ports::build(&collection.hubs, &driver_keys);
    DeviceList {
        devices: nodes.into_iter().map(into_device).collect(),
        links: collection.status,
        ports,
    }
}

struct Node {
    instance_id: String,
    devinst: u32,
    driver_key: Option<String>,
    link: Option<DeviceLink>,
    class: Option<String>,
    enumerator: String,
    container: Option<String>,
    display_name: Option<PrivateText>,
    description: Option<String>,
    manufacturer: Option<String>,
    hardware_id: Option<String>,
    parent: Option<PrivateText>,
    problem: Option<u32>,
    driver: Option<DriverInfo>,
    software: bool,
    group: u32,
    kind: DeviceKind,
    bus: DeviceBus,
}

fn present_device_ids() -> Vec<String> {
    for _ in 0..3 {
        let mut len = 0u32;
        let status = unsafe {
            CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR::null(), CM_GETIDLIST_FILTER_PRESENT)
        };
        if status != CR_SUCCESS || len == 0 || len as usize > MAX_ID_LIST_UNITS {
            return Vec::new();
        }
        let mut buffer = vec![0u16; len as usize];
        let status = unsafe {
            CM_Get_Device_ID_ListW(PCWSTR::null(), &mut buffer, CM_GETIDLIST_FILTER_PRESENT)
        };
        if status == CR_BUFFER_SMALL {
            continue;
        }
        if status != CR_SUCCESS {
            return Vec::new();
        }
        return split_multi_sz(&buffer);
    }
    Vec::new()
}

fn split_multi_sz(buffer: &[u16]) -> Vec<String> {
    buffer
        .split(|&word| word == 0)
        .filter(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .filter(|value| !value.is_empty())
        .collect()
}

fn locate(instance_id: &str) -> Option<u32> {
    let wide = crate::util::wide(instance_id);
    let mut devinst = 0u32;
    let status = unsafe {
        CM_Locate_DevNodeW(
            &mut devinst,
            PCWSTR(wide.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    (status == CR_SUCCESS).then_some(devinst)
}

fn read_node(instance_id: String) -> Option<Node> {
    let devinst = locate(&instance_id)?;
    let class = property::string(devinst, &CLASS).and_then(|value| clean_text(&value));
    let enumerator = property::string(devinst, &ENUMERATOR)
        .and_then(|value| clean_text(&value))
        .map(|value| value.to_ascii_uppercase())
        .or_else(|| {
            instance_id
                .split('\\')
                .next()
                .map(str::to_ascii_uppercase)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default();
    let container = property::guid_string(devinst, &CONTAINER_ID);
    let display_name = property::string(devinst, &FRIENDLY_NAME)
        .and_then(|value| clean_text(&value))
        .map(PrivateText::new);
    let model = property::string(devinst, &BUS_REPORTED_DESC).and_then(|value| clean_text(&value));
    let driver_desc = property::string(devinst, &DEVICE_DESC).and_then(|value| clean_text(&value));
    let description = model.or(driver_desc);
    let manufacturer =
        property::string(devinst, &MANUFACTURER).and_then(|value| clean_text(&value));
    let hardware_id =
        property::string_list(devinst, &HARDWARE_IDS).and_then(|ids| public_hardware_id(&ids));
    let parent = property::string(devinst, &PARENT)
        .and_then(|value| clean_id(&value))
        .map(PrivateText::new);
    let problem = property::u32(devinst, &PROBLEM_CODE);
    let driver = read_driver(devinst);
    let driver_key = property::string(devinst, &DEVICE_DRIVER).and_then(|value| clean_text(&value));
    let software = is_software_enumerator(&enumerator);
    // Confirm the node is still present after the reads; a device removed in
    // the meantime is dropped quietly.
    locate(&instance_id)?;
    Some(Node {
        instance_id,
        devinst,
        driver_key,
        link: None,
        class,
        enumerator,
        container,
        display_name,
        description,
        manufacturer,
        hardware_id,
        parent,
        problem,
        driver,
        software,
        group: 0,
        kind: DeviceKind::Other,
        bus: DeviceBus::Other,
    })
}

fn read_driver(devinst: u32) -> Option<DriverInfo> {
    let service = property::string(devinst, &SERVICE).and_then(|value| clean_text(&value));
    let version = property::string(devinst, &DRIVER_VERSION).and_then(|value| clean_text(&value));
    let date = property::date(devinst, &DRIVER_DATE);
    let provider = property::string(devinst, &DRIVER_PROVIDER).and_then(|value| clean_text(&value));
    let inf = property::string(devinst, &DRIVER_INF).and_then(|value| clean_text(&value));
    if service.is_none()
        && version.is_none()
        && date.is_none()
        && provider.is_none()
        && inf.is_none()
    {
        return None;
    }
    Some(DriverInfo {
        service,
        version,
        date,
        provider,
        inf,
    })
}

fn assign_kinds(nodes: &mut [Node]) {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, node) in nodes.iter().enumerate() {
        let key = match node.container.as_deref() {
            Some(container) if container != LOCAL_CONTAINER => format!("c:{container}"),
            _ => format!("n:{index}"),
        };
        groups.entry(key).or_default().push(index);
    }
    let mut kinds = vec![DeviceKind::Other; nodes.len()];
    for (group, indexes) in groups.values().enumerate() {
        let kind_nodes: Vec<KindNode<'_>> = indexes
            .iter()
            .map(|&index| KindNode {
                class: nodes[index].class.as_deref().unwrap_or(""),
                instance_id: &nodes[index].instance_id,
                enumerator: &nodes[index].enumerator,
                problem: nodes[index].problem,
            })
            .collect();
        let name = group_name(nodes, indexes);
        let kind = classify(&kind_nodes, &name);
        for &index in indexes {
            kinds[index] = kind;
            nodes[index].group = group as u32;
        }
    }
    for (node, kind) in nodes.iter_mut().zip(kinds) {
        node.kind = kind;
        node.bus = bus_for(&node.enumerator, kind);
    }
}

const DEFINING_CLASSES: [&str; 10] = [
    "Camera",
    "Image",
    "Monitor",
    "Mouse",
    "Keyboard",
    "MEDIA",
    "Net",
    "Printer",
    "WPD",
    "DiskDrive",
];

fn node_name(node: &Node) -> Option<&str> {
    node.description
        .as_deref()
        .or_else(|| node.display_name.as_ref().map(PrivateText::as_str))
}

fn group_name(nodes: &[Node], indexes: &[usize]) -> String {
    for class in DEFINING_CLASSES {
        for &index in indexes {
            let node = &nodes[index];
            if node
                .class
                .as_deref()
                .is_some_and(|node_class| node_class.eq_ignore_ascii_case(class))
                && let Some(name) = node_name(node)
            {
                return name.to_owned();
            }
        }
    }
    for &index in indexes {
        if let Some(name) = node_name(&nodes[index]) {
            return name.to_owned();
        }
    }
    String::new()
}

fn into_device(node: Node) -> Device {
    Device {
        group: node.group,
        kind: node.kind,
        bus: node.bus,
        display_name: node.display_name,
        manufacturer: node.manufacturer,
        description: node.description,
        hardware_id: node.hardware_id,
        parent: node.parent,
        instance_id: PrivateText::new(clean_id(&node.instance_id).unwrap_or_default()),
        problem_code: node.problem,
        software: node.software,
        driver: node.driver,
        link: node.link,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_list_has_present_devices_without_printing_names() {
        let devices = super::list();
        assert!(!devices.is_empty(), "no present devices were found");
    }

    #[test]
    fn instance_ids_and_user_names_stay_out_of_serialized_and_debug_output() {
        let device = Device {
            group: 0,
            kind: DeviceKind::Mouse,
            bus: DeviceBus::Usb,
            display_name: Some(PrivateText::new("Jane's Mouse".to_owned())),
            manufacturer: Some("Contoso".to_owned()),
            description: Some("USB Mouse".to_owned()),
            hardware_id: Some(r"USB\VID_045E&PID_0825".to_owned()),
            parent: Some(PrivateText::new(
                "USB\\VID_045E&PID_0825\\PARENTSERIAL".to_owned(),
            )),
            instance_id: PrivateText::new("USB\\VID_045E&PID_0825\\CHILDSERIAL".to_owned()),
            problem_code: Some(0),
            software: false,
            driver: Some(DriverInfo {
                service: Some("mouhid".to_owned()),
                version: Some("10.0".to_owned()),
                date: Some("2024-01-01".to_owned()),
                provider: Some("Microsoft".to_owned()),
                inf: Some("input.inf".to_owned()),
            }),
            link: None,
        };
        let json = serde_json::to_string(&device).unwrap();
        for hidden in ["Jane", "PARENTSERIAL", "CHILDSERIAL"] {
            assert!(!json.contains(hidden), "JSON leaked {hidden}");
        }
        for skipped in ["displayName", "instanceId", "parent"] {
            assert!(!json.contains(skipped), "JSON kept {skipped}");
        }
        let debug = format!("{device:?}");
        for hidden in ["Jane", "PARENTSERIAL", "CHILDSERIAL"] {
            assert!(!debug.contains(hidden), "Debug leaked {hidden}");
        }
        assert_eq!(device.category(), DeviceCategory::Input);
    }
}
