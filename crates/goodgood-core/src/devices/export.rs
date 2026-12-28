//! Saved device reports (CSV and HTML) and the console text view.
//!
//! The report types here carry only values safe to hand around: they have no
//! field for the computer name, user names, serial numbers, Bluetooth
//! addresses, instance IDs or user-given device names. Bluetooth devices keep
//! only their kind and bus-reported model; manufacturer, driver, hardware ID
//! and speeds are left out. Wording comes from the caller's
//! lookup, and CSV/HTML cell handling is shared with `audit::report`.

use std::fmt::Write as _;
use std::io;

use serde::Serialize;

use crate::audit::report::{self, Text};
use crate::device_problems::NO_PROBLEM;
use crate::smbios::{MemorySpeedNote, Smbios, VmKind};

use super::group::{self, GroupSelection};
use super::inventory::{self, Inventory};
use super::judge::{Judgment, Outcome, Reason};
use super::{DeviceBus, DeviceKind, DriverInfo, LinkReadStatus, LinkSpeed};

/// Overrides for the rendered report. Without `created_at` or `read_at` the
/// report writes UTC.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub created_at: Option<String>,
    pub read_at: Option<String>,
}

/// Counts shown in every format. The first five mirror [`inventory::Counts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub total: usize,
    pub included: usize,
    pub excluded_software: usize,
    pub software: usize,
    pub problems: usize,
    pub slow: usize,
    pub disabled: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardReport {
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiosReport {
    pub manufacturer: Option<String>,
    pub version: Option<String>,
    pub release_date: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessorReport {
    pub manufacturer: Option<String>,
    pub name: Option<String>,
    pub socket: Option<String>,
    pub cores: u32,
    pub threads: u32,
    pub base_mhz: u32,
    pub max_mhz: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryModuleReport {
    pub slot: Option<String>,
    pub bank: Option<String>,
    pub size_mb: u64,
    pub kind: Option<String>,
    pub form_factor: Option<String>,
    pub rated_mts: u32,
    pub configured_mts: u32,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    pub speed_note: Option<MemorySpeedNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemReport {
    pub board: BoardReport,
    pub bios: BiosReport,
    pub processor: ProcessorReport,
    pub memory_modules: Vec<MemoryModuleReport>,
    pub virtual_machine: Option<VmKind>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProblemReport {
    pub code: u32,
    pub is_error: bool,
    pub is_disabled: bool,
}

/// One row of the saved device table, built from safe values only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceReport {
    pub kind: DeviceKind,
    pub bus: DeviceBus,
    pub software: bool,
    pub manufacturer: Option<String>,
    /// Model or driver description; Bluetooth devices report the bus-reported
    /// model here and leave the other identifying fields empty.
    pub model: Option<String>,
    pub current_speed: Option<LinkSpeed>,
    pub maximum_speed: Option<LinkSpeed>,
    pub port_maximum: Option<LinkSpeed>,
    pub problem_code: Option<u32>,
    pub problem: Option<ProblemReport>,
    pub judgment: Option<Judgment>,
    pub driver_version: Option<String>,
    pub driver_date: Option<String>,
    pub driver_provider: Option<String>,
    pub hardware_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub created_at: i64,
    /// Unix milliseconds when the device list and link speeds were read.
    pub read_at: i64,
    pub summary: Summary,
    pub links: LinkReadStatus,
    pub system: SystemReport,
    pub devices: Vec<DeviceReport>,
}

/// Builds the safe report from a shared inventory, recording the same time for
/// the report and the read.
pub fn build(inventory: &Inventory, include_software: bool, created_at: i64) -> Report {
    build_with_read_at(inventory, include_software, created_at, created_at)
}

/// Builds the safe report with separate creation and link-read times.
///
/// Rows and counts use the same physical device groups as the device page.
/// Software device groups without a problem code are absent unless
/// `include_software` is set; their number is always recorded. Every summary
/// count is a physical device group count, so `total` is `included +
/// excluded_software` when software groups are hidden.
pub fn build_with_read_at(
    inventory: &Inventory,
    include_software: bool,
    created_at: i64,
    read_at: i64,
) -> Report {
    let mut devices = Vec::new();
    let mut excluded_software = 0usize;
    let mut total = 0usize;
    let mut software = 0usize;
    let mut problems = 0usize;
    let mut slow = 0usize;
    let mut disabled = 0usize;
    for listed in group::group_listed(&inventory.devices) {
        total += 1;
        if listed.selection.hidden_by_default {
            software += 1;
        }
        if listed.selection.problem {
            problems += 1;
        }
        if listed.selection.slow {
            slow += 1;
        }
        if listed.selection.disabled {
            disabled += 1;
        }
        if !include_software && listed.selection.hidden_by_default {
            excluded_software += 1;
            continue;
        }
        devices.push(device_report(&listed.selection));
    }
    let summary = Summary {
        total,
        included: devices.len(),
        excluded_software,
        software,
        problems,
        slow,
        disabled,
    };
    Report {
        created_at,
        read_at,
        summary,
        links: inventory.links,
        system: system_report(&inventory.smbios, inventory.virtual_machine),
        devices,
    }
}

fn device_report(selection: &GroupSelection) -> DeviceReport {
    let bluetooth = selection.bus == DeviceBus::Bluetooth;
    let model = selection.description.clone();
    let driver: Option<&DriverInfo> = if bluetooth {
        None
    } else {
        selection.driver.as_ref()
    };
    let (current_speed, maximum_speed, port_maximum) = if bluetooth {
        (None, None, None)
    } else {
        match &selection.link {
            Some(link) => (link.current, link.maximum, link.port_maximum),
            None => (None, None, None),
        }
    };
    let problem = group::group_problem(selection);
    let problem_code = problem
        .map(|problem| problem.code)
        .or(selection.problem_code);
    DeviceReport {
        kind: selection.kind,
        bus: selection.bus,
        software: selection.software,
        manufacturer: if bluetooth {
            None
        } else {
            selection.manufacturer.clone()
        },
        model,
        current_speed,
        maximum_speed,
        port_maximum,
        problem_code,
        problem: problem.map(|problem| ProblemReport {
            code: problem.code,
            is_error: problem.is_error,
            is_disabled: problem.is_disabled,
        }),
        judgment: selection.judgment,
        driver_version: driver.and_then(|driver| driver.version.clone()),
        driver_date: driver.and_then(|driver| driver.date.clone()),
        driver_provider: driver.and_then(|driver| driver.provider.clone()),
        hardware_id: if bluetooth {
            None
        } else {
            reduce_hardware_id(selection.hardware_id.as_deref())
        },
    }
}

fn reduce_hardware_id(value: Option<&str>) -> Option<String> {
    value.and_then(|id| super::text::public_hardware_id(&[id.to_owned()]))
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn system_report(smbios: &Smbios, virtual_machine: Option<VmKind>) -> SystemReport {
    let is_virtual_machine = virtual_machine.is_some();
    SystemReport {
        board: BoardReport {
            manufacturer: non_empty(&smbios.board.manufacturer),
            product: non_empty(&smbios.board.product),
            version: non_empty(&smbios.board.version),
        },
        bios: BiosReport {
            manufacturer: non_empty(&smbios.bios.manufacturer),
            version: non_empty(&smbios.bios.version),
            release_date: non_empty(&smbios.bios.release_date),
        },
        processor: ProcessorReport {
            manufacturer: non_empty(&smbios.processor.manufacturer),
            name: non_empty(&smbios.processor.name),
            socket: non_empty(&smbios.processor.socket),
            cores: smbios.processor.cores,
            threads: smbios.processor.threads,
            base_mhz: smbios.processor.base_mhz,
            max_mhz: smbios.processor.max_mhz,
        },
        memory_modules: smbios
            .memory_modules
            .iter()
            .map(|module| MemoryModuleReport {
                slot: non_empty(&module.slot),
                bank: non_empty(&module.bank),
                size_mb: module.size_mb,
                kind: module.kind.clone().and_then(|kind| non_empty(&kind)),
                form_factor: module
                    .form_factor
                    .clone()
                    .and_then(|value| non_empty(&value)),
                rated_mts: module.rated_mts,
                configured_mts: module.configured_mts,
                manufacturer: non_empty(&module.manufacturer),
                part_number: non_empty(&module.part_number),
                speed_note: module.speed_note_for(is_virtual_machine),
            })
            .collect(),
        virtual_machine,
    }
}

// ---- wording -----------------------------------------------------------------

fn key(name: &str) -> String {
    format!("devicesReport.{name}")
}

fn label(text: Text, name: &str) -> String {
    text(&key(name))
}

fn fill(template: &str, args: &[(&str, String)]) -> String {
    let mut out = template.to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

fn created_text(report: &Report, options: &Options) -> String {
    options
        .created_at
        .clone()
        .unwrap_or_else(|| report::utc(report.created_at))
}

fn read_text(report: &Report, options: &Options) -> String {
    options
        .read_at
        .clone()
        .unwrap_or_else(|| report::utc(report.read_at))
}

fn not_reported(text: Text) -> String {
    label(text, "notReported")
}

fn optional(value: Option<&str>, text: Text) -> String {
    value
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| not_reported(text))
}

fn kind_text(kind: DeviceKind, text: Text) -> String {
    let name = match kind {
        DeviceKind::Motherboard => "motherboard",
        DeviceKind::Processor => "processor",
        DeviceKind::Firmware => "firmware",
        DeviceKind::Memory => "memory",
        DeviceKind::Storage => "storage",
        DeviceKind::Graphics => "graphics",
        DeviceKind::Monitor => "monitor",
        DeviceKind::Mouse => "mouse",
        DeviceKind::Keyboard => "keyboard",
        DeviceKind::Gamepad => "gamepad",
        DeviceKind::Receiver => "receiver",
        DeviceKind::Pen => "pen",
        DeviceKind::Microphone => "microphone",
        DeviceKind::Speaker => "speaker",
        DeviceKind::Headphones => "headphones",
        DeviceKind::Earbuds => "earbuds",
        DeviceKind::SoundCard => "soundCard",
        DeviceKind::Camera => "camera",
        DeviceKind::Network => "network",
        DeviceKind::BluetoothRadio => "bluetoothRadio",
        DeviceKind::Phone => "phone",
        DeviceKind::Printer => "printer",
        DeviceKind::Hub => "hub",
        DeviceKind::Controller => "controller",
        DeviceKind::Other => "other",
        DeviceKind::Unknown => "unknown",
    };
    text(&key(&format!("kind.{name}")))
}

fn bus_text(bus: DeviceBus, text: Text) -> String {
    let name = match bus {
        DeviceBus::System => "system",
        DeviceBus::Memory => "memory",
        DeviceBus::Usb => "usb",
        DeviceBus::Pcie => "pcie",
        DeviceBus::Storage => "storage",
        DeviceBus::Bluetooth => "bluetooth",
        DeviceBus::Display => "display",
        DeviceBus::Audio => "audio",
        DeviceBus::Network => "network",
        DeviceBus::Other => "other",
    };
    text(&key(&format!("bus.{name}")))
}

/// A reported speed, with "10 Gbps or faster" and "1.5 Mbps" named as the
/// operating system reports them.
pub fn speed_text(speed: LinkSpeed, text: Text) -> String {
    match speed {
        LinkSpeed::Pcie { generation, lanes } => format!("PCIe {generation}.0 x{lanes}"),
        LinkSpeed::Usb { mbps: 10_000 } => label(text, "speed.usbFastest"),
        LinkSpeed::Usb { mbps: 1 } => label(text, "speed.usbLow"),
        LinkSpeed::Usb { mbps } if mbps >= 1_000 && mbps % 1_000 == 0 => {
            format!("{} Gbps", mbps / 1_000)
        }
        LinkSpeed::Usb { mbps } => format!("{mbps} Mbps"),
    }
}

fn optional_speed(speed: Option<LinkSpeed>, text: Text) -> String {
    speed.map_or_else(|| not_reported(text), |speed| speed_text(speed, text))
}

fn memory_note_text(module: &MemoryModuleReport, note: MemorySpeedNote, text: Text) -> String {
    let (meaning_key, check_key) = inventory::memory_note_keys(note);
    let kind = module.kind.clone().unwrap_or_else(|| not_reported(text));
    let meaning = fill(
        &text(meaning_key),
        &[
            ("kind", kind),
            ("speed", module.rated_mts.to_string()),
            ("configured", module.configured_mts.to_string()),
            ("rated", module.rated_mts.to_string()),
        ],
    );
    format!("{meaning} {}", text(check_key))
}

fn problem_reason(problem: ProblemReport, text: Text) -> String {
    let Some(info) = inventory::problem_info(problem.code) else {
        return not_reported(text);
    };
    format!("{} {}", text(info.meaning_key), text(info.check_key))
}

fn judgment_reason(judgment: Judgment, text: Text) -> String {
    let (meaning_key, check_key) = inventory::reason_keys(judgment.reason);
    format!("{} {}", text(meaning_key), text(check_key))
}

fn status_reason(device: &DeviceReport, text: Text) -> (String, String) {
    if let Some(problem) = device.problem {
        let status = if problem.is_disabled {
            fill(
                &label(text, "status.disabled"),
                &[("code", problem.code.to_string())],
            )
        } else if problem.is_error {
            fill(
                &label(text, "status.problem"),
                &[("code", problem.code.to_string())],
            )
        } else {
            label(text, "status.normal")
        };
        return (status, problem_reason(problem, text));
    }
    // A device that works is normal whether or not its speed could be judged;
    // most never report one, which the speed columns already say.
    let status = if device.problem_code == Some(NO_PROBLEM) {
        label(text, "status.normal")
    } else {
        not_reported(text)
    };
    match device.judgment {
        Some(judgment) if judgment.outcome == Outcome::Problem => {
            (label(text, "status.slow"), judgment_reason(judgment, text))
        }
        Some(judgment) if judgment.reason != Reason::LinkNotReported => {
            (status, judgment_reason(judgment, text))
        }
        _ => (status, String::new()),
    }
}

fn notices(report: &Report, text: Text) -> Vec<String> {
    let mut out = Vec::new();
    if report.summary.excluded_software > 0 {
        out.push(fill(
            &label(text, "excludedSoftware"),
            &[("count", report.summary.excluded_software.to_string())],
        ));
    }
    match report.links {
        LinkReadStatus::Partial => out.push(label(text, "linksPartial")),
        LinkReadStatus::Unavailable => out.push(label(text, "linksUnavailable")),
        LinkReadStatus::Complete => {}
    }
    out
}

fn summary_pairs(report: &Report, text: Text) -> Vec<(String, String)> {
    [
        ("counts.total", report.summary.total),
        ("counts.included", report.summary.included),
        ("counts.excludedSoftware", report.summary.excluded_software),
        ("counts.software", report.summary.software),
        ("counts.problems", report.summary.problems),
        ("counts.slow", report.summary.slow),
        ("counts.disabled", report.summary.disabled),
    ]
    .map(|(name, value)| (label(text, name), value.to_string()))
    .to_vec()
}

fn system_pairs(report: &Report, text: Text) -> Vec<(&'static str, Vec<(String, String)>)> {
    let system = &report.system;
    let board = vec![
        (
            label(text, "board.manufacturer"),
            optional(system.board.manufacturer.as_deref(), text),
        ),
        (
            label(text, "board.product"),
            optional(system.board.product.as_deref(), text),
        ),
        (
            label(text, "board.version"),
            optional(system.board.version.as_deref(), text),
        ),
    ];
    let bios = vec![
        (
            label(text, "bios.manufacturer"),
            optional(system.bios.manufacturer.as_deref(), text),
        ),
        (
            label(text, "bios.version"),
            optional(system.bios.version.as_deref(), text),
        ),
        (
            label(text, "bios.releaseDate"),
            optional(system.bios.release_date.as_deref(), text),
        ),
    ];
    let processor = vec![
        (
            label(text, "processor.name"),
            optional(system.processor.name.as_deref(), text),
        ),
        (
            label(text, "processor.manufacturer"),
            optional(system.processor.manufacturer.as_deref(), text),
        ),
        (
            label(text, "processor.socket"),
            optional(system.processor.socket.as_deref(), text),
        ),
        (
            label(text, "processor.cores"),
            count_value(system.processor.cores, text),
        ),
        (
            label(text, "processor.threads"),
            count_value(system.processor.threads, text),
        ),
        (
            label(text, "processor.baseClock"),
            mhz_value(system.processor.base_mhz, text),
        ),
        (
            label(text, "processor.maxClock"),
            mhz_value(system.processor.max_mhz, text),
        ),
    ];
    vec![("board", board), ("bios", bios), ("processor", processor)]
}

fn count_value(value: u32, text: Text) -> String {
    if value == 0 {
        not_reported(text)
    } else {
        value.to_string()
    }
}

fn mhz_value(value: u32, text: Text) -> String {
    if value == 0 {
        not_reported(text)
    } else {
        format!("{value} MHz")
    }
}

fn mts_value(value: u32, text: Text) -> String {
    if value == 0 {
        not_reported(text)
    } else {
        format!("{value} MT/s")
    }
}

fn memory_size(value: u64, text: Text) -> String {
    if value == 0 {
        not_reported(text)
    } else if value >= 1024 && value.is_multiple_of(1024) {
        format!("{} GB", value / 1024)
    } else {
        format!("{value} MB")
    }
}

fn memory_headers(text: Text) -> Vec<String> {
    [
        "memory.slot",
        "memory.bank",
        "memory.size",
        "memory.kind",
        "memory.formFactor",
        "memory.ratedSpeed",
        "memory.configuredSpeed",
        "memory.manufacturer",
        "memory.partNumber",
        "memory.note",
    ]
    .map(|name| label(text, name))
    .to_vec()
}

fn memory_row(module: &MemoryModuleReport, text: Text) -> Vec<String> {
    let note = module.speed_note.map_or_else(
        || not_reported(text),
        |note| memory_note_text(module, note, text),
    );
    vec![
        optional(module.slot.as_deref(), text),
        optional(module.bank.as_deref(), text),
        memory_size(module.size_mb, text),
        optional(module.kind.as_deref(), text),
        optional(module.form_factor.as_deref(), text),
        mts_value(module.rated_mts, text),
        mts_value(module.configured_mts, text),
        optional(module.manufacturer.as_deref(), text),
        optional(module.part_number.as_deref(), text),
        note,
    ]
}

fn device_headers(text: Text) -> Vec<String> {
    [
        "column.kind",
        "column.manufacturer",
        "column.model",
        "column.connection",
        "column.currentSpeed",
        "column.maximumSpeed",
        "column.status",
        "column.reason",
        "column.driverVersion",
        "column.driverDate",
        "column.driverProvider",
        "column.hardwareId",
    ]
    .map(|name| label(text, name))
    .to_vec()
}

fn device_row(device: &DeviceReport, text: Text) -> Vec<String> {
    let (status, reason) = status_reason(device, text);
    vec![
        kind_text(device.kind, text),
        optional(device.manufacturer.as_deref(), text),
        optional(device.model.as_deref(), text),
        bus_text(device.bus, text),
        optional_speed(device.current_speed, text),
        optional_speed(device.maximum_speed, text),
        status,
        reason,
        optional(device.driver_version.as_deref(), text),
        optional(device.driver_date.as_deref(), text),
        optional(device.driver_provider.as_deref(), text),
        optional(device.hardware_id.as_deref(), text),
    ]
}

// ---- CSV ---------------------------------------------------------------------

/// A UTF-8 CSV with a BOM. Metadata and system sections precede the device
/// table; every cell goes through `audit::report`'s formula guard and quoting.
pub fn csv(report: &Report, text: Text, options: &Options) -> String {
    let mut out = String::from("\u{feff}");
    let row = |out: &mut String, cells: &[String]| report::push_row(out, cells);
    row(
        &mut out,
        &[label(text, "createdAt"), created_text(report, options)],
    );
    row(
        &mut out,
        &[label(text, "readAt"), read_text(report, options)],
    );
    row(&mut out, &[label(text, "summary")]);
    for (name, value) in summary_pairs(report, text) {
        row(&mut out, &[name, value]);
    }
    for notice in notices(report, text) {
        row(&mut out, &[label(text, "notice"), notice]);
    }
    row(&mut out, &[label(text, "system")]);
    for (section, pairs) in system_pairs(report, text) {
        row(&mut out, &[label(text, &format!("{section}.heading"))]);
        for (name, value) in pairs {
            row(&mut out, &[name, value]);
        }
    }
    if let Some(vm) = report.system.virtual_machine {
        row(&mut out, &[label(text, "virtualMachine"), text(vm.key())]);
    }
    row(&mut out, &[label(text, "memory.heading")]);
    row(&mut out, &memory_headers(text));
    for module in &report.system.memory_modules {
        row(&mut out, &memory_row(module, text));
    }
    row(&mut out, &[label(text, "devices")]);
    row(&mut out, &device_headers(text));
    for device in &report.devices {
        row(&mut out, &device_row(device, text));
    }
    out
}

// ---- HTML --------------------------------------------------------------------

/// A self-contained printable HTML page with no scripts or external links.
pub fn html(report: &Report, text: Text, options: &Options) -> String {
    let mut out = String::from("<!doctype html>\n");
    let _ = write!(
        out,
        "<html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{}</style></head><body>\n<h1>{}</h1>\n<dl>",
        report::escape(&label(text, "lang")),
        report::escape(&label(text, "title")),
        report::STYLE,
        report::escape(&label(text, "title")),
    );
    report::term(
        &mut out,
        &label(text, "createdAt"),
        &created_text(report, options),
    );
    report::term(
        &mut out,
        &label(text, "readAt"),
        &read_text(report, options),
    );
    out.push_str("</dl>\n");
    for notice in notices(report, text) {
        let _ = writeln!(out, "<p class=\"notice\">{}</p>", report::escape(&notice));
    }
    let _ = writeln!(
        out,
        "<h2>{}</h2>\n<dl>",
        report::escape(&label(text, "summary"))
    );
    for (name, value) in summary_pairs(report, text) {
        report::term(&mut out, &name, &value);
    }
    out.push_str("</dl>\n");

    let _ = writeln!(out, "<h2>{}</h2>", report::escape(&label(text, "system")));
    for (section, pairs) in system_pairs(report, text) {
        let _ = writeln!(
            out,
            "<h3>{}</h3>\n<dl>",
            report::escape(&label(text, &format!("{section}.heading")))
        );
        for (name, value) in pairs {
            report::term(&mut out, &name, &value);
        }
        out.push_str("</dl>\n");
    }
    if let Some(vm) = report.system.virtual_machine {
        out.push_str("<dl>");
        report::term(&mut out, &label(text, "virtualMachine"), &text(vm.key()));
        out.push_str("</dl>\n");
    }
    let _ = writeln!(
        out,
        "<h3>{}</h3>",
        report::escape(&label(text, "memory.heading"))
    );
    let memory_rows: Vec<Vec<String>> = report
        .system
        .memory_modules
        .iter()
        .map(|module| memory_row(module, text))
        .collect();
    report::table(&mut out, &memory_headers(text), &memory_rows);

    let _ = writeln!(out, "<h2>{}</h2>", report::escape(&label(text, "devices")));
    let device_rows: Vec<Vec<String>> = report
        .devices
        .iter()
        .map(|device| device_row(device, text))
        .collect();
    report::table(&mut out, &device_headers(text), &device_rows);
    out.push_str("</body></html>\n");
    out
}

// ---- JSON --------------------------------------------------------------------

/// The save struct as JSON. It has no field for private names or IDs.
pub fn json(report: &Report) -> serde_json::Value {
    serde_json::to_value(report).unwrap_or(serde_json::Value::Null)
}

// ---- console text ------------------------------------------------------------

/// Console output: the lines above the table, the table for the caller to
/// align, and why each listed device is marked. Like the other formats it never
/// includes user-given names, serials or addresses.
pub struct Console {
    pub before: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub after: String,
}

pub fn console(report: &Report, text: Text, options: &Options) -> Console {
    let mut before = String::new();
    let _ = writeln!(
        before,
        "{}: {}",
        label(text, "createdAt"),
        created_text(report, options)
    );
    let _ = writeln!(
        before,
        "{}: {}",
        label(text, "readAt"),
        read_text(report, options)
    );
    for (name, value) in summary_pairs(report, text) {
        let _ = writeln!(before, "{name}: {value}");
    }
    for notice in notices(report, text) {
        let _ = writeln!(before, "{notice}");
    }
    if let Some(vm) = report.system.virtual_machine {
        let _ = writeln!(
            before,
            "{}: {}",
            label(text, "virtualMachine"),
            text(vm.key())
        );
    }
    let headers = [
        "column.kind",
        "column.manufacturer",
        "column.model",
        "column.connection",
        "column.currentSpeed",
        "column.maximumSpeed",
        "column.status",
    ]
    .map(|name| label(text, name))
    .to_vec();
    let mut rows = Vec::new();
    let mut after = String::new();
    for device in &report.devices {
        let (status, reason) = status_reason(device, text);
        let kind = kind_text(device.kind, text);
        // One line each, so the table stays readable.
        let line = |value: &str| value.split_whitespace().collect::<Vec<_>>().join(" ");
        let model = line(&optional(device.model.as_deref(), text));
        if !reason.is_empty() {
            let _ = writeln!(after, "[{status}] {kind}, {model}: {reason}");
        }
        rows.push(vec![
            kind,
            line(&optional(device.manufacturer.as_deref(), text)),
            model,
            bus_text(device.bus, text),
            optional_speed(device.current_speed, text),
            optional_speed(device.maximum_speed, text),
            status,
        ]);
    }
    Console {
        before,
        headers,
        rows,
        after,
    }
}

/// Writes a rendered report through the audit report's save rules: an
/// existing file is kept unless `overwrite` is set, and links are refused.
pub fn save(path: &std::path::Path, contents: &str, overwrite: bool) -> io::Result<()> {
    report::save(path, contents, overwrite)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::devices::inventory::build as inventory_build;
    use crate::devices::{Device, DeviceLink, DeviceList, PrivateText, UsbPairing};
    use crate::smbios::{MemoryModule, Smbios, System};

    fn console_text(report: &Report, text: Text, options: &Options) -> String {
        let console = console(report, text, options);
        let mut out = console.before;
        for row in std::iter::once(&console.headers).chain(&console.rows) {
            out.push_str(&row.join("  "));
            out.push('\n');
        }
        out + &console.after
    }

    fn sample_device(
        kind: DeviceKind,
        bus: DeviceBus,
        description: &str,
        problem_code: Option<u32>,
        software: bool,
    ) -> Device {
        Device {
            group: 0,
            kind,
            bus,
            display_name: Some(PrivateText::new("Hong의 이어폰".to_owned())),
            manufacturer: Some("Contoso".to_owned()),
            description: Some(description.to_owned()),
            hardware_id: Some("USB\\VID_045E&PID_0825".to_owned()),
            parent: Some(PrivateText::new(
                "USB\\VID_045E&PID_0825\\PARENTSERIAL".to_owned(),
            )),
            instance_id: PrivateText::new("USB\\VID_045E&PID_0825\\SERIAL1234".to_owned()),
            problem_code,
            software,
            driver: Some(DriverInfo {
                service: Some("example".to_owned()),
                version: Some("1.0".to_owned()),
                date: Some("2024-01-01".to_owned()),
                provider: Some("Contoso".to_owned()),
                inf: Some("example.inf".to_owned()),
            }),
            link: None,
        }
    }

    fn sample_inventory() -> Inventory {
        sample_inventory_with_vm(None)
    }

    fn sample_inventory_with_vm(virtual_machine: Option<VmKind>) -> Inventory {
        let mut bluetooth = sample_device(
            DeviceKind::Earbuds,
            DeviceBus::Bluetooth,
            "Contoso Earbuds",
            Some(0),
            false,
        );
        bluetooth.instance_id = PrivateText::new(
            "BTHENUM\\{0000110b-0000-1000-8000-00805f9b34fb}_VID&0001000f_PID&0000\\8&1&0&001122334455".to_owned(),
        );
        bluetooth.hardware_id = Some("BTHENUM\\DEV_001122334455".to_owned());
        let mut software = sample_device(
            DeviceKind::Other,
            DeviceBus::Other,
            "Hidden software",
            Some(0),
            true,
        );
        let mut disabled = sample_device(
            DeviceKind::Mouse,
            DeviceBus::Usb,
            "Disabled Mouse",
            Some(22),
            false,
        );
        bluetooth.group = 1;
        software.group = 2;
        disabled.group = 3;
        let mut slow = sample_device(
            DeviceKind::Storage,
            DeviceBus::Usb,
            "Slow Disk",
            Some(0),
            false,
        );
        slow.group = 4;
        slow.link = Some(DeviceLink {
            current: Some(LinkSpeed::Usb { mbps: 480 }),
            maximum: Some(LinkSpeed::Usb { mbps: 5_000 }),
            port_maximum: Some(LinkSpeed::Usb { mbps: 480 }),
            usb_pairing: Some(UsbPairing::Single),
        });
        let mut failing = sample_device(
            DeviceKind::Network,
            DeviceBus::Pcie,
            "Failing Network",
            Some(10),
            false,
        );
        failing.group = 5;
        failing.link = None;
        inventory_build(
            DeviceList {
                devices: vec![bluetooth, software, disabled, slow, failing],
                links: LinkReadStatus::Partial,
                ports: Default::default(),
            },
            Smbios {
                board: crate::smbios::Board {
                    manufacturer: "Contoso".to_owned(),
                    product: "Board <X>".to_owned(),
                    version: String::new(),
                },
                bios: crate::smbios::Bios {
                    manufacturer: "Contoso".to_owned(),
                    version: "1.2.3".to_owned(),
                    release_date: "2025-01-02".to_owned(),
                },
                system: System::default(),
                processor: crate::smbios::Processor {
                    name: "Example CPU".to_owned(),
                    cores: 8,
                    threads: 16,
                    base_mhz: 3000,
                    max_mhz: 4500,
                    ..Default::default()
                },
                memory_modules: vec![MemoryModule {
                    slot: "DIMM_A1".to_owned(),
                    bank: "P0".to_owned(),
                    size_mb: 16384,
                    kind: Some("DDR4".to_owned()),
                    rated_mts: 3200,
                    configured_mts: 2133,
                    manufacturer: "Contoso".to_owned(),
                    part_number: "PART-1".to_owned(),
                    form_factor: Some("DIMM".to_owned()),
                }],
                ..Smbios::default()
            },
            virtual_machine,
        )
    }

    fn identity(key: &str) -> String {
        key.to_owned()
    }

    fn forum_sample() -> Report {
        let devices = vec![
            device_with_model("=1+1"),
            device_with_model("+SUM(A1)"),
            device_with_model("-2"),
            device_with_model("@cmd"),
            device_with_model("\tTabbed"),
            device_with_model("<b>tag</b>"),
            device_with_model("comma, quote\" and\nnewline"),
        ];
        Report {
            created_at: 0,
            read_at: 0,
            summary: Summary {
                total: devices.len(),
                included: devices.len(),
                excluded_software: 0,
                software: 0,
                problems: 0,
                slow: 0,
                disabled: 0,
            },
            links: LinkReadStatus::Complete,
            system: SystemReport {
                board: BoardReport {
                    manufacturer: None,
                    product: None,
                    version: None,
                },
                bios: BiosReport {
                    manufacturer: None,
                    version: None,
                    release_date: None,
                },
                processor: ProcessorReport {
                    manufacturer: None,
                    name: None,
                    socket: None,
                    cores: 0,
                    threads: 0,
                    base_mhz: 0,
                    max_mhz: 0,
                },
                memory_modules: Vec::new(),
                virtual_machine: None,
            },
            devices,
        }
    }

    fn device_with_model(model: &str) -> DeviceReport {
        DeviceReport {
            kind: DeviceKind::Other,
            bus: DeviceBus::Usb,
            software: false,
            manufacturer: Some("Contoso".to_owned()),
            model: Some(model.to_owned()),
            current_speed: None,
            maximum_speed: None,
            port_maximum: None,
            problem_code: Some(0),
            problem: None,
            judgment: None,
            driver_version: Some("1.0".to_owned()),
            driver_date: Some("2024-01-01".to_owned()),
            driver_provider: Some("Contoso".to_owned()),
            hardware_id: Some("USB\\VID_045E&PID_0825".to_owned()),
        }
    }

    #[test]
    fn read_time_is_recorded_separately_from_creation_time_in_every_format() {
        let report = build_with_read_at(&sample_inventory(), false, 100, 50);
        assert_eq!(report.created_at, 100);
        assert_eq!(report.read_at, 50);
        let json = json(&report);
        assert_eq!(json["createdAt"], 100);
        assert_eq!(json["readAt"], 50);
        let options = Options {
            created_at: Some("created-label".to_owned()),
            read_at: Some("read-label".to_owned()),
        };
        for rendered in [
            csv(&report, &identity, &options),
            html(&report, &identity, &options),
            console_text(&report, &identity, &options),
        ] {
            assert!(rendered.contains("devicesReport.createdAt"));
            assert!(rendered.contains("created-label"));
            assert!(rendered.contains("devicesReport.readAt"));
            assert!(rendered.contains("read-label"));
        }
    }

    #[test]
    fn saved_rows_and_counts_use_physical_device_groups() {
        let mut primary = sample_device(
            DeviceKind::Mouse,
            DeviceBus::Usb,
            "USB Optical Mouse",
            Some(0),
            false,
        );
        primary.group = 7;
        primary.display_name = Some(PrivateText::new("Someone's Mouse".to_owned()));
        let mut interface = sample_device(
            DeviceKind::Keyboard,
            DeviceBus::Usb,
            "USB Keyboard Interface",
            Some(0),
            false,
        );
        interface.group = 7;
        interface.display_name = Some(PrivateText::new("Someone's Keyboard".to_owned()));
        interface.hardware_id = None;
        interface.driver = None;
        let inventory = inventory_build(
            DeviceList {
                devices: vec![interface, primary],
                links: LinkReadStatus::Complete,
                ports: Default::default(),
            },
            Smbios::default(),
            None,
        );
        let report = build(&inventory, false, 0);
        assert_eq!(inventory.counts.total, 2, "two devnodes were read");
        assert_eq!(report.summary.total, 1);
        assert_eq!(report.summary.included, 1);
        assert_eq!(report.devices.len(), 1);
        let row = &report.devices[0];
        assert_eq!(row.kind, DeviceKind::Mouse);
        assert_eq!(row.model.as_deref(), Some("USB Optical Mouse"));
        assert_eq!(row.driver_version.as_deref(), Some("1.0"));
    }

    #[test]
    fn virtual_machines_have_no_memory_speed_note_and_physical_pcs_keep_it() {
        let physical = build(&sample_inventory(), false, 0);
        let virtual_machine = build(&sample_inventory_with_vm(Some(VmKind::HyperV)), false, 0);
        assert_eq!(
            physical.system.memory_modules[0].speed_note,
            Some(MemorySpeedNote::BelowRated)
        );
        assert_eq!(virtual_machine.system.memory_modules[0].speed_note, None);
        let physical_formats = [
            csv(&physical, &identity, &Options::default()),
            html(&physical, &identity, &Options::default()),
            json(&physical).to_string(),
        ];
        for format in &physical_formats {
            assert!(format.contains("belowRated"));
        }
        assert!(physical_formats[0].contains("devices.memory.note.belowRated"));
        assert!(physical_formats[1].contains("devices.memory.note.belowRated"));
        let virtual_formats = [
            csv(&virtual_machine, &identity, &Options::default()),
            html(&virtual_machine, &identity, &Options::default()),
            json(&virtual_machine).to_string(),
        ];
        for format in &virtual_formats {
            assert!(!format.contains("belowRated"));
            assert!(
                format.contains("devicesReport.notReported")
                    || format.contains("\"speedNote\":null")
            );
        }
        assert_eq!(json(&virtual_machine)["system"]["virtualMachine"], "hyperV");
    }

    #[test]
    fn private_names_serials_and_bluetooth_addresses_stay_out_of_every_format() {
        let report = build(&sample_inventory(), false, 0);
        for format in [
            csv(&report, &identity, &Options::default()),
            html(&report, &identity, &Options::default()),
            json(&report).to_string(),
            console_text(&report, &identity, &Options::default()),
        ] {
            for hidden in [
                "Hong",
                "SERIAL1234",
                "PARENTSERIAL",
                "001122334455",
                "display_name",
                "instanceId",
            ] {
                assert!(!format.contains(hidden), "leaked {hidden}");
            }
        }
        // The Bluetooth device keeps its kind and bus-reported model, and
        // leaves out the manufacturer, driver, hardware ID and speeds.
        let json = json(&report);
        let bluetooth = json["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|device| device["kind"] == "earbuds")
            .unwrap();
        assert_eq!(bluetooth["model"], "Contoso Earbuds");
        assert!(bluetooth["manufacturer"].is_null());
        assert!(bluetooth["hardwareId"].is_null());
        assert!(bluetooth["driverVersion"].is_null());
        assert!(bluetooth["currentSpeed"].is_null());
        for format in [
            csv(&report, &identity, &Options::default()),
            html(&report, &identity, &Options::default()),
            console_text(&report, &identity, &Options::default()),
        ] {
            assert!(format.contains("Contoso Earbuds"));
            assert!(!format.contains("Hong"));
        }
    }

    #[test]
    fn software_is_excluded_by_default_and_included_on_request() {
        let inventory = sample_inventory();
        let default = build(&inventory, false, 0);
        assert_eq!(default.summary.excluded_software, 1);
        assert_eq!(default.summary.included, 4);
        let all = build(&inventory, true, 0);
        assert_eq!(all.summary.excluded_software, 0);
        assert_eq!(all.summary.included, 5);
        let default_text = console_text(&default, &identity, &Options::default());
        assert!(!default_text.contains("Hidden software"));
        let all_text = console_text(&all, &identity, &Options::default());
        assert!(all_text.contains("Hidden software"));
        let page = html(&default, &identity, &Options::default());
        assert!(page.contains("devicesReport.excludedSoftware"));
        let sheet = csv(&default, &identity, &Options::default());
        assert!(sheet.contains("devicesReport.excludedSoftware"));
    }

    #[test]
    fn counts_ordering_partial_links_virtual_machine_and_problems_are_recorded() {
        let report = build(&sample_inventory(), false, 0);
        assert_eq!(report.summary.total, 5);
        assert_eq!(report.summary.problems, 1);
        assert_eq!(report.summary.slow, 1);
        assert_eq!(report.summary.disabled, 1);
        assert_eq!(report.devices[0].kind, DeviceKind::Network);
        assert_eq!(report.devices[1].kind, DeviceKind::Storage);
        let page = html(&report, &identity, &Options::default());
        assert!(page.contains("devicesReport.linksPartial"));
        assert!(page.contains("devicesReport.excludedSoftware"));
        let sheet = csv(&report, &identity, &Options::default());
        assert!(sheet.contains("devicesReport.linksPartial"));
        let rows = console_text(&report, &identity, &Options::default());
        assert!(rows.contains("devicesReport.linksPartial"));
        let disabled = report
            .devices
            .iter()
            .find(|device| device.kind == DeviceKind::Mouse)
            .unwrap();
        let (status, _) = status_reason(disabled, &identity);
        assert!(status.contains("devicesReport.status.disabled"));
        let slow = report
            .devices
            .iter()
            .find(|device| device.kind == DeviceKind::Storage)
            .unwrap();
        assert_eq!(slow.judgment.unwrap().outcome, Outcome::Problem);
    }

    #[test]
    fn empty_smbios_renders_not_reported_in_every_format() {
        let report = forum_sample();
        let page = html(&report, &identity, &Options::default());
        let sheet = csv(&report, &identity, &Options::default());
        assert!(page.contains("devicesReport.notReported"));
        assert!(sheet.contains("devicesReport.notReported"));
        let rows = console_text(&report, &identity, &Options::default());
        assert!(rows.contains("devicesReport.notReported"));
    }

    #[test]
    fn formulas_html_and_delimiters_are_escaped() {
        let report = forum_sample();
        let sheet = csv(&report, &identity, &Options::default());
        assert!(sheet.starts_with('\u{feff}'));
        for guarded in [
            "\"'=1+1\"",
            "\"'+SUM(A1)\"",
            "\"'-2\"",
            "\"'@cmd\"",
            "\"'\tTabbed\"",
            "\"<b>tag</b>\"",
            "\"comma, quote\"\" and\nnewline\"",
        ] {
            assert!(sheet.contains(guarded), "missing {guarded:?}");
        }
        let page = html(&report, &identity, &Options::default());
        assert!(page.contains("&lt;b&gt;tag&lt;/b&gt;"));
        assert!(!page.contains("<b>tag</b>"));
        assert!(!page.contains("<script"));
        assert!(!page.contains("http://") && !page.contains("https://"));
        assert!(page.contains("@media print"));
    }

    #[test]
    fn saved_files_follow_the_audit_save_rules() {
        let directory =
            std::env::temp_dir().join(format!("goodgood-device-report-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("devices.html");
        save(&path, "first", false).unwrap();
        let error = save(&path, "second", false).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        save(&path, "third", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "third");
        fs::remove_dir_all(&directory).unwrap();
        assert!(!Path::new("devices.html").exists());
    }

    #[test]
    fn every_key_every_format_uses_exists_in_all_seven_languages() {
        let inventory = sample_inventory();
        let report = build(&inventory, true, 0);
        let used = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let record = |key: &str| {
            used.borrow_mut().insert(key.to_owned());
            key.to_owned()
        };
        for format in [
            csv(&report, &record, &Options::default()),
            html(&report, &record, &Options::default()),
            console_text(&report, &record, &Options::default()),
        ] {
            assert!(!format.is_empty());
        }
        // Cover every kind, bus, reason and memory note.
        let all_kinds = [
            DeviceKind::Motherboard,
            DeviceKind::Processor,
            DeviceKind::Firmware,
            DeviceKind::Memory,
            DeviceKind::Storage,
            DeviceKind::Graphics,
            DeviceKind::Monitor,
            DeviceKind::Mouse,
            DeviceKind::Keyboard,
            DeviceKind::Gamepad,
            DeviceKind::Receiver,
            DeviceKind::Pen,
            DeviceKind::Microphone,
            DeviceKind::Speaker,
            DeviceKind::Headphones,
            DeviceKind::Earbuds,
            DeviceKind::SoundCard,
            DeviceKind::Camera,
            DeviceKind::Network,
            DeviceKind::BluetoothRadio,
            DeviceKind::Phone,
            DeviceKind::Printer,
            DeviceKind::Hub,
            DeviceKind::Controller,
            DeviceKind::Other,
            DeviceKind::Unknown,
        ];
        let all_buses = [
            DeviceBus::System,
            DeviceBus::Memory,
            DeviceBus::Usb,
            DeviceBus::Pcie,
            DeviceBus::Storage,
            DeviceBus::Bluetooth,
            DeviceBus::Display,
            DeviceBus::Audio,
            DeviceBus::Network,
            DeviceBus::Other,
        ];
        let all_reasons = [
            super::super::judge::Reason::PcieSlowerLink,
            super::super::judge::Reason::IdleLinkGeneration,
            super::super::judge::Reason::IntegratedGraphics,
            super::super::judge::Reason::WifiSingleLane,
            super::super::judge::Reason::UsbSplitHubUnconfirmed,
            super::super::judge::Reason::UsbPortLimit,
            super::super::judge::Reason::UsbCauseUnknown,
            super::super::judge::Reason::LinkNotReported,
            super::super::judge::Reason::LinkIncomplete,
            super::super::judge::Reason::VirtualMachine,
            super::super::judge::Reason::InsufficientEvidence,
        ];
        let mut devices = Vec::new();
        for (index, kind) in all_kinds.into_iter().enumerate() {
            let bus = all_buses[index % all_buses.len()];
            let mut device = device_with_model("Model");
            device.kind = kind;
            device.bus = bus;
            if index % 3 == 0 {
                let reason = all_reasons[index % all_reasons.len()];
                device.judgment = Some(Judgment {
                    outcome: Outcome::NotJudged,
                    reason,
                });
            }
            devices.push(device);
        }
        for (index, reason) in all_reasons.into_iter().enumerate() {
            let mut device = device_with_model("Model");
            device.judgment = Some(Judgment {
                outcome: if index % 2 == 0 {
                    Outcome::Problem
                } else {
                    Outcome::Note
                },
                reason,
            });
            device.current_speed = Some(LinkSpeed::Usb { mbps: 10_000 });
            device.maximum_speed = Some(LinkSpeed::Usb { mbps: 1 });
            devices.push(device);
        }
        for code in (1..=60).filter(|code| crate::device_problems::describe(*code).is_some()) {
            let mut device = device_with_model("Model");
            device.problem_code = Some(code);
            device.problem = Some(ProblemReport {
                code,
                is_error: crate::device_problems::is_error(code),
                is_disabled: crate::device_problems::is_disabled(code),
            });
            devices.push(device);
        }
        let mut unknown = device_with_model("Model");
        unknown.problem_code = Some(999);
        unknown.problem = Some(ProblemReport {
            code: 999,
            is_error: true,
            is_disabled: false,
        });
        devices.push(unknown);
        let module = MemoryModuleReport {
            slot: Some("DIMM".to_owned()),
            bank: Some("BANK".to_owned()),
            size_mb: 16384,
            kind: Some("DDR4".to_owned()),
            form_factor: Some("DIMM".to_owned()),
            rated_mts: 3200,
            configured_mts: 2133,
            manufacturer: Some("Contoso".to_owned()),
            part_number: Some("PART".to_owned()),
            speed_note: Some(MemorySpeedNote::BelowRated),
        };
        let mut base_module = module.clone();
        base_module.kind = Some("DDR4".to_owned());
        base_module.rated_mts = 2133;
        base_module.configured_mts = 2133;
        base_module.speed_note = Some(MemorySpeedNote::BaseSpeed);
        let report = Report {
            created_at: 0,
            read_at: 0,
            summary: Summary {
                total: devices.len(),
                included: devices.len(),
                excluded_software: 2,
                software: 2,
                problems: 3,
                slow: 2,
                disabled: 1,
            },
            links: LinkReadStatus::Partial,
            system: SystemReport {
                board: BoardReport {
                    manufacturer: Some("Contoso".to_owned()),
                    product: Some("Board".to_owned()),
                    version: Some("1".to_owned()),
                },
                bios: BiosReport {
                    manufacturer: Some("Contoso".to_owned()),
                    version: Some("1".to_owned()),
                    release_date: Some("2025-01-01".to_owned()),
                },
                processor: ProcessorReport {
                    manufacturer: Some("Contoso".to_owned()),
                    name: Some("CPU".to_owned()),
                    socket: Some("AM5".to_owned()),
                    cores: 8,
                    threads: 16,
                    base_mhz: 3000,
                    max_mhz: 4500,
                },
                memory_modules: vec![module, base_module],
                virtual_machine: Some(VmKind::HyperV),
            },
            devices,
        };
        let _ = csv(&report, &record, &Options::default());
        let _ = html(&report, &record, &Options::default());
        let _ = console_text(&report, &record, &Options::default());
        let keys = used.into_inner();
        for locale in [
            "ko-KR", "en-US", "es-ES", "de-DE", "ja-JP", "fr-FR", "ru-RU",
        ] {
            let devices_catalog = locale_json(locale, "devices.json");
            let report_catalog = locale_json(locale, "devicesReport.json");
            for key in &keys {
                let catalog = if key.starts_with("devicesReport.") {
                    &report_catalog
                } else {
                    &devices_catalog
                };
                let found = key
                    .split('.')
                    .skip(1)
                    .try_fold(catalog, |value, part| value.get(part))
                    .and_then(|value| value.as_str())
                    .unwrap_or_else(|| panic!("{locale} is missing {key}"));
                assert!(!found.is_empty(), "{locale}: {key} is empty");
            }
        }
    }

    #[test]
    fn performance_identities_stay_out_of_saved_reports_and_console() {
        let plain = sample_inventory();
        let report = build(&plain, true, 123);
        let mut identified = sample_inventory();
        for listed in &mut identified.devices {
            listed.performance = crate::devices::PerformanceIdentity {
                disk_number: Some(7),
                adapter_luid: Some("7001".to_owned()),
                interface_id: Some("2".to_owned()),
            };
        }
        let with_ids = build(&identified, true, 123);
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::to_value(&with_ids).unwrap()
        );
        assert_eq!(
            csv(&report, &identity, &Options::default()),
            csv(&with_ids, &identity, &Options::default())
        );
        assert_eq!(
            html(&report, &identity, &Options::default()),
            html(&with_ids, &identity, &Options::default())
        );
        assert_eq!(
            console_text(&report, &identity, &Options::default()),
            console_text(&with_ids, &identity, &Options::default())
        );
        let text = serde_json::to_string(&with_ids).unwrap();
        for hidden in ["performance", "diskNumber", "adapterLuid", "interfaceId"] {
            assert!(!text.contains(hidden), "report leaked {hidden}");
        }
    }

    fn locale_json(locale: &str, file: &str) -> serde_json::Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../locales")
            .join(locale)
            .join(file);
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }
}
