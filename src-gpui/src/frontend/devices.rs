//! The devices page: grouped device rows, filters, summary counts, copy text
//! and the lifecycle of the device read and change subscription.
//!
//! Device display names and instance IDs arrive in `DeviceView` values for the
//! screen only. They stay out of copied lists and copied hardware IDs, and
//! nothing here stores a device in preferences or writes one to a log.
use super::*;
use crate::commands::devices::DeviceView;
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
pub(super) const STATUSES: [&str; 4] = ["problem", "disabled", "normal", "unknown"];
/// Choices of the status filter; "slow" is a link condition, not a status.
pub(super) const STATUS_FILTERS: [&str; 6] =
    ["all", "problem", "slow", "disabled", "normal", "unknown"];

const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// A device's status as the table and details show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceStatus {
    Problem,
    Disabled,
    Normal,
    Unknown,
}

impl DeviceStatus {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Problem => "problem",
            Self::Disabled => "disabled",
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
        DeviceStatus::Normal => 2,
        DeviceStatus::Unknown => 3,
    }
}

/// The icon and colour of a status; the icon shape differs for every status so
/// colour is never the only distinction.
pub(super) fn status_look(status: &str, p: &Palette) -> (&'static str, Hsla) {
    match status {
        "problem" => ("WarningIcon", p.danger),
        "disabled" => ("ResultSkippedIcon", p.muted),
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
        "usb" => "ImpactIcon",
        "network" => "NetworkIcon",
        "audio" => "PulseIcon",
        "input" => "KeyboardIcon",
        "bluetooth" => "TransferIcon",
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
fn representative_index(members: &[DeviceView]) -> usize {
    let score = |member: &DeviceView| {
        let display = member
            .display_name
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty());
        let description = nonempty(member.description.as_ref()).is_some();
        let hardware = member.hardware_id.is_some();
        (i32::from(!member.software) << 3)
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
fn group_key(members: &[DeviceView]) -> String {
    use std::hash::{BuildHasher, RandomState};
    static RUN: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
    let first = members
        .iter()
        .map(|member| member.instance_id.to_ascii_lowercase())
        .min()
        .unwrap_or_default();
    format!(
        "device:{:016x}",
        RUN.get_or_init(RandomState::new).hash_one(first)
    )
}

/// The best name a group's devnodes offer: the chosen node's display name,
/// otherwise its description, otherwise its public hardware ID.
fn representative_name(members: &[DeviceView], primary: usize) -> Option<String> {
    let member = members.get(primary)?;
    member
        .display_name
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            member
                .description
                .clone()
                .filter(|value| !value.trim().is_empty())
        })
        .or_else(|| {
            member
                .hardware_id
                .clone()
                .filter(|value| !value.trim().is_empty())
        })
}

fn group_bus(members: &[DeviceView]) -> DeviceBus {
    members
        .iter()
        .map(|member| member.bus)
        .find(|bus| *bus != DeviceBus::Other)
        .unwrap_or(DeviceBus::Other)
}

fn link_score(link: &DeviceLink) -> u8 {
    u8::from(link.current.is_some()) + u8::from(link.maximum.is_some())
}

fn group_link(members: &[DeviceView]) -> Option<DeviceLink> {
    members
        .iter()
        .filter_map(|member| member.link)
        .max_by_key(link_score)
}

/// Whether a reported link is slower than the device's maximum. Missing or
/// mismatched reports are not judged.
pub(super) fn link_is_slow(link: &DeviceLink) -> bool {
    match (link.current, link.maximum) {
        (Some(LinkSpeed::Usb { mbps: current }), Some(LinkSpeed::Usb { mbps: maximum })) => {
            current > 0 && maximum > 0 && current < maximum
        }
        (
            Some(LinkSpeed::Pcie {
                generation: current_generation,
                lanes: current_lanes,
            }),
            Some(LinkSpeed::Pcie {
                generation: maximum_generation,
                lanes: maximum_lanes,
            }),
        ) => {
            current_generation > 0
                && maximum_generation > 0
                && (current_generation < maximum_generation
                    || (current_generation == maximum_generation && current_lanes < maximum_lanes))
        }
        _ => false,
    }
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
    pub members: Vec<DeviceView>,
    pub representative: usize,
    pub category: DeviceCategory,
    pub bus: DeviceBus,
    pub name: String,
    pub description: Option<String>,
    pub manufacturer: Option<String>,
    pub hardware_id: Option<String>,
    pub problem_codes: Vec<u32>,
    pub problem: bool,
    pub disabled: bool,
    pub slow: bool,
    pub software: bool,
    pub status: DeviceStatus,
    pub link: Option<DeviceLink>,
}

impl DeviceGroup {
    fn build(group: u32, members: Vec<DeviceView>) -> Self {
        let representative = representative_index(&members);
        let primary = &members[representative];
        let mut problem_codes = Vec::new();
        for code in members
            .iter()
            .filter_map(|member| member.problem_code)
            .filter(|code| *code != 0 && *code != 22)
        {
            if !problem_codes.contains(&code) {
                problem_codes.push(code);
            }
        }
        let problem = !problem_codes.is_empty();
        let disabled = !problem && members.iter().any(|member| member.problem_code == Some(22));
        let status = if problem {
            DeviceStatus::Problem
        } else if disabled {
            DeviceStatus::Disabled
        } else if members.iter().any(|member| member.problem_code == Some(0)) {
            DeviceStatus::Normal
        } else {
            DeviceStatus::Unknown
        };
        let first_description = members
            .iter()
            .find_map(|member| member.description.clone())
            .filter(|value| !value.trim().is_empty());
        let first_manufacturer = members
            .iter()
            .find_map(|member| member.manufacturer.clone())
            .filter(|value| !value.trim().is_empty());
        let first_hardware_id = members.iter().find_map(|member| member.hardware_id.clone());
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
            problem_codes,
            problem,
            disabled,
            slow: members
                .iter()
                .any(|member| member.link.as_ref().is_some_and(link_is_slow)),
            software: members.iter().all(|member| member.software),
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
            "problemCode": self.problem_codes.first().copied(),
            "problem": self.problem,
            "slow": self.slow,
            "software": self.software,
            "description": self.description,
            "manufacturer": self.manufacturer,
            "hardwareId": self.hardware_id,
        })
    }
}

/// Groups the listed devnodes by physical device, keeping the input order of
/// the groups and their devnodes.
pub(super) fn group_devices(devices: &[DeviceView]) -> Vec<DeviceGroup> {
    let mut grouped: Vec<(u32, Vec<DeviceView>)> = Vec::new();
    for device in devices {
        if let Some((_, members)) = grouped.iter_mut().find(|(group, _)| *group == device.group) {
            members.push(device.clone());
        } else {
            grouped.push((device.group, vec![device.clone()]));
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

/// Explanation of a Device Manager problem code. The code description table
/// is owned by another work item; until it is connected no code has an
/// explanation and the page shows the code number alone.
pub(super) fn problem_description(code: u32) -> Option<String> {
    let _ = code;
    None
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
/// the page's own view filters (not saved in preferences).
pub(super) struct DeviceState {
    pub groups: Vec<DeviceGroup>,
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
            groups: Vec::new(),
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
    pub(super) fn install(&mut self, devices: Vec<DeviceView>) {
        self.groups = group_devices(&devices);
        self.loaded = true;
        self.failed = false;
        self.unresponsive = false;
        self.read_started = None;
        self.read_at = Some(now_ms());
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

    /// Software devices hidden by the default view: problems are never hidden,
    /// and showing software devices hides none.
    pub(super) fn hidden_software(&self) -> usize {
        if self.show_software {
            return 0;
        }
        self.groups
            .iter()
            .filter(|group| group.software && !group.problem)
            .count()
    }

    /// Physical devices the current view considers: software devices are left
    /// out unless shown or they have a problem.
    pub(super) fn device_count(&self) -> usize {
        self.groups.len() - self.hidden_software()
    }

    pub(super) fn problem_count(&self) -> usize {
        self.groups.iter().filter(|group| group.problem).count()
    }

    pub(super) fn slow_count(&self) -> usize {
        self.groups.iter().filter(|group| group.slow).count()
    }

    pub(super) fn devnode_count(&self) -> usize {
        self.groups.iter().map(|group| group.members.len()).sum()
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
            "software" => choice == "show" || !boolean(row, "software") || boolean(row, "problem"),
            _ => true,
        }
    }
}

/// What the page's controls ask for.
#[derive(Clone, Debug)]
pub(super) enum DevicesAction {
    Refresh,
    Filter(DeviceFilter, &'static str),
    /// The summary cards: clear the other filters and show only this status.
    OnlyStatus(&'static str),
    ToggleSoftware(bool),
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
                    self.devices.groups.clear();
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
            Ok(value) => match serde_json::from_value::<Vec<DeviceView>>(value) {
                Ok(devices) => {
                    self.devices.install(devices);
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
        }
        if self.page == "devices" {
            self.rebuild_rows(false, cx);
        }
        cx.notify();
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
        match serde_json::from_value::<Vec<DeviceView>>(value) {
            Ok(devices) => self.devices.install(devices),
            Err(_) => {
                self.devices.loaded = true;
                self.devices.failed = true;
                self.devices.groups.clear();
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

#[cfg(test)]
mod tests {
    use super::{
        DEVICES_PREFERENCE, DeviceStatus, device_copy_row, device_copy_text, group_devices,
        hardware_id_copy, link_is_slow, link_speed_text,
    };
    use crate::commands::devices::DeviceView;
    use crate::frontend::OptionalPages;
    use crate::frontend::prefs;
    use crate::frontend::theme::label;
    use goodgood_core::devices::{DeviceBus, DeviceCategory, DeviceKind, DeviceLink, LinkSpeed};

    fn device(group: u32, kind: DeviceKind, bus: DeviceBus) -> DeviceView {
        DeviceView {
            group,
            kind,
            bus,
            display_name: None,
            instance_id: format!(r"TEST\\DEVICE\\{group}"),
            manufacturer: None,
            description: None,
            hardware_id: None,
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
        }
    }

    #[test]
    fn devnodes_of_one_device_group_and_choose_the_best_name() {
        let mut software = device(1, DeviceKind::Mouse, DeviceBus::Other);
        software.software = true;
        software.display_name = Some("Software Interface".into());
        let mut named = device(1, DeviceKind::Mouse, DeviceBus::Usb);
        named.display_name = Some("Contoso Optical Mouse".into());
        named.description = Some("USB Optical Mouse".into());
        named.hardware_id = Some(r"USB\VID_0001&PID_0002".into());
        // The physical node comes after the software one and still wins.
        let direct = device(2, DeviceKind::Storage, DeviceBus::Storage);
        let mut described = device(2, DeviceKind::Storage, DeviceBus::Storage);
        described.description = Some("NVMe SSD".into());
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
        mouse.instance_id = r"USB\VID_0001&PID_0002\SERIAL42".into();
        let before = group_devices(std::slice::from_ref(&mouse));
        // The next read numbers the groups anew.
        let arrived = device(1, DeviceKind::Storage, DeviceBus::Usb);
        mouse.group = 2;
        let after = group_devices(&[arrived, mouse]);
        assert_eq!(before[0].key, after[1].key);
        assert_ne!(after[0].key, after[1].key);
        assert!(!before[0].key.contains("SERIAL42"));
    }

    #[test]
    fn problem_codes_decide_status_and_disabled_is_not_a_problem() {
        let mut missing = device(1, DeviceKind::Unknown, DeviceBus::Pcie);
        missing.problem_code = Some(28);
        let mut disabled = device(2, DeviceKind::Mouse, DeviceBus::Usb);
        disabled.problem_code = Some(22);
        let mut working = device(3, DeviceKind::Keyboard, DeviceBus::Usb);
        working.problem_code = Some(0);
        let mut unread = device(4, DeviceKind::Other, DeviceBus::Other);
        unread.problem_code = None;
        let mut mixed = device(5, DeviceKind::Hub, DeviceBus::Usb);
        mixed.problem_code = Some(43);
        let mut mixed_ok = device(5, DeviceKind::Hub, DeviceBus::Usb);
        mixed_ok.problem_code = Some(0);
        let groups = group_devices(&[missing, disabled, working, unread, mixed, mixed_ok]);
        assert!(groups[0].problem);
        assert_eq!(groups[0].status, DeviceStatus::Problem);
        assert_eq!(groups[0].problem_codes, [28]);
        assert!(!groups[1].problem);
        assert_eq!(groups[1].status, DeviceStatus::Disabled);
        assert_eq!(groups[2].status, DeviceStatus::Normal);
        assert_eq!(groups[3].status, DeviceStatus::Unknown);
        assert!(groups[4].problem, "one problem devnode marks the group");
        assert_eq!(groups[4].status, DeviceStatus::Problem);
    }

    #[test]
    fn only_reported_lower_links_are_slow() {
        let usb = |current, maximum| DeviceLink {
            current: Some(LinkSpeed::Usb { mbps: current }),
            maximum: Some(LinkSpeed::Usb { mbps: maximum }),
            port_maximum: None,
            usb_pairing: None,
        };
        let pcie = |current, maximum| DeviceLink {
            current: Some(LinkSpeed::Pcie {
                generation: current,
                lanes: 16,
            }),
            maximum: Some(LinkSpeed::Pcie {
                generation: maximum,
                lanes: 16,
            }),
            port_maximum: None,
            usb_pairing: None,
        };
        assert!(link_is_slow(&usb(5_000, 10_000)));
        assert!(!link_is_slow(&usb(10_000, 10_000)));
        assert!(!link_is_slow(&DeviceLink {
            current: Some(LinkSpeed::Usb { mbps: 5_000 }),
            maximum: None,
            port_maximum: None,
            usb_pairing: None,
        }));
        assert!(!link_is_slow(&pcie(4, 4)));
        assert!(link_is_slow(&pcie(3, 4)));
        assert_eq!(link_speed_text(None), label("devicesPage.link.notReported"));
        assert_eq!(
            link_speed_text(Some(LinkSpeed::Usb { mbps: 10_000 })),
            label("devicesPage.link.usbAtLeast10")
        );
    }

    #[test]
    fn list_copy_and_hardware_id_copy_leave_out_display_name_and_instance_id() {
        let mut mouse = device(1, DeviceKind::Mouse, DeviceBus::Usb);
        mouse.display_name = Some("Emily's Mouse".into());
        mouse.instance_id = r"USB\VID_045E&PID_0825\EMILYSERIAL123".into();
        mouse.description = Some("USB Optical Mouse".into());
        mouse.manufacturer = Some("Contoso".into());
        mouse.hardware_id = Some(r"USB\VID_045E&PID_0825".into());
        let mut second = device(2, DeviceKind::Storage, DeviceBus::Storage);
        second.display_name = Some("Jane's Drive".into());
        second.instance_id = r"SCSI\DISK&VEN_JANE\SERIAL999".into();
        second.description = Some("NVMe SSD".into());
        second.manufacturer = Some("Fabrikam".into());
        second.hardware_id = Some(r"PCI\VEN_1234&DEV_5678".into());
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
    fn summary_counts_hide_only_normal_software_devices() {
        let mut software = device(1, DeviceKind::Other, DeviceBus::Other);
        software.software = true;
        let mut software_problem = device(2, DeviceKind::Other, DeviceBus::Other);
        software_problem.software = true;
        software_problem.problem_code = Some(43);
        let mut problem = device(3, DeviceKind::Storage, DeviceBus::Storage);
        problem.problem_code = Some(28);
        let mut disabled = device(4, DeviceKind::Mouse, DeviceBus::Usb);
        disabled.problem_code = Some(22);
        let mut state = super::DeviceState::default();
        state.install(vec![software, software_problem, problem, disabled]);
        assert_eq!(state.devnode_count(), 4);
        assert_eq!(state.hidden_software(), 1);
        assert_eq!(state.device_count(), 3);
        assert_eq!(state.problem_count(), 2);
        let rows = state.row_values();
        assert!(super::DeviceState::filter_matches(
            &rows[1], "software", "hide"
        ));
        assert!(!super::DeviceState::filter_matches(
            &rows[0], "software", "hide"
        ));
        let mut hidden_state = super::DeviceState::default();
        hidden_state.install(
            state
                .groups
                .iter()
                .flat_map(|g| g.members.clone())
                .collect(),
        );
        hidden_state.show_software = true;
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
        let views: Vec<DeviceView> = serde_json::from_value(value["devices"].clone()).unwrap();
        let groups = group_devices(&views);
        assert!(groups.iter().any(|group| group.problem_codes.contains(&28)));
        assert!(groups.iter().any(|group| group.problem_codes.contains(&43)));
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
        state.install(views);
        assert_eq!(state.hidden_software(), 2);
        assert_eq!(state.problem_count(), 3);
        assert_eq!(state.slow_count(), 1);
    }

    #[test]
    fn device_rows_sort_problems_first_and_filter_like_other_lists() {
        use crate::frontend::lists::{ListSpec, list_rows};
        use goodgood_core::i18n::Locale;
        use std::collections::HashMap;

        let mut normal = device(1, DeviceKind::Keyboard, DeviceBus::Usb);
        normal.display_name = Some("A Keyboard".into());
        normal.description = Some("USB Keyboard".into());
        normal.hardware_id = Some(r"USB\VID_1111&PID_2222".into());
        let mut problem = device(2, DeviceKind::Storage, DeviceBus::Storage);
        problem.display_name = Some("Z Disk".into());
        problem.problem_code = Some(28);
        problem.hardware_id = Some(r"PCI\VEN_3333&DEV_4444".into());
        let mut disabled = device(3, DeviceKind::Mouse, DeviceBus::Usb);
        disabled.display_name = Some("M Mouse".into());
        disabled.problem_code = Some(22);
        let mut software = device(4, DeviceKind::Other, DeviceBus::Other);
        software.display_name = Some("S Software".into());
        software.software = true;
        let mut state = super::DeviceState::default();
        state.install(vec![normal, problem, disabled, software]);
        let source = state.row_values();
        let key = |group| super::group_key(&[device(group, DeviceKind::Other, DeviceBus::Other)]);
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
