//! The devices page: grouped device rows, filters, summary counts, copy text
//! and the lifecycle of the device read and change subscription.
//!
//! Device display names and instance IDs arrive in `DeviceView` values for the
//! screen only. They stay out of copied lists and copied hardware IDs, and
//! nothing here stores a device in preferences or writes one to a log.
use super::*;
use crate::commands::devices::{
    DeviceEntry, DeviceListView, JudgmentView, ProblemView, SystemView,
};
use goodgood_core::devices::LinkReadStatus;
use goodgood_core::devices::inventory::Counts;
use goodgood_core::devices::judge::Outcome;
use goodgood_core::devices::{DeviceBus, DeviceCategory, DeviceLink, LinkSpeed};

/// The preference that shows the page; on until turned off.
pub(super) const DEVICES_PREFERENCE: &str = "devices.page";
/// Category order for labels, filters and sorting.
pub(super) const CATEGORIES: [&str; 10] = [
    "system",
    "memory",
    "storage",
    "graphics",
    "usb",
    "network",
    "audio",
    "input",
    "bluetooth",
    "other",
];
/// Connection order for labels, filters and sorting.
pub(super) const BUSES: [&str; 10] = [
    "system",
    "memory",
    "usb",
    "pcie",
    "storage",
    "bluetooth",
    "display",
    "audio",
    "network",
    "other",
];
/// Device statuses as the page names them.
pub(super) const STATUSES: [&str; 5] = ["problem", "disabled", "slow", "normal", "unknown"];
/// Choices of the status filter; "slow" is a link condition, not a status.
pub(super) const STATUS_FILTERS: [&str; 6] =
    ["all", "problem", "slow", "disabled", "normal", "unknown"];

const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// A device's status as the table and details show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceStatus {
    Problem,
    Disabled,
    Slow,
    Normal,
    Unknown,
}

impl DeviceStatus {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Problem => "problem",
            Self::Disabled => "disabled",
            Self::Slow => "slow",
            Self::Normal => "normal",
            Self::Unknown => "unknown",
        }
    }
}

pub(super) fn category_key(category: DeviceCategory) -> &'static str {
    match category {
        DeviceCategory::System => "system",
        DeviceCategory::Memory => "memory",
        DeviceCategory::Storage => "storage",
        DeviceCategory::Graphics => "graphics",
        DeviceCategory::Usb => "usb",
        DeviceCategory::Network => "network",
        DeviceCategory::Audio => "audio",
        DeviceCategory::Input => "input",
        DeviceCategory::Bluetooth => "bluetooth",
        DeviceCategory::Other => "other",
    }
}

pub(super) fn category_rank(category: DeviceCategory) -> usize {
    CATEGORIES
        .iter()
        .position(|key| *key == category_key(category))
        .unwrap_or(CATEGORIES.len())
}

pub(super) fn bus_key(bus: DeviceBus) -> &'static str {
    match bus {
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
    }
}

pub(super) fn bus_rank(bus: DeviceBus) -> usize {
    BUSES
        .iter()
        .position(|key| *key == bus_key(bus))
        .unwrap_or(BUSES.len())
}

fn status_rank(status: DeviceStatus) -> usize {
    match status {
        DeviceStatus::Problem => 0,
        DeviceStatus::Disabled => 1,
        DeviceStatus::Slow => 2,
        DeviceStatus::Normal => 3,
        DeviceStatus::Unknown => 4,
    }
}

/// The icon and colour of a status; the icon shape differs for every status so
/// colour is never the only distinction.
pub(super) fn status_look(status: &str, p: &Palette) -> (&'static str, Hsla) {
    match status {
        "problem" => ("WarningIcon", p.danger),
        "disabled" => ("ResultSkippedIcon", p.muted),
        "slow" => ("TimerIcon", p.caution),
        "normal" => ("ResultGoodIcon", p.good),
        _ => ("ResultUnreadIcon", p.muted),
    }
}

pub(super) fn category_icon(category: &str) -> &'static str {
    match category {
        "system" => "CpuIcon",
        "memory" => "MemoryIcon",
        "storage" => "DiskIcon",
        "graphics" => "GpuIcon",
        "usb" => "UsbIcon",
        "network" => "NetworkIcon",
        "audio" => "PulseIcon",
        "input" => "KeyboardIcon",
        "bluetooth" => "BluetoothIcon",
        _ => "ComponentsIcon",
    }
}

fn nonempty(text: Option<&String>) -> Option<&str> {
    text.map(String::as_str)
        .filter(|value| !value.trim().is_empty())
}

/// The devnode that names a physical device best: a hardware node with a
/// friendly name, then a hardware description, then a software node. Ties
/// keep the earlier devnode.
fn representative_index(members: &[DeviceEntry]) -> usize {
    let score = |member: &DeviceEntry| {
        let device = &member.device;
        let display = device
            .display_name
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty());
        let description = nonempty(device.description.as_ref()).is_some();
        let hardware = device.hardware_id.is_some();
        (i32::from(!device.software) << 3)
            + (i32::from(display) << 2)
            + (i32::from(description) << 1)
            + i32::from(hardware)
    };
    members
        .iter()
        .enumerate()
        .max_by_key(|(index, member)| (score(member), std::cmp::Reverse(*index)))
        .map_or(0, |(index, _)| index)
}

/// A row key that stays with the device when others come and go; the group
/// number is only its place in one read. Instance IDs can hold a serial number,
/// so the key is a digest that means nothing outside this run.
fn group_key(members: &[DeviceEntry]) -> String {
    use std::hash::{BuildHasher, RandomState};
    static RUN: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
    let first = members
        .iter()
        .map(|member| member.device.instance_id.to_ascii_lowercase())
        .min()
        .unwrap_or_default();
    format!(
        "device:{:016x}",
        RUN.get_or_init(RandomState::new).hash_one(first)
    )
}

/// The best name a group's devnodes offer: the chosen node's display name,
/// otherwise its description, otherwise its public hardware ID.
fn representative_name(members: &[DeviceEntry], primary: usize) -> Option<String> {
    let device = &members.get(primary)?.device;
    device
        .display_name
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            device
                .description
                .clone()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            device
                .hardware_id
                .clone()
                .filter(|value| !value.trim().is_empty())
        })
}

fn group_bus(members: &[DeviceEntry]) -> DeviceBus {
    members
        .iter()
        .map(|member| member.device.bus)
        .find(|bus| *bus != DeviceBus::Other)
        .unwrap_or(DeviceBus::Other)
}

fn link_score(link: &DeviceLink) -> u8 {
    u8::from(link.current.is_some()) + u8::from(link.maximum.is_some())
}

fn group_link(members: &[DeviceEntry]) -> Option<DeviceLink> {
    members
        .iter()
        .filter_map(|member| member.device.link)
        .max_by_key(link_score)
}

fn outcome_severity(outcome: Outcome) -> u8 {
    match outcome {
        Outcome::Problem => 2,
        Outcome::Note => 1,
        Outcome::NotJudged => 0,
    }
}

/// The worst judgment a group's members carry, keeping the first on a tie.
fn group_judgment(members: &[DeviceEntry]) -> Option<JudgmentView> {
    let mut worst: Option<&JudgmentView> = None;
    for judgment in members.iter().filter_map(|member| member.judgment.as_ref()) {
        let replace = worst.is_none_or(|current| {
            outcome_severity(judgment.outcome) > outcome_severity(current.outcome)
        });
        if replace {
            worst = Some(judgment);
        }
    }
    worst.cloned()
}

/// How a reported speed reads; a missing report says so and is never inferred.
pub(super) fn link_speed_text(speed: Option<LinkSpeed>) -> String {
    let Some(speed) = speed else {
        return label("devicesPage.link.notReported");
    };
    match speed {
        LinkSpeed::Pcie { generation, lanes } => {
            tr!(
                "devicesPage.link.pcie",
                generation = generation,
                lanes = lanes
            )
        }
        LinkSpeed::Usb { mbps } => {
            if mbps >= 10_000 {
                label("devicesPage.link.usbAtLeast10")
            } else if mbps >= 1_000 && mbps % 1_000 == 0 {
                tr!("devicesPage.link.gbps", speed = mbps / 1_000)
            } else {
                tr!("devicesPage.link.mbps", speed = mbps)
            }
        }
    }
}

/// Reads one speed from a row's serialized link value.
pub(super) fn parse_link_speed(value: &Value) -> Option<LinkSpeed> {
    serde_json::from_value::<Option<LinkSpeed>>(value.clone())
        .ok()
        .flatten()
}

/// One physical device: its devnodes grouped by `Device.group`.
#[derive(Clone, Debug)]
pub(super) struct DeviceGroup {
    pub key: String,
    pub group: u32,
    pub members: Vec<DeviceEntry>,
    pub representative: usize,
    pub category: DeviceCategory,
    pub bus: DeviceBus,
    pub name: String,
    pub description: Option<String>,
    pub manufacturer: Option<String>,
    pub hardware_id: Option<String>,
    pub problems: Vec<ProblemView>,
    pub disabled_problem: Option<ProblemView>,
    pub problem: bool,
    pub disabled: bool,
    pub slow: bool,
    pub judgment: Option<JudgmentView>,
    pub software: bool,
    pub hidden_by_default: bool,
    pub status: DeviceStatus,
    pub link: Option<DeviceLink>,
}

impl DeviceGroup {
    fn build(group: u32, members: Vec<DeviceEntry>) -> Self {
        let representative = representative_index(&members);
        let primary = &members[representative].device;
        let mut problems = Vec::new();
        let mut disabled_problem = None;
        for problem in members.iter().filter_map(|member| member.problem.as_ref()) {
            if problem.is_error {
                if !problems
                    .iter()
                    .any(|known: &ProblemView| known.code == problem.code)
                {
                    problems.push(problem.clone());
                }
            } else if problem.is_disabled && disabled_problem.is_none() {
                disabled_problem = Some(problem.clone());
            }
        }
        let problem = !problems.is_empty();
        let disabled = !problem && disabled_problem.is_some();
        let judgment = group_judgment(&members);
        let slow = judgment
            .as_ref()
            .is_some_and(|judgment| judgment.outcome == Outcome::Problem);
        let status = if problem {
            DeviceStatus::Problem
        } else if disabled {
            DeviceStatus::Disabled
        } else if slow {
            DeviceStatus::Slow
        } else if members
            .iter()
            .any(|member| member.device.problem_code == Some(0))
        {
            DeviceStatus::Normal
        } else {
            DeviceStatus::Unknown
        };
        let first_description = members
            .iter()
            .find_map(|member| member.device.description.clone())
            .filter(|value| !value.trim().is_empty());
        let first_manufacturer = members
            .iter()
            .find_map(|member| member.device.manufacturer.clone())
            .filter(|value| !value.trim().is_empty());
        let first_hardware_id = members
            .iter()
            .find_map(|member| member.device.hardware_id.clone());
        let description = primary
            .description
            .clone()
            .filter(|value| !value.trim().is_empty())
            .or(first_description);
        let manufacturer = primary
            .manufacturer
            .clone()
            .filter(|value| !value.trim().is_empty())
            .or(first_manufacturer);
        let hardware_id = primary.hardware_id.clone().or(first_hardware_id);
        Self {
            key: group_key(&members),
            group,
            name: representative_name(&members, representative)
                .unwrap_or_else(|| label("devicesPage.unnamed")),
            representative,
            category: primary.kind.category(),
            bus: group_bus(&members),
            description,
            manufacturer,
            hardware_id,
            problems,
            disabled_problem,
            problem,
            disabled,
            slow,
            judgment,
            software: members.iter().all(|member| member.device.software),
            hidden_by_default: members.iter().all(|member| member.hidden_by_default),
            status,
            link: group_link(&members),
            members,
        }
    }

    /// The row the shared table pipeline filters, sorts and shows.
    fn row(&self) -> Value {
        let speed_rank = |speed: Option<LinkSpeed>| match speed {
            Some(LinkSpeed::Usb { mbps }) if mbps > 0 => json!(mbps as f64),
            Some(LinkSpeed::Pcie { generation, lanes }) if generation > 0 && lanes > 0 => {
                json!(f64::from(generation) * 1_000. + f64::from(lanes))
            }
            _ => Value::Null,
        };
        json!({
            "key": self.key,
            "name": self.name,
            "kind": category_rank(self.category),
            "kindKey": category_key(self.category),
            "bus": bus_rank(self.bus),
            "busKey": bus_key(self.bus),
            "current": speed_rank(self.link.and_then(|link| link.current)),
            "maximum": speed_rank(self.link.and_then(|link| link.maximum)),
            "link": self.link,
            "status": status_rank(self.status),
            "statusKey": self.status.key(),
            "problemCode": self.problems.first().map(|problem| problem.code),
            "problem": self.problem,
            "slow": self.slow,
            "software": self.software,
            "hiddenByDefault": self.hidden_by_default,
            "description": self.description,
            "manufacturer": self.manufacturer,
            "hardwareId": self.hardware_id,
        })
    }
}

/// Groups the listed devnodes by physical device, keeping the input order of
/// the groups and their devnodes.
pub(super) fn group_devices(devices: &[DeviceEntry]) -> Vec<DeviceGroup> {
    let mut grouped: Vec<(u32, Vec<DeviceEntry>)> = Vec::new();
    for device in devices {
        if let Some((_, members)) = grouped
            .iter_mut()
            .find(|(group, _)| *group == device.device.group)
        {
            members.push(device.clone());
        } else {
            grouped.push((device.device.group, vec![device.clone()]));
        }
    }
    grouped
        .into_iter()
        .map(|(group, members)| DeviceGroup::build(group, members))
        .collect()
}

/// The hardware ID copied from a device: the public manufacturer and product
/// number only, never the instance ID or display name.
pub(super) fn hardware_id_copy(group: &DeviceGroup) -> Option<String> {
    group.hardware_id.clone().filter(|value| !value.is_empty())
}

fn copy_cells(group: &DeviceGroup) -> [String; 3] {
    [
        group.description.clone().unwrap_or_default(),
        group.manufacturer.clone().unwrap_or_default(),
        group.hardware_id.clone().unwrap_or_default(),
    ]
}

/// One copied row of the device list: driver description, manufacturer and
/// public hardware ID only.
pub(super) fn device_copy_row(group: &DeviceGroup) -> String {
    copy_cells(group)
        .into_iter()
        .map(tables::spreadsheet_cell)
        .collect::<Vec<_>>()
        .join("\t")
}

/// The whole shown device list as copied text, with the public headers.
pub(super) fn device_copy_text(groups: &[&DeviceGroup]) -> String {
    let header = [
        label("devicesPage.copy.description"),
        label("devicesPage.copy.manufacturer"),
        label("devicesPage.copy.hardwareId"),
    ]
    .into_iter()
    .map(tables::spreadsheet_cell)
    .collect::<Vec<_>>()
    .join("\t");
    std::iter::once(header)
        .chain(groups.iter().map(|group| device_copy_row(group)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn problem_code_text(code: u32) -> String {
    tr!("devicesPage.status.problemCode", code = code)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// What the devices page keeps in memory: the grouped read, its read state and
/// the page's own view filters (not saved in preferences). Counts, judgments,
/// link read state and system information come from the shared inventory.
pub(super) struct DeviceState {
    pub entries: Vec<DeviceEntry>,
    pub groups: Vec<DeviceGroup>,
    pub counts: Counts,
    pub links: LinkReadStatus,
    pub system: SystemView,
    pub loaded: bool,
    pub failed: bool,
    pub unresponsive: bool,
    pub read_started: Option<Instant>,
    pub read_at: Option<i64>,
    pub show_software: bool,
    pub kind: String,
    pub bus: String,
    pub status: String,
    pub watch_active: bool,
    pub visible: Option<bool>,
    pub active_epoch: Option<goodgood_core::standby::Epoch>,
    pub seen_standby: bool,
    pending_change: bool,
}

impl Default for DeviceState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            groups: Vec::new(),
            counts: Counts::default(),
            links: LinkReadStatus::Complete,
            system: SystemView::default(),
            loaded: false,
            failed: false,
            unresponsive: false,
            read_started: None,
            read_at: None,
            show_software: false,
            kind: "all".into(),
            bus: "all".into(),
            status: "all".into(),
            watch_active: false,
            visible: None,
            active_epoch: None,
            seen_standby: false,
            pending_change: false,
        }
    }
}

impl DeviceState {
    pub(super) fn install(&mut self, view: DeviceListView) {
        self.groups = group_devices(&view.devices);
        self.entries = view.devices;
        self.counts = view.counts;
        self.links = view.links;
        self.system = view.system;
        self.loaded = true;
        self.failed = false;
        self.unresponsive = false;
        self.read_started = None;
        self.read_at = Some(now_ms());
    }

    /// The read data in the form the host's save command receives it.
    pub(super) fn view(&self) -> DeviceListView {
        DeviceListView {
            devices: self.entries.clone(),
            counts: self.counts,
            links: self.links,
            system: self.system.clone(),
        }
    }

    pub(super) fn group(&self, key: &str) -> Option<&DeviceGroup> {
        self.groups.iter().find(|group| group.key == key)
    }

    pub(super) fn row_values(&self) -> Vec<Value> {
        self.groups.iter().map(DeviceGroup::row).collect()
    }

    pub(super) fn filters(&self) -> Vec<(&'static str, String)> {
        let mut filters = Vec::new();
        if self.kind != "all" {
            filters.push(("kind", self.kind.clone()));
        }
        if self.bus != "all" {
            filters.push(("bus", self.bus.clone()));
        }
        if self.status != "all" {
            filters.push(("status", self.status.clone()));
        }
        filters.push((
            "software",
            if self.show_software { "show" } else { "hide" }.into(),
        ));
        filters
    }

    /// Software devices hidden by the default view, from the shared inventory.
    pub(super) fn hidden_software(&self) -> usize {
        if self.show_software {
            0
        } else {
            self.counts.software
        }
    }

    pub(super) fn device_count(&self) -> usize {
        self.counts.total.saturating_sub(self.hidden_software())
    }

    pub(super) fn problem_count(&self) -> usize {
        self.counts.problems
    }

    pub(super) fn slow_count(&self) -> usize {
        self.counts.slow
    }

    pub(super) fn devnode_count(&self) -> usize {
        self.counts.total
    }

    pub(super) fn links_partial(&self) -> bool {
        self.links == LinkReadStatus::Partial
    }

    /// Applies the device filters to one row in the shared list pipeline.
    pub(super) fn filter_matches(row: &Value, column: &str, choice: &str) -> bool {
        match column {
            "kind" => text(row, "kindKey") == choice,
            "bus" => text(row, "busKey") == choice,
            "status" => match choice {
                "problem" => boolean(row, "problem"),
                "slow" => boolean(row, "slow"),
                "disabled" => text(row, "statusKey") == "disabled",
                "normal" => text(row, "statusKey") == "normal",
                "unknown" => text(row, "statusKey") == "unknown",
                _ => true,
            },
            "software" => choice == "show" || !boolean(row, "hiddenByDefault"),
            _ => true,
        }
    }
}

/// One section of the "This computer" summary, ready for the details pane.
pub(super) struct SummarySection {
    pub title_key: &'static str,
    pub fields: Vec<(&'static str, Option<String>)>,
}

fn text_value(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn count_value(value: u32) -> Option<String> {
    (value > 0).then(|| theme::count(f64::from(value)))
}

fn mhz_value(value: u32) -> Option<String> {
    (value > 0).then(|| format!("{value} MHz"))
}

/// Board, BIOS and processor rows of the "This computer" summary. Missing
/// values stay `None` so the pane shows the not-reported wording.
pub(super) fn system_summary(system: &SystemView) -> Vec<SummarySection> {
    let board = &system.board;
    let bios = &system.bios;
    let processor = &system.processor;
    vec![
        SummarySection {
            title_key: "devicesReport.board.heading",
            fields: vec![
                (
                    "devicesReport.board.manufacturer",
                    text_value(&board.manufacturer),
                ),
                ("devicesReport.board.product", text_value(&board.product)),
                ("devicesReport.board.version", text_value(&board.version)),
            ],
        },
        SummarySection {
            title_key: "devicesReport.bios.heading",
            fields: vec![
                (
                    "devicesReport.bios.manufacturer",
                    text_value(&bios.manufacturer),
                ),
                ("devicesReport.bios.version", text_value(&bios.version)),
                (
                    "devicesReport.bios.releaseDate",
                    text_value(&bios.release_date),
                ),
            ],
        },
        SummarySection {
            title_key: "devicesReport.processor.heading",
            fields: vec![
                ("devicesReport.processor.name", text_value(&processor.name)),
                (
                    "devicesReport.processor.manufacturer",
                    text_value(&processor.manufacturer),
                ),
                (
                    "devicesReport.processor.socket",
                    text_value(&processor.socket),
                ),
                (
                    "devicesReport.processor.cores",
                    count_value(processor.cores),
                ),
                (
                    "devicesReport.processor.threads",
                    count_value(processor.threads),
                ),
                (
                    "devicesReport.processor.baseClock",
                    mhz_value(processor.base_mhz),
                ),
                (
                    "devicesReport.processor.maxClock",
                    mhz_value(processor.max_mhz),
                ),
            ],
        },
    ]
}

/// What the page's controls ask for.
#[derive(Clone, Debug)]
pub(super) enum DevicesAction {
    Refresh,
    Filter(DeviceFilter, &'static str),
    /// The summary cards: clear the other filters and show only this status.
    OnlyStatus(&'static str),
    ToggleSoftware(bool),
    /// Save the shown data as CSV or HTML; filters and search do not apply.
    Save(SaveFormat),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveFormat {
    Csv,
    Html,
}

impl SaveFormat {
    fn key(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Html => "html",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceFilter {
    Kind,
    Bus,
    Status,
}

impl Desktop {
    pub(in crate::frontend) fn devices_enabled(&self) -> bool {
        self.prefs.get(DEVICES_PREFERENCE, true)
    }

    fn devices_window_visible(&self) -> bool {
        self.host.get_window("main").is_some_and(|window| {
            window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
        })
    }

    fn devices_start_watch(&mut self) {
        if self.options.fixture.is_some() || !self.devices_enabled() || self.devices.watch_active {
            return;
        }
        if crate::dispatch::invoke(&self.host, "watch_devices", json!({})).is_ok() {
            self.devices.watch_active = true;
        }
    }

    fn devices_stop_watch(&mut self) {
        if !self.devices.watch_active {
            return;
        }
        // The command only signals the background thread; the subscription is
        // unregistered there, never on the screen thread.
        let _ = crate::dispatch::invoke(&self.host, "stop_devices_watch", json!({}));
        self.devices.watch_active = false;
    }

    /// Starts the page's first read and change subscription.
    pub(in crate::frontend) fn devices_open(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.devices_enabled() {
            return;
        }
        self.devices.active_epoch = goodgood_core::standby::active();
        self.devices.seen_standby = true;
        if self.options.fixture.is_some() {
            if !self.devices.loaded {
                if let Some(value) = self.data.get("devices").cloned() {
                    self.devices_install_value(value);
                } else {
                    self.devices.loaded = true;
                    self.devices.entries.clear();
                    self.devices.groups.clear();
                    self.devices.counts = Counts::default();
                    self.devices.links = LinkReadStatus::Complete;
                    self.devices.system = SystemView::default();
                    self.devices.read_at = Some(now_ms());
                }
            }
            self.devices.failed = false;
            self.devices.unresponsive = false;
            self.devices.read_started = None;
            if self.page == "devices" {
                self.rebuild_rows(false, cx);
            }
            cx.notify();
            return;
        }
        if self.devices_window_visible() {
            self.devices_start_watch();
        }
        self.devices_refresh(window, cx);
        if self.page == "devices" {
            self.rebuild_rows(false, cx);
        }
        cx.notify();
    }

    /// Stops the change subscription when the page is left. A read already on
    /// its worker thread is left to finish and is dropped if the page is off.
    pub(in crate::frontend) fn devices_leave(&mut self) {
        self.devices_stop_watch();
        self.devices.visible = None;
        self.devices.pending_change = false;
    }

    /// Runs on the quarter-second clock while the page is current: starts or
    /// stops the subscription with window visibility, notices a read taking
    /// longer than five seconds and reads once after waking from standby.
    pub(in crate::frontend) fn devices_tick(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_page = self.page == "devices" && self.devices_enabled();
        let shown = on_page && visible;
        if !shown {
            self.devices_stop_watch();
        } else {
            if self.devices.visible == Some(false) {
                self.devices_refresh(window, cx);
            }
            self.devices_start_watch();
        }
        self.devices.visible = Some(visible);
        if !on_page {
            return;
        }
        if let Some(started) = self.devices.read_started {
            if !self.devices.unresponsive && started.elapsed() >= READ_TIMEOUT {
                self.devices.unresponsive = true;
                cx.notify();
            }
        } else if self.devices.unresponsive {
            self.devices.unresponsive = false;
            cx.notify();
        }
        let epoch = goodgood_core::standby::active();
        if self.devices.seen_standby {
            let woke = match (self.devices.active_epoch, epoch) {
                (Some(previous), Some(current)) => previous != current,
                (None, Some(_)) => true,
                _ => false,
            };
            if woke && shown {
                self.devices_refresh(window, cx);
            }
        }
        self.devices.active_epoch = epoch;
        self.devices.seen_standby = true;
    }

    /// Asks for one read on a worker thread. While a read is in flight no
    /// second thread is started and the previous list stays shown; the request
    /// waits for one more read after it finishes.
    fn devices_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.devices_enabled() || self.options.fixture.is_some() {
            return;
        }
        if self
            .pending
            .values()
            .any(|pending| pending.command == "list_devices")
        {
            self.devices.pending_change = true;
            return;
        }
        self.devices.failed = false;
        self.devices.unresponsive = false;
        self.devices.read_started = Some(Instant::now());
        self.request("list_devices", json!({}), Some("devices"), window, cx);
        cx.notify();
    }

    pub(in crate::frontend) fn devices_refresh(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.devices_request(window, cx);
    }

    /// The answer of `list_devices`. A successful list replaces the old one; a
    /// failure keeps the previous list and marks the failed state.
    pub(in crate::frontend) fn devices_arrived(
        &mut self,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.devices_enabled() {
            return;
        }
        self.devices.read_started = None;
        self.devices.unresponsive = false;
        match result {
            Ok(value) => match serde_json::from_value::<DeviceListView>(value) {
                Ok(view) => {
                    self.devices.install(view);
                    self.data.remove("devices");
                    if self.page == "devices" {
                        self.rebuild_rows(false, cx);
                    }
                }
                Err(_) => self.devices.failed = true,
            },
            Err(_) => self.devices.failed = true,
        }
        if std::mem::take(&mut self.devices.pending_change)
            && self.page == "devices"
            && self.devices_enabled()
        {
            self.devices_refresh(window, cx);
        }
        cx.notify();
    }

    /// A coalesced device change notification from the watch thread. A change
    /// during a running read is served by one more read after it finishes.
    pub(in crate::frontend) fn devices_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.devices_enabled() || self.page != "devices" {
            return;
        }
        if self
            .pending
            .values()
            .any(|pending| pending.command == "list_devices")
        {
            self.devices.pending_change = true;
            return;
        }
        self.devices_refresh(window, cx);
    }

    pub(in crate::frontend) fn devices_action(
        &mut self,
        action: DevicesAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DevicesAction::Refresh => self.devices_refresh(window, cx),
            DevicesAction::Filter(kind, choice) => match kind {
                DeviceFilter::Kind => {
                    self.devices.kind = if CATEGORIES.contains(&choice) {
                        choice.into()
                    } else {
                        "all".into()
                    };
                }
                DeviceFilter::Bus => {
                    self.devices.bus = if BUSES.contains(&choice) {
                        choice.into()
                    } else {
                        "all".into()
                    };
                }
                DeviceFilter::Status => {
                    self.devices.status = if STATUS_FILTERS.contains(&choice) {
                        choice.into()
                    } else {
                        "all".into()
                    };
                }
            },
            DevicesAction::OnlyStatus(status) => {
                self.devices.kind = "all".into();
                self.devices.bus = "all".into();
                self.devices.status = if STATUS_FILTERS.contains(&status) {
                    status.into()
                } else {
                    "all".into()
                };
                self.query.clear();
                self.search
                    .update(cx, |search, cx| search.set_value("", window, cx));
                self.queries.insert("devices".into(), String::new());
            }
            DevicesAction::ToggleSoftware(on) => self.devices.show_software = on,
            DevicesAction::Save(format) => self.devices_save(format, window, cx),
        }
        if self.page == "devices" {
            self.rebuild_rows(false, cx);
        }
        cx.notify();
    }

    /// Writes the shown data to a chosen file on a worker thread, exactly like
    /// the history and logs exports: save dialog, background write, toast.
    fn devices_save(&mut self, format: SaveFormat, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.devices.view();
        let include_software = self.devices.show_software;
        let host = self.host.clone();
        let (sender, receiver) = smol::channel::unbounded::<Result<Value, Value>>();
        std::thread::spawn(move || {
            let args = json!({
                "view": view,
                "includeSoftware": include_software,
                "format": format.key(),
            });
            let result = crate::dispatch::invoke(&host, "devices_save", args);
            let _ = sender.try_send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(result) = receiver.recv().await {
                let _ = this.update_in(cx, |this, _, cx| {
                    this.devices_saved(result);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn devices_saved(&mut self, result: Result<Value, Value>) {
        let Ok(value) = result else {
            self.notify_toast(
                widgets::ToastKind::Error,
                label("devicesPage.save.error.unknown"),
            );
            return;
        };
        match value.get("state").and_then(Value::as_str) {
            Some("cancelled") => {}
            Some("saved") => {
                self.notify_toast(widgets::ToastKind::Success, label("devicesPage.save.saved"));
            }
            Some("failed") => {
                let reason = value.get("reason").and_then(Value::as_str).unwrap_or("");
                let code = value
                    .get("code")
                    .and_then(Value::as_u64)
                    .and_then(|code| u32::try_from(code).ok());
                self.notify_toast(
                    widgets::ToastKind::Error,
                    devices_save_failure(reason, code),
                );
            }
            _ => self.notify_toast(
                widgets::ToastKind::Error,
                label("devicesPage.save.error.unknown"),
            ),
        }
    }

    /// Turns the page on or off. Off, the watch is released, the read is
    /// dropped and a shown page returns to the first page.
    pub(in crate::frontend) fn set_devices_page(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.set(DEVICES_PREFERENCE, on);
        if !on {
            self.devices_stop_watch();
            self.pending
                .retain(|_, pending| pending.command != "list_devices");
            self.devices = DeviceState::default();
            self.data.remove("devices");
            self.selected.remove("devices");
            if self.page == "devices" {
                self.act(Action::Page(PAGES[0].0.into()), window, cx);
            }
        }
        cx.notify();
    }

    fn devices_install_value(&mut self, value: Value) {
        match serde_json::from_value::<DeviceListView>(value) {
            Ok(view) => self.devices.install(view),
            Err(_) => {
                self.devices.loaded = true;
                self.devices.failed = true;
                self.devices.entries.clear();
                self.devices.groups.clear();
                self.devices.counts = Counts::default();
                self.devices.links = LinkReadStatus::Complete;
                self.devices.system = SystemView::default();
                self.devices.read_at = None;
            }
        }
    }

    /// What an empty device table says and whether it offers to clear filters.
    pub(in crate::frontend) fn devices_empty(&self) -> (String, Option<String>) {
        if !self.devices.loaded {
            return (
                if self.devices.failed {
                    label("devicesPage.failed")
                } else {
                    label("devicesPage.loading")
                },
                None,
            );
        }
        if self.devices.groups.is_empty() {
            return (label("devicesPage.empty"), None);
        }
        (
            label("devicesPage.noMatch"),
            Some(label("devicesPage.clearFilter")),
        )
    }

    /// The device's right-click menu: copy its public hardware ID, or open
    /// Device Manager.
    pub(in crate::frontend) fn device_row_menu(&self, row: &Row) -> Vec<MenuItem> {
        let hardware_id = text(&row.raw, "hardwareId").to_owned();
        vec![
            MenuItem::new(
                label("devicesPage.menu.copyHardwareId"),
                Action::Copy(hardware_id.clone(), "devicesPage.copyWhat.hardwareId"),
            )
            .icon("CopyIcon")
            .disabled(hardware_id.is_empty()),
            MenuItem::new(
                label("devicesPage.menu.openDeviceManager"),
                Action::Invoke("open_device_manager".into(), json!({})),
            )
            .icon("ExternalLinkIcon"),
        ]
    }

    /// The shown device list as copied text, using only public fields.
    pub(in crate::frontend) fn devices_copy_list(&self) -> Option<String> {
        let groups: Vec<&DeviceGroup> = self
            .rows
            .iter()
            .filter(|row| row.section.is_none())
            .filter_map(|row| self.devices.group(&row.key))
            .collect();
        (!groups.is_empty()).then(|| device_copy_text(&groups))
    }

    /// The selected device row as copied text, without its header.
    pub(in crate::frontend) fn devices_copy_selected(&self) -> Option<String> {
        let key = self.selected.get("devices")?;
        self.devices.group(key).map(device_copy_row)
    }
}

fn devices_save_failure(reason: &str, code: Option<u32>) -> String {
    match (reason, code) {
        ("denied", _) => label("devicesPage.save.error.denied"),
        ("invalid", _) => label("devicesPage.save.error.unknown"),
        _ => match code {
            Some(code) => tr!("devicesPage.save.error.other", code = code),
            None => label("devicesPage.save.error.unknown"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEVICES_PREFERENCE, DeviceStatus, device_copy_row, device_copy_text, group_devices,
        group_key, hardware_id_copy, link_speed_text, system_summary,
    };
    use crate::commands::devices::{
        DeviceEntry, DeviceListView, DeviceView, JudgmentView, ProblemView, SystemView,
        VirtualMachineView, VmView,
    };
    use crate::frontend::OptionalPages;
    use crate::frontend::prefs;
    use crate::frontend::theme::label;
    use goodgood_core::devices::inventory::{self, Counts};
    use goodgood_core::devices::judge::{Outcome, Reason};
    use goodgood_core::devices::{
        Device, DeviceBus, DeviceCategory, DeviceKind, DeviceList, LinkReadStatus, LinkSpeed,
    };
    use goodgood_core::smbios::Smbios;

    fn core_device(group: u32, kind: DeviceKind, bus: DeviceBus) -> Device {
        Device {
            group,
            kind,
            bus,
            display_name: None,
            manufacturer: None,
            description: None,
            hardware_id: None,
            parent: None,
            instance_id: inventory::private_text(format!(r"TEST\DEVICE\{group}")),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
        }
    }

    fn device(group: u32, kind: DeviceKind, bus: DeviceBus) -> DeviceEntry {
        entry_from_core(core_device(group, kind, bus))
    }

    fn entry_from_core(device: Device) -> DeviceEntry {
        let view = DeviceView::from(device);
        let problem = view
            .problem_code
            .and_then(inventory::problem_info)
            .map(|problem| ProblemView {
                code: problem.code,
                meaning_key: problem.meaning_key.to_owned(),
                check_key: problem.check_key.to_owned(),
                is_error: problem.is_error,
                is_disabled: problem.is_disabled,
            });
        DeviceEntry {
            hidden_by_default: view.software && problem.is_none(),
            device: view,
            judgment: None,
            problem,
        }
    }

    fn judgment(outcome: Outcome, reason: Reason) -> JudgmentView {
        let (meaning_key, check_key) = inventory::reason_keys(reason);
        JudgmentView {
            outcome,
            reason,
            meaning_key: meaning_key.to_owned(),
            check_key: check_key.to_owned(),
        }
    }

    fn list_view(devices: Vec<DeviceEntry>) -> DeviceListView {
        DeviceListView {
            devices,
            counts: Counts::default(),
            links: LinkReadStatus::Complete,
            system: SystemView::default(),
        }
    }

    fn view_from_inventory(inventory: &inventory::Inventory) -> DeviceListView {
        DeviceListView::from_inventory(inventory)
    }

    #[test]
    fn devnodes_of_one_device_group_and_choose_the_best_name() {
        let mut software = device(1, DeviceKind::Mouse, DeviceBus::Other);
        software.device.software = true;
        software.device.display_name = Some("Software Interface".into());
        let mut named = device(1, DeviceKind::Mouse, DeviceBus::Usb);
        named.device.display_name = Some("Contoso Optical Mouse".into());
        named.device.description = Some("USB Optical Mouse".into());
        named.device.hardware_id = Some(r"USB\VID_0001&PID_0002".into());
        // The physical node comes after the software one and still wins.
        let direct = device(2, DeviceKind::Storage, DeviceBus::Storage);
        let mut described = device(2, DeviceKind::Storage, DeviceBus::Storage);
        described.device.description = Some("NVMe SSD".into());
        let groups = group_devices(&[software, named, direct, described]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].members.len(), 2);
        assert_eq!(groups[0].name, "Contoso Optical Mouse");
        assert_eq!(groups[0].category, DeviceCategory::Input);
        assert_eq!(groups[0].bus, DeviceBus::Usb);
        assert!(!groups[0].software);
        assert_eq!(groups[1].name, "NVMe SSD");
    }

    #[test]
    fn a_row_keeps_its_key_when_another_device_arrives() {
        let mut mouse = device(1, DeviceKind::Mouse, DeviceBus::Usb);
        mouse.device.instance_id = r"USB\VID_0001&PID_0002\SERIAL42".into();
        let before = group_devices(std::slice::from_ref(&mouse));
        // The next read numbers the groups anew.
        let arrived = device(1, DeviceKind::Storage, DeviceBus::Usb);
        mouse.device.group = 2;
        let after = group_devices(&[arrived, mouse]);
        assert_eq!(before[0].key, after[1].key);
        assert_ne!(after[0].key, after[1].key);
        assert!(!before[0].key.contains("SERIAL42"));
    }

    #[test]
    fn problem_codes_decide_status_and_disabled_is_not_a_problem() {
        let mut missing = entry_from_core(core_device(1, DeviceKind::Unknown, DeviceBus::Pcie));
        missing.device.problem_code = Some(28);
        missing.problem = Some(ProblemView {
            code: 28,
            meaning_key: "devices.problem.28.meaning".into(),
            check_key: "devices.problem.28.check".into(),
            is_error: true,
            is_disabled: false,
        });
        let mut disabled = entry_from_core(core_device(2, DeviceKind::Mouse, DeviceBus::Usb));
        disabled.device.problem_code = Some(22);
        disabled.problem = Some(ProblemView {
            code: 22,
            meaning_key: "devices.problem.22.meaning".into(),
            check_key: "devices.problem.22.check".into(),
            is_error: false,
            is_disabled: true,
        });
        let working = device(3, DeviceKind::Keyboard, DeviceBus::Usb);
        let mut unread = device(4, DeviceKind::Other, DeviceBus::Other);
        unread.device.problem_code = None;
        let mut mixed = entry_from_core(core_device(5, DeviceKind::Hub, DeviceBus::Usb));
        mixed.device.problem_code = Some(43);
        mixed.problem = Some(ProblemView {
            code: 43,
            meaning_key: "devices.problem.43.meaning".into(),
            check_key: "devices.problem.43.check".into(),
            is_error: true,
            is_disabled: false,
        });
        let mixed_ok = device(5, DeviceKind::Hub, DeviceBus::Usb);
        let groups = group_devices(&[missing, disabled, working, unread, mixed, mixed_ok]);
        assert!(groups[0].problem);
        assert_eq!(groups[0].status, DeviceStatus::Problem);
        assert_eq!(
            groups[0]
                .problems
                .iter()
                .map(|problem| problem.code)
                .collect::<Vec<_>>(),
            [28]
        );
        assert!(!groups[1].problem);
        assert_eq!(groups[1].status, DeviceStatus::Disabled);
        assert_eq!(groups[1].disabled_problem.as_ref().unwrap().code, 22);
        assert_eq!(groups[2].status, DeviceStatus::Normal);
        assert_eq!(groups[3].status, DeviceStatus::Unknown);
        assert!(groups[4].problem, "one problem devnode marks the group");
        assert_eq!(groups[4].status, DeviceStatus::Problem);
    }

    #[test]
    fn group_judgment_picks_the_most_severe_member() {
        let mut note = device(1, DeviceKind::Storage, DeviceBus::Usb);
        note.judgment = Some(judgment(Outcome::Note, Reason::WifiSingleLane));
        let mut problem = device(1, DeviceKind::Storage, DeviceBus::Usb);
        problem.judgment = Some(judgment(Outcome::Problem, Reason::UsbPortLimit));
        let mut not_judged = device(2, DeviceKind::Storage, DeviceBus::Usb);
        not_judged.judgment = Some(judgment(Outcome::NotJudged, Reason::LinkIncomplete));
        let note_other = device(2, DeviceKind::Storage, DeviceBus::Usb);
        let groups = group_devices(&[note, problem, not_judged, note_other]);
        assert_eq!(
            groups[0].judgment.as_ref().unwrap().outcome,
            Outcome::Problem
        );
        assert_eq!(
            groups[0].judgment.as_ref().unwrap().reason,
            Reason::UsbPortLimit
        );
        assert!(groups[0].slow);
        assert_eq!(
            groups[1].judgment.as_ref().unwrap().outcome,
            Outcome::NotJudged
        );
        assert!(!groups[1].slow);
    }

    #[test]
    fn slow_status_replaces_normal_after_problem_and_disabled() {
        let mut slow = device(1, DeviceKind::Storage, DeviceBus::Usb);
        slow.judgment = Some(judgment(Outcome::Problem, Reason::UsbCauseUnknown));
        let mut failing = device(2, DeviceKind::Storage, DeviceBus::Usb);
        failing.device.problem_code = Some(28);
        failing.problem = Some(ProblemView {
            code: 28,
            meaning_key: "devices.problem.28.meaning".into(),
            check_key: "devices.problem.28.check".into(),
            is_error: true,
            is_disabled: false,
        });
        failing.judgment = Some(judgment(Outcome::Problem, Reason::UsbPortLimit));
        let mut disabled = device(3, DeviceKind::Mouse, DeviceBus::Usb);
        disabled.device.problem_code = Some(22);
        disabled.problem = Some(ProblemView {
            code: 22,
            meaning_key: "devices.problem.22.meaning".into(),
            check_key: "devices.problem.22.check".into(),
            is_error: false,
            is_disabled: true,
        });
        disabled.judgment = Some(judgment(Outcome::Problem, Reason::UsbCauseUnknown));
        let mut note = device(4, DeviceKind::Storage, DeviceBus::Usb);
        note.judgment = Some(judgment(Outcome::Note, Reason::IdleLinkGeneration));
        let groups = group_devices(&[slow, failing, disabled, note]);
        assert_eq!(groups[0].status, DeviceStatus::Slow);
        assert_eq!(groups[0].row()["statusKey"], "slow");
        assert_eq!(groups[1].status, DeviceStatus::Problem);
        assert_eq!(groups[2].status, DeviceStatus::Disabled);
        assert_eq!(groups[3].status, DeviceStatus::Normal);
    }

    #[test]
    fn reported_speed_text_never_infers_a_missing_value() {
        assert_eq!(link_speed_text(None), label("devicesPage.link.notReported"));
        assert_eq!(
            link_speed_text(Some(LinkSpeed::Usb { mbps: 10_000 })),
            label("devicesPage.link.usbAtLeast10")
        );
    }

    #[test]
    fn list_copy_and_hardware_id_copy_leave_out_display_name_and_instance_id() {
        let mut mouse = device(1, DeviceKind::Mouse, DeviceBus::Usb);
        mouse.device.display_name = Some("Emily's Mouse".into());
        mouse.device.instance_id = r"USB\VID_045E&PID_0825\EMILYSERIAL123".into();
        mouse.device.description = Some("USB Optical Mouse".into());
        mouse.device.manufacturer = Some("Contoso".into());
        mouse.device.hardware_id = Some(r"USB\VID_045E&PID_0825".into());
        let mut second = device(2, DeviceKind::Storage, DeviceBus::Storage);
        second.device.display_name = Some("Jane's Drive".into());
        second.device.instance_id = r"SCSI\DISK&VEN_JANE\SERIAL999".into();
        second.device.description = Some("NVMe SSD".into());
        second.device.manufacturer = Some("Fabrikam".into());
        second.device.hardware_id = Some(r"PCI\VEN_1234&DEV_5678".into());
        let groups = group_devices(&[mouse, second]);
        let text = device_copy_text(&[&groups[0], &groups[1]]);
        for expected in [
            "USB Optical Mouse",
            "Contoso",
            r"USB\VID_045E&PID_0825",
            "NVMe SSD",
            "Fabrikam",
            r"PCI\VEN_1234&DEV_5678",
        ] {
            assert!(text.contains(expected), "list copy lacks {expected}");
        }
        for private in ["Emily", "Jane", "EMILYSERIAL123", "SERIAL999"] {
            assert!(!text.contains(private), "list copy leaked {private}");
        }
        for private in ["Emily", "EMILYSERIAL123"] {
            assert!(!device_copy_row(&groups[0]).contains(private));
        }
        for private in ["Jane", "SERIAL999"] {
            assert!(!device_copy_row(&groups[1]).contains(private));
        }
        let copied = hardware_id_copy(&groups[0]).unwrap();
        assert_eq!(copied, r"USB\VID_045E&PID_0825");
        assert!(!copied.contains("Emily") && !copied.contains("EMILYSERIAL123"));
        let row = groups[0].row();
        assert_eq!(row["hardwareId"], r"USB\VID_045E&PID_0825");
        assert!(!row["hardwareId"].to_string().contains("EMILYSERIAL123"));
        // The screen row still carries the display name for the table title.
        assert_eq!(row["name"], "Emily's Mouse");
    }

    #[test]
    fn the_devices_page_is_on_for_preferences_saved_before_it_existed() {
        let file = std::env::temp_dir().join(format!(
            "goodgood-devices-prefs-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &file,
            br#"{"values":{"page":"history","startPage":"history","containers.page":false,"audit.page":true,"logs.page":true}}"#,
        )
        .unwrap();
        let prefs = prefs::Prefs::load(file.clone());
        std::fs::remove_file(&file).unwrap();
        let devices = prefs.get(DEVICES_PREFERENCE, true);
        assert!(devices);
        let optional = OptionalPages {
            containers: prefs.get("containers.page", false),
            audit: prefs.get("audit.page", true),
            logs: prefs.get("logs.page", true),
            devices,
        };
        assert!(
            crate::frontend::navigation_pages(optional)
                .iter()
                .any(|(page, _)| *page == "devices")
        );
    }

    #[test]
    fn summary_counts_match_the_shared_inventory() {
        let mut software = core_device(1, DeviceKind::Other, DeviceBus::Other);
        software.software = true;
        let mut software_problem = core_device(2, DeviceKind::Other, DeviceBus::Other);
        software_problem.software = true;
        software_problem.problem_code = Some(43);
        let mut problem = core_device(3, DeviceKind::Storage, DeviceBus::Storage);
        problem.problem_code = Some(28);
        let mut disabled = core_device(4, DeviceKind::Mouse, DeviceBus::Usb);
        disabled.problem_code = Some(22);
        let inventory = inventory::build(
            DeviceList {
                devices: vec![software, software_problem, problem, disabled],
                links: LinkReadStatus::Complete,
                ports: Default::default(),
            },
            Smbios::default(),
            None,
        );
        let view = view_from_inventory(&inventory);
        let mut state = super::DeviceState::default();
        state.install(view);
        assert_eq!(state.devnode_count(), inventory.counts.total);
        assert_eq!(state.hidden_software(), inventory.counts.software);
        assert_eq!(state.problem_count(), inventory.counts.problems);
        assert_eq!(state.slow_count(), inventory.counts.slow);
        assert_eq!(state.device_count(), 3);
        let rows = state.row_values();
        let hidden_row = state
            .groups
            .iter()
            .position(|group| group.hidden_by_default)
            .unwrap();
        assert!(!super::DeviceState::filter_matches(
            &rows[hidden_row],
            "software",
            "hide"
        ));
        let shown_row = state
            .groups
            .iter()
            .position(|group| !group.hidden_by_default)
            .unwrap();
        assert!(super::DeviceState::filter_matches(
            &rows[shown_row],
            "software",
            "hide"
        ));
        let mut hidden_state = super::DeviceState::default();
        hidden_state.install(state.view());
        hidden_state.show_software = true;
        assert_eq!(hidden_state.hidden_software(), 0);
        assert_eq!(hidden_state.device_count(), inventory.counts.total);
        assert!(
            hidden_state
                .filters()
                .contains(&("software", "show".into()))
        );
    }

    #[test]
    fn fixture_devices_cover_the_page_examples() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tools/window-probe/fixtures/desktop.json");
        let text = std::fs::read_to_string(path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let view: DeviceListView = serde_json::from_value(value["devices"].clone()).unwrap();
        let groups = group_devices(&view.devices);
        assert!(
            groups
                .iter()
                .any(|group| group.problems.iter().any(|problem| problem.code == 28))
        );
        assert!(
            groups
                .iter()
                .any(|group| group.problems.iter().any(|problem| problem.code == 43))
        );
        assert!(
            groups
                .iter()
                .any(|group| group.status == DeviceStatus::Disabled)
        );
        for bus in [
            DeviceBus::Usb,
            DeviceBus::Pcie,
            DeviceBus::Storage,
            DeviceBus::Bluetooth,
        ] {
            assert!(
                groups.iter().any(|group| group.bus == bus),
                "{bus:?} missing"
            );
        }
        assert!(groups.iter().any(|group| group.software));
        assert!(groups.iter().any(|group| group.members.len() > 1));
        assert_eq!(groups.iter().filter(|group| group.slow).count(), 1);
        let mut state = super::DeviceState::default();
        state.install(view);
        assert_eq!(state.hidden_software(), 2);
        assert_eq!(state.problem_count(), 3);
        assert_eq!(state.slow_count(), 1);
        assert_eq!(state.devnode_count(), 12);
        assert_eq!(state.links, LinkReadStatus::Partial);
        assert!(state.links_partial());
        assert_eq!(state.system.memory_modules.len(), 2);
        assert!(state.system.memory_modules.iter().any(|module| {
            module
                .speed_note
                .as_ref()
                .is_some_and(|note| note.meaning_key == "devices.memory.note.belowRated")
        }));
        assert_eq!(state.system.board.manufacturer.as_deref(), Some("Contoso"));
    }

    #[test]
    fn empty_smbios_still_has_a_computer_summary() {
        let mut state = super::DeviceState::default();
        state.install(list_view(vec![device(
            1,
            DeviceKind::Mouse,
            DeviceBus::Usb,
        )]));
        let summary = system_summary(&state.system);
        assert_eq!(summary.len(), 3);
        for section in &summary {
            assert!(section.fields.len() >= 3);
            assert!(section.fields.iter().all(|(_, value)| value.is_none()));
        }
        assert!(state.system.memory_modules.is_empty());
        assert!(state.system.virtual_machine.is_none());
    }

    #[test]
    fn virtual_machine_is_reported_as_not_judged() {
        let system = SystemView {
            virtual_machine: Some(VirtualMachineView {
                kind: VmView::HyperV,
                name_key: "devices.virtualMachine.hyperV".into(),
                meaning_key: "devices.reason.virtualMachine.meaning".into(),
                check_key: "devices.reason.virtualMachine.check".into(),
            }),
            ..Default::default()
        };
        let mut entry = device(1, DeviceKind::Graphics, DeviceBus::Pcie);
        entry.judgment = Some(judgment(Outcome::NotJudged, Reason::VirtualMachine));
        let view = DeviceListView {
            devices: vec![entry],
            counts: Counts::default(),
            links: LinkReadStatus::Complete,
            system,
        };
        let mut state = super::DeviceState::default();
        state.install(view);
        let vm = state.system.virtual_machine.as_ref().unwrap();
        assert_eq!(vm.name_key, "devices.virtualMachine.hyperV");
        assert_eq!(vm.meaning_key, "devices.reason.virtualMachine.meaning");
        assert_eq!(
            state.groups[0].judgment.as_ref().unwrap().outcome,
            Outcome::NotJudged
        );
        assert!(!state.groups[0].slow);
    }

    #[test]
    fn device_rows_sort_problems_first_and_filter_like_other_lists() {
        use crate::frontend::lists::{ListSpec, list_rows};
        use goodgood_core::i18n::Locale;
        use std::collections::HashMap;

        let mut normal = device(1, DeviceKind::Keyboard, DeviceBus::Usb);
        normal.device.display_name = Some("A Keyboard".into());
        normal.device.description = Some("USB Keyboard".into());
        normal.device.hardware_id = Some(r"USB\VID_1111&PID_2222".into());
        let mut problem = entry_from_core(core_device(2, DeviceKind::Storage, DeviceBus::Storage));
        problem.device.display_name = Some("Z Disk".into());
        problem.device.problem_code = Some(28);
        problem.problem = Some(ProblemView {
            code: 28,
            meaning_key: "devices.problem.28.meaning".into(),
            check_key: "devices.problem.28.check".into(),
            is_error: true,
            is_disabled: false,
        });
        problem.device.hardware_id = Some(r"PCI\VEN_3333&DEV_4444".into());
        let mut disabled = entry_from_core(core_device(3, DeviceKind::Mouse, DeviceBus::Usb));
        disabled.device.display_name = Some("M Mouse".into());
        disabled.device.problem_code = Some(22);
        disabled.problem = Some(ProblemView {
            code: 22,
            meaning_key: "devices.problem.22.meaning".into(),
            check_key: "devices.problem.22.check".into(),
            is_error: false,
            is_disabled: true,
        });
        let mut software = device(4, DeviceKind::Other, DeviceBus::Other);
        software.device.display_name = Some("S Software".into());
        software.device.software = true;
        software.hidden_by_default = true;
        let mut state = super::DeviceState::default();
        state.install(list_view(vec![normal, problem, disabled, software]));
        let source = state.row_values();
        let key = |group| group_key(&[device(group, DeviceKind::Other, DeviceBus::Other)]);
        let run = |query: &str, filters: &[(&'static str, &'static str)], sort: &str| {
            let spec = ListSpec {
                page: "devices".into(),
                first: "name",
                query: query.into(),
                filters: filters
                    .iter()
                    .map(|(column, choice)| (*column, (*choice).into()))
                    .collect(),
                sort: sort.into(),
                descending: false,
                marks: serde_json::Value::Null,
                locale: Locale::EnUs,
                visibility: None,
            };
            list_rows(&spec, &source, &HashMap::new())
                .into_iter()
                .map(|row| row.key)
                .collect::<Vec<_>>()
        };
        let listed = run("", &[("software", "hide")], "name");
        assert_eq!(listed[0], key(2), "problems sort first");
        assert!(!listed.contains(&key(4)));
        assert_eq!(run("", &[("software", "show")], "name").len(), 4);
        assert_eq!(run("4444", &[("software", "hide")], "name"), [key(2)]);
        assert_eq!(
            run("", &[("status", "problem"), ("software", "hide")], "name"),
            [key(2)]
        );
        assert_eq!(
            run("", &[("status", "disabled"), ("software", "hide")], "name"),
            [key(3)]
        );
        assert_eq!(
            run("", &[("kind", "storage"), ("software", "hide")], "name"),
            [key(2)]
        );
        assert_eq!(
            run("", &[("bus", "usb"), ("software", "hide")], "name").len(),
            2
        );
    }
}
