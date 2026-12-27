//! Device list reads, change notifications and Device Manager launch.
//!
//! The core returns devices whose display name and instance ID are private
//! text. The screen needs both, so the adapter copies them into a screen-only
//! record here; the record is sent with the command response and is never
//! written to preferences or diagnostic logs. Instance IDs and user-given
//! names stay out of the list copy and the hardware ID copy built by the
//! frontend.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use goodgood_core::devices::export::{self, Options, Report};
use goodgood_core::devices::inventory::{self as shared, Counts, Inventory, ListedDevice};
use goodgood_core::devices::judge::{Judgment, Outcome, Reason};
use goodgood_core::devices::{
    self, Device, DeviceBus, DeviceKind, DeviceLink, DeviceWatchStop, DriverInfo, LinkReadStatus,
};
use goodgood_core::smbios::{Bios, Board, MemoryModule, Processor, Smbios, VmKind};
use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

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
    pub manufacturer: Option<String>,
    pub description: Option<String>,
    pub hardware_id: Option<String>,
    pub problem_code: Option<u32>,
    pub software: bool,
    pub driver: Option<DriverInfo>,
    pub link: Option<DeviceLink>,
}

impl From<Device> for DeviceView {
    fn from(device: Device) -> Self {
        Self {
            group: device.group,
            kind: device.kind,
            bus: device.bus,
            display_name: device.display_name.map(|name| name.as_str().to_owned()),
            instance_id: device.instance_id.as_str().to_owned(),
            manufacturer: device.manufacturer,
            description: device.description,
            hardware_id: device.hardware_id,
            problem_code: device.problem_code,
            software: device.software,
            driver: device.driver,
            link: device.link,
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
                    parent: None,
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
        ports: Default::default(),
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
    Ok(DeviceListView::from_inventory(&inventory))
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
            manufacturer: Some("Contoso".into()),
            description: Some("USB Optical Mouse".into()),
            hardware_id: Some(r"USB\VID_045E&PID_0825".into()),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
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
}
