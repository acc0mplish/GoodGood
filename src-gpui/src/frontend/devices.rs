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
use goodgood_core::devices::tree;
use goodgood_core::devices::{DeviceBus, DeviceCategory, DeviceKind, DeviceLink, LinkSpeed};
use goodgood_core::event_log::related::Related;
use std::collections::HashSet;

/// The preference that shows the page; on until turned off.
pub(super) const DEVICES_PREFERENCE: &str = "devices.page";
/// The saved layout choice: `category` rows or the connection tree.
pub(super) const DEVICES_VIEW_PREFERENCE: &str = "devices.view";
/// Whether external storage dropouts are recorded; off until turned on.
pub(super) const DEVICE_DROPOUT_PREFERENCE: &str = "devices.dropout";
/// Layout choices of the device list.
pub(super) const DEVICE_VIEWS: [&str; 3] = ["category", "tree", "driverStore"];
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

impl goodgood_core::devices::group::GroupMember for DeviceEntry {
    fn group_id(&self) -> u32 {
        self.device.group
    }

    fn software(&self) -> bool {
        self.device.software
    }

    fn display_name(&self) -> Option<&str> {
        self.device.display_name.as_deref()
    }

    fn description(&self) -> Option<&str> {
        self.device.description.as_deref()
    }

    fn manufacturer(&self) -> Option<&str> {
        self.device.manufacturer.as_deref()
    }

    fn hardware_id(&self) -> Option<&str> {
        self.device.hardware_id.as_deref()
    }

    fn kind(&self) -> DeviceKind {
        self.device.kind
    }

    fn bus(&self) -> DeviceBus {
        self.device.bus
    }

    fn link(&self) -> Option<DeviceLink> {
        self.device.link
    }

    fn driver(&self) -> Option<&goodgood_core::devices::DriverInfo> {
        self.device.driver.as_ref()
    }

    fn problem_code(&self) -> Option<u32> {
        self.device.problem_code
    }

    fn error_problem_code(&self) -> Option<u32> {
        self.problem
            .as_ref()
            .filter(|problem| problem.is_error)
            .map(|problem| problem.code)
    }

    fn disabled_problem_code(&self) -> Option<u32> {
        self.problem
            .as_ref()
            .filter(|problem| problem.is_disabled)
            .map(|problem| problem.code)
    }

    fn judgment(&self) -> Option<goodgood_core::devices::judge::Judgment> {
        self.judgment
            .as_ref()
            .map(|judgment| goodgood_core::devices::judge::Judgment {
                outcome: judgment.outcome,
                reason: judgment.reason,
            })
    }

    fn hidden_by_default(&self) -> bool {
        self.hidden_by_default
    }
}

/// A row key that stays with the device when others come and go; group
/// numbers are only their places in one read. Instance IDs can hold a serial
/// number, so the key is a digest that means nothing outside this run.
fn device_digest(instance_id: &str) -> String {
    use std::hash::{BuildHasher, RandomState};
    static RUN: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
    format!(
        "device:{:016x}",
        RUN.get_or_init(RandomState::new)
            .hash_one(instance_id.to_ascii_lowercase())
    )
}

/// The row key of one Device Manager entry (one devnode).
pub(super) fn devnode_key(instance_id: &str) -> String {
    device_digest(instance_id)
}

fn group_key(members: &[DeviceEntry]) -> String {
    let first = members
        .iter()
        .map(|member| member.device.instance_id.to_ascii_lowercase())
        .min()
        .unwrap_or_default();
    device_digest(&first)
}

/// How a reported speed reads; a missing report says so and is never inferred.
/// How the empty USB ports figure stands: a count, or that no hub could be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PortsSummary {
    Known { empty: usize, unconfirmed: usize },
    Unread,
}

/// The empty USB ports summary. A list without any connector means no hub was
/// read; `empty` then cannot say zero ports exist.
pub(super) fn ports_summary(
    ports: &goodgood_core::devices::ports::UsbPorts,
    links: LinkReadStatus,
) -> PortsSummary {
    if ports.connectors.is_empty() || links == LinkReadStatus::Unavailable {
        PortsSummary::Unread
    } else {
        PortsSummary::Known {
            empty: ports.empty,
            unconfirmed: ports.unconfirmed,
        }
    }
}

/// A USB connector's supported speed as the USB port properties distinguish it.
pub(super) fn port_speed_text(speed: Option<LinkSpeed>) -> String {
    match speed {
        Some(LinkSpeed::Usb { mbps }) if mbps >= 5_000 => label("devicesPage.ports.speed3"),
        Some(LinkSpeed::Usb { mbps }) if mbps >= 480 => label("devicesPage.ports.speed20"),
        Some(LinkSpeed::Usb { mbps }) if mbps > 0 => label("devicesPage.ports.speed11"),
        _ => label("devicesPage.link.notReported"),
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
        LinkSpeed::Usb { mbps: 1 } => label("devicesPage.link.usbLow"),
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
        let refs: Vec<&DeviceEntry> = members.iter().collect();
        let selection = goodgood_core::devices::group::select_group(&refs);
        let representative = selection.representative;
        let problem_view = |code: u32| -> Option<ProblemView> {
            members
                .iter()
                .find_map(|member| {
                    member
                        .problem
                        .as_ref()
                        .filter(|problem| problem.code == code)
                        .cloned()
                })
                .or_else(|| {
                    goodgood_core::devices::inventory::problem_info(code).map(|info| ProblemView {
                        code: info.code,
                        meaning_key: info.meaning_key.to_owned(),
                        check_key: info.check_key.to_owned(),
                        is_error: info.is_error,
                        is_disabled: info.is_disabled,
                    })
                })
        };
        let problems: Vec<ProblemView> = selection
            .error_problem_codes
            .iter()
            .filter_map(|&code| problem_view(code))
            .collect();
        let disabled_problem = selection.disabled_problem_code.and_then(problem_view);
        let judgment = selection.judgment.map(|selected| {
            members
                .iter()
                .filter_map(|member| member.judgment.as_ref())
                .find(|judgment| {
                    judgment.outcome == selected.outcome && judgment.reason == selected.reason
                })
                .cloned()
                .unwrap_or_else(|| {
                    let (meaning_key, check_key) =
                        goodgood_core::devices::inventory::reason_keys(selected.reason);
                    JudgmentView {
                        outcome: selected.outcome,
                        reason: selected.reason,
                        meaning_key: meaning_key.to_owned(),
                        check_key: check_key.to_owned(),
                    }
                })
        });
        let status = match selection.status {
            goodgood_core::devices::group::GroupStatus::Problem => DeviceStatus::Problem,
            goodgood_core::devices::group::GroupStatus::Disabled => DeviceStatus::Disabled,
            goodgood_core::devices::group::GroupStatus::Slow => DeviceStatus::Slow,
            goodgood_core::devices::group::GroupStatus::Normal => DeviceStatus::Normal,
            goodgood_core::devices::group::GroupStatus::Unknown => DeviceStatus::Unknown,
        };
        Self {
            key: group_key(&members),
            group,
            name: selection
                .name
                .unwrap_or_else(|| label("devicesPage.unnamed")),
            representative,
            category: selection.category,
            bus: selection.bus,
            description: selection.description,
            manufacturer: selection.manufacturer,
            hardware_id: selection.hardware_id,
            problems,
            disabled_problem,
            problem: selection.problem,
            disabled: selection.disabled,
            slow: selection.slow,
            judgment,
            software: selection.software,
            hidden_by_default: selection.hidden_by_default,
            status,
            link: selection.link,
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

/// The driver INF names present devices use, normalized for package matching.
pub(super) fn active_driver_infs(entries: &[DeviceEntry]) -> Vec<String> {
    let mut names: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry.device.driver.as_ref()?.inf.as_deref())
        .map(|inf| inf.trim().to_ascii_lowercase())
        .filter(|inf| !inf.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Groups the listed devnodes by physical device, keeping the input order of
/// the groups and their devnodes.
pub(super) fn group_devices(devices: &[DeviceEntry]) -> Vec<DeviceGroup> {
    goodgood_core::devices::group::group_indices(devices)
        .into_iter()
        .map(|indices| {
            let group = devices[indices[0]].device.group;
            let members = indices
                .into_iter()
                .map(|index| devices[index].clone())
                .collect();
            DeviceGroup::build(group, members)
        })
        .collect()
}

fn core_device_from_entry(entry: &DeviceEntry) -> goodgood_core::devices::Device {
    let device = &entry.device;
    goodgood_core::devices::Device {
        group: device.group,
        kind: device.kind,
        bus: device.bus,
        display_name: device
            .display_name
            .clone()
            .map(goodgood_core::devices::inventory::private_text),
        manufacturer: device.manufacturer.clone(),
        description: device.description.clone(),
        hardware_id: device.hardware_id.clone(),
        parent: device
            .parent
            .clone()
            .map(goodgood_core::devices::inventory::private_text),
        instance_id: goodgood_core::devices::inventory::private_text(device.instance_id.clone()),
        problem_code: device.problem_code,
        software: device.software,
        driver: device.driver.clone(),
        link: device.link,
    }
}

/// The performance device id for a physical device group, using only the
/// identifiers the performance collector already holds: a disk number, an
/// adapter LUID or a network interface LUID. A matching name alone never links
/// devices, and an absent or ambiguous match hides the action.
pub(super) fn performance_target(group: &DeviceGroup, hardware: &Value) -> Option<String> {
    let unique = |mut targets: HashSet<String>| -> Option<String> {
        if targets.len() == 1 {
            targets.drain().next()
        } else {
            None
        }
    };
    match group.category {
        DeviceCategory::Storage => {
            let numbers: HashSet<u32> = group
                .members
                .iter()
                .filter_map(|member| member.device.disk_number)
                .collect();
            if numbers.is_empty() {
                return None;
            }
            let targets = values(&hardware["disks"])
                .iter()
                .filter_map(|disk| {
                    let number = u32::try_from(disk["info"]["index"].as_u64()?).ok()?;
                    numbers.contains(&number).then(|| format!("disk:{number}"))
                })
                .collect();
            unique(targets)
        }
        DeviceCategory::Graphics => {
            let ids: HashSet<&str> = group
                .members
                .iter()
                .filter_map(|member| member.device.adapter_luid.as_deref())
                .collect();
            if ids.is_empty() {
                return None;
            }
            let targets = values(&hardware["gpus"])
                .iter()
                .filter_map(|gpu| {
                    let id = text(&gpu["info"], "id");
                    (!id.is_empty() && ids.contains(id)).then(|| format!("gpu:{id}"))
                })
                .collect();
            unique(targets)
        }
        DeviceCategory::Network => {
            let ids: HashSet<&str> = group
                .members
                .iter()
                .filter_map(|member| member.device.interface_id.as_deref())
                .collect();
            if ids.is_empty() {
                return None;
            }
            let targets = values(&hardware["nics"])
                .iter()
                .filter_map(|nic| {
                    let id = text(&nic["info"], "id");
                    (!id.is_empty() && ids.contains(id)).then(|| format!("nic:{id}"))
                })
                .collect();
            unique(targets)
        }
        _ => None,
    }
}

/// Device installation and driver events in the System log: PnP start and
/// install events and service/driver start failures. Never carries a device
/// instance ID or name.
pub(super) fn device_log_related() -> Related {
    Related {
        channels: vec!["System"],
        ids: vec![(410, 411), (7000, 7046), (20001, 20003)],
        providers: vec![
            "Microsoft-Windows-Kernel-PnP",
            "Microsoft-Windows-UserPnp",
            "Service Control Manager",
        ],
        subject: None,
    }
}

/// One devnode as a tree row's raw values (its own name and status).
fn tree_entry_row(entry: &DeviceEntry) -> Value {
    let mut raw = DeviceGroup::build(entry.device.group, vec![entry.clone()]).row();
    raw["key"] = json!(devnode_key(&entry.device.instance_id));
    raw["treeView"] = json!(true);
    raw
}

fn entry_matches_query(raw: &Value, query: &str) -> bool {
    let parsed = query::parse(query, &[]);
    let needle = parsed.text;
    if needle.is_empty() {
        return true;
    }
    let number_query = needle.parse::<u64>().ok();
    let contains = |value: &str| value.to_lowercase().contains(&needle);
    let category = label(&format!("devicesPage.category.{}", text(raw, "kindKey")));
    let connection = label(&format!("devicesPage.connection.{}", text(raw, "busKey")));
    let status = label(&format!("devicesPage.status.{}", text(raw, "statusKey")));
    number_query.is_some_and(|number| raw["problemCode"].as_u64() == Some(number))
        || contains(text(raw, "name"))
        || contains(text(raw, "description"))
        || contains(text(raw, "manufacturer"))
        || contains(text(raw, "hardwareId"))
        || contains(&category)
        || contains(&connection)
        || contains(&status)
}

/// Builds the connection tree's visible rows: every device is one Device
/// Manager entry, software devices follow the toggle, and a search or filter
/// keeps matches with only the ancestors they need (those ancestors are dimmed).
#[allow(clippy::too_many_arguments)]
pub(super) fn build_tree_rows(
    entries: &[DeviceEntry],
    show_software: bool,
    filters: &[(&'static str, String)],
    query: &str,
    sort: &str,
    descending: bool,
    collapsed: &HashSet<String>,
) -> Vec<Row> {
    let devices: Vec<goodgood_core::devices::Device> =
        entries.iter().map(core_device_from_entry).collect();
    let refs: Vec<&goodgood_core::devices::Device> = devices.iter().collect();
    let tree: tree::DeviceTree = tree::build(&refs, |index| {
        !show_software && entries[index].hidden_by_default
    });
    let count = tree.nodes.len();
    if count == 0 {
        return Vec::new();
    }
    let raws: Vec<Value> = entries.iter().map(tree_entry_row).collect();
    let keys: Vec<String> = tree
        .nodes
        .iter()
        .map(|node| devnode_key(&entries[node.device].device.instance_id))
        .collect();
    let narrowing = !query.trim().is_empty()
        || filters
            .iter()
            .any(|(column, choice)| *column != "software" && choice != "all");
    let matched: Vec<bool> = tree
        .nodes
        .iter()
        .map(|node| {
            let raw = &raws[node.device];
            filters
                .iter()
                .all(|(column, choice)| DeviceState::filter_matches(raw, column, choice))
                && entry_matches_query(raw, query)
        })
        .collect();
    let mut keep = matched.clone();
    for index in (0..count).rev() {
        if keep[index]
            && let Some(parent) = tree.nodes[index].parent
        {
            keep[parent] = true;
        }
    }
    let mut children: Vec<Vec<usize>> = tree
        .nodes
        .iter()
        .map(|node| node.children.clone())
        .collect();
    // Count problem devices below each node so a collapsed row can show that
    // some are hidden inside it.
    let mut subtree_problems = vec![0usize; count];
    for index in (0..count).rev() {
        let own = usize::from(boolean(&raws[tree.nodes[index].device], "problem"));
        let mut total = own;
        for &child in &children[index] {
            total += subtree_problems[child];
        }
        subtree_problems[index] = total;
    }
    let compare = |left: usize, right: usize| {
        let a = &raws[tree.nodes[left].device];
        let b = &raws[tree.nodes[right].device];
        let problem = (!boolean(a, "problem")).cmp(&(!boolean(b, "problem")));
        if problem != std::cmp::Ordering::Equal {
            return problem;
        }
        let order = if sort == "name" {
            super::collation::compare(text(a, "name"), text(b, "name"))
        } else {
            match (&a[sort], &b[sort]) {
                (Value::Number(x), Value::Number(y)) => x
                    .as_f64()
                    .unwrap_or(0.)
                    .total_cmp(&y.as_f64().unwrap_or(0.)),
                (Value::Null, Value::Null) => std::cmp::Ordering::Equal,
                (Value::Null, Value::Number(y)) => 0f64.total_cmp(&y.as_f64().unwrap_or(0.)),
                (Value::Number(x), Value::Null) => x.as_f64().unwrap_or(0.).total_cmp(&0f64),
                (x, y) => {
                    super::collation::compare(x.as_str().unwrap_or(""), y.as_str().unwrap_or(""))
                }
            }
        };
        if descending { order.reverse() } else { order }
    };
    let mut roots: Vec<usize> = (0..count)
        .filter(|&index| tree.nodes[index].parent.is_none())
        .collect();
    roots.sort_by(|&a, &b| compare(a, b));
    for list in &mut children {
        list.sort_by(|&a, &b| compare(a, b));
    }
    let mut out = Vec::new();
    let mut stack: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(index) = stack.pop() {
        if !keep[index] {
            continue;
        }
        let node = &tree.nodes[index];
        let key = &keys[index];
        let expandable = children[index].iter().any(|&child| keep[child]);
        let is_expanded = expandable && (narrowing || !collapsed.contains(key));
        let mut raw = raws[node.device].clone();
        raw["dim"] = json!(keep[index] && !matched[index]);
        if expandable && !is_expanded {
            let own = usize::from(boolean(&raws[node.device], "problem"));
            let below = subtree_problems[index].saturating_sub(own);
            if below > 0 {
                raw["problemBelow"] = json!(below);
            }
        }
        let mut row = Row::item(
            raw,
            key.clone(),
            text(&raws[node.device], "name").to_owned(),
        );
        row.depth = node.depth;
        row.expandable = expandable;
        row.expanded = is_expanded;
        out.push(row);
        if is_expanded {
            let mut listed: Vec<usize> = children[index]
                .iter()
                .copied()
                .filter(|&child| keep[child])
                .collect();
            listed.reverse();
            stack.extend(listed);
        }
    }
    out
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

pub(super) fn problem_below_text(count: u64) -> String {
    tr!("devicesPage.status.problemBelow", count = count)
}

/// Empty connectors first, connectors in use after, each keeping the input order.
pub(super) fn ports_in_display_order(
    connectors: &[goodgood_core::devices::ports::UsbConnector],
) -> Vec<&goodgood_core::devices::ports::UsbConnector> {
    let mut ordered: Vec<_> = connectors.iter().collect();
    ordered.sort_by_key(|connector| connector.in_use);
    ordered
}

/// The dropout record list is read only on the devices page or while its
/// settings section is shown.
pub(super) fn dropout_list_viewing(
    page: &str,
    devices_enabled: bool,
    settings_section: &str,
) -> bool {
    (page == "devices" && devices_enabled) || (page == "settings" && settings_section == "language")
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
    pub ports: goodgood_core::devices::ports::UsbPorts,
    pub loaded: bool,
    pub failed: bool,
    pub unresponsive: bool,
    pub read_started: Option<Instant>,
    pub read_at: Option<i64>,
    pub show_software: bool,
    /// Saved layout: `category` (grouped rows) or `tree` (one row per devnode).
    pub view: String,
    /// Whether the saved layout has been read this run.
    pub view_loaded: bool,
    /// Collapsed tree rows by devnode key; not saved (keys could outlive a read).
    pub tree_collapsed: HashSet<String>,
    /// Whether the empty USB ports list replaces the details pane.
    pub ports_open: bool,
    /// The watcher state last requested from the host; `Some(false)` at rest.
    pub dropout_sent: Option<bool>,
    /// Screen-thread sequence number for watcher requests.
    pub dropout_sequence: u64,
    /// Whether the dropout record list was requested for the current view.
    pub dropouts_viewed: bool,
    pub kind: String,
    pub bus: String,
    pub status: String,
    pub watch_active: bool,
    /// Whether a save dialog or write is already in progress.
    pub saving: bool,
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
            ports: goodgood_core::devices::ports::UsbPorts::default(),
            loaded: false,
            failed: false,
            unresponsive: false,
            read_started: None,
            read_at: None,
            show_software: false,
            view: "category".into(),
            view_loaded: false,
            tree_collapsed: HashSet::new(),
            ports_open: false,
            dropout_sent: Some(false),
            dropout_sequence: 0,
            dropouts_viewed: false,
            kind: "all".into(),
            bus: "all".into(),
            status: "all".into(),
            watch_active: false,
            saving: false,
            visible: None,
            active_epoch: None,
            seen_standby: false,
            pending_change: false,
        }
    }
}

impl DeviceState {
    pub(super) fn install(&mut self, view: DeviceListView) {
        let read_at = view.read_at;
        self.groups = group_devices(&view.devices);
        self.entries = view.devices;
        self.counts = view.counts;
        self.links = view.links;
        self.system = view.system;
        self.ports = view.ports;
        self.loaded = true;
        self.failed = false;
        self.unresponsive = false;
        self.read_started = None;
        self.read_at = read_at.or_else(|| Some(now_ms()));
    }

    /// The read data in the form the host's save command receives it.
    pub(super) fn view(&self) -> DeviceListView {
        DeviceListView {
            devices: self.entries.clone(),
            counts: self.counts,
            links: self.links,
            system: self.system.clone(),
            ports: self.ports.clone(),
            read_at: self.read_at,
        }
    }

    pub(super) fn group(&self, key: &str) -> Option<&DeviceGroup> {
        self.groups.iter().find(|group| group.key == key)
    }

    /// The physical device group a row key names, whether it is a grouped row
    /// key or the key of one tree (devnode) row.
    pub(super) fn group_for_key(&self, key: &str) -> Option<&DeviceGroup> {
        if let Some(group) = self.group(key) {
            return Some(group);
        }
        let entry = self
            .entries
            .iter()
            .find(|entry| devnode_key(&entry.device.instance_id) == key)?;
        self.groups
            .iter()
            .find(|group| group.group == entry.device.group)
    }

    /// The row key that selects `entry` in the current layout.
    pub(super) fn selection_key_for_entry(&self, index: usize) -> Option<String> {
        let entry = self.entries.get(index)?;
        if self.view == "tree" {
            return Some(devnode_key(&entry.device.instance_id));
        }
        self.groups
            .iter()
            .find(|group| group.group == entry.device.group)
            .map(|group| group.key.clone())
    }

    /// Keeps the same physical device selected when the layout changes.
    pub(super) fn translate_selection(&self, from: &str, to: &str, key: &str) -> Option<String> {
        if from == to {
            return Some(key.to_owned());
        }
        if to == "tree" {
            let group = self.group(key)?;
            let member = group.members.get(group.representative)?;
            return Some(devnode_key(&member.device.instance_id));
        }
        let entry = self
            .entries
            .iter()
            .find(|entry| devnode_key(&entry.device.instance_id) == key)
            .or_else(|| {
                self.entries.iter().find(|entry| {
                    self.groups
                        .iter()
                        .any(|group| group.key == key && group.group == entry.device.group)
                })
            })?;
        self.groups
            .iter()
            .find(|group| group.group == entry.device.group)
            .map(|group| group.key.clone())
    }

    pub(super) fn row_values(&self) -> Vec<Value> {
        self.groups.iter().map(DeviceGroup::row).collect()
    }

    /// Claims the single save attempt; a second click while saving is ignored.
    pub(super) fn begin_save(&mut self) -> bool {
        !std::mem::replace(&mut self.saving, true)
    }

    /// Releases the save attempt after success, cancellation or failure.
    pub(super) fn finish_save(&mut self) {
        self.saving = false;
    }

    /// Attempts one watch start; a failed attempt leaves the state open to a
    /// retry when the page is shown again or on the next tick.
    pub(super) fn try_start_watch(&mut self, attempt: impl FnOnce() -> Result<(), String>) -> bool {
        if self.watch_active {
            return false;
        }
        if attempt().is_ok() {
            self.watch_active = true;
            true
        } else {
            false
        }
    }

    /// Whether filters or a search narrow the list (the software toggle is a
    /// view choice, not a narrowing filter).
    pub(super) fn narrowing(&self) -> bool {
        self.kind != "all" || self.bus != "all" || self.status != "all"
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
        if self.show_software {
            self.groups.len()
        } else {
            self.groups
                .iter()
                .filter(|group| !group.hidden_by_default)
                .count()
        }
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

    /// The rows the layout can show before filters: physical groups in the
    /// category view, individual entries in the tree.
    pub(super) fn total_items(&self) -> usize {
        if self.view == "tree" {
            self.entries
                .iter()
                .filter(|entry| self.show_software || !entry.hidden_by_default)
                .count()
        } else {
            self.device_count()
        }
    }

    pub(super) fn links_partial(&self) -> bool {
        self.links == LinkReadStatus::Partial
    }

    /// The notice shown above the table when link speeds were only partly read
    /// or not read at all, or `None` when every link was read.
    pub(super) fn links_notice_key(&self) -> Option<&'static str> {
        match self.links {
            LinkReadStatus::Partial => Some("devicesPage.linksPartial"),
            LinkReadStatus::Unavailable => Some("devicesPage.linksUnavailable"),
            LinkReadStatus::Complete => None,
        }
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
    /// Switch between grouped rows and the connection tree.
    SetView(String),
    /// Show or close the connector list in the details pane.
    ShowPorts(bool),
    /// Select the device at this position in the sorted list.
    SelectEntry(usize),
    /// Turn external storage dropout recording on or off.
    SetDropout(bool),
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

    /// The saved dropout recording setting; off by default.
    pub(in crate::frontend) fn device_dropout_preference(&self) -> bool {
        self.prefs.get(DEVICE_DROPOUT_PREFERENCE, false)
    }

    /// Recording runs only with both the page and the setting on.
    pub(in crate::frontend) fn device_dropout_target(&self) -> bool {
        crate::commands::devices::dropout_target(
            self.devices_enabled(),
            self.device_dropout_preference(),
        )
    }

    /// Tells the host when the desired watcher state changes; the host
    /// creates and drops the watcher on its worker thread.
    pub(in crate::frontend) fn devices_sync_dropout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.device_dropout_target();
        if self.devices.dropout_sent == Some(target) {
            return;
        }
        self.devices.dropout_sent = Some(target);
        self.devices.dropout_sequence = self.devices.dropout_sequence.wrapping_add(1);
        if self.options.fixture.is_some() {
            return;
        }
        self.request(
            "set_device_dropout",
            json!({"enabled": target, "sequence": self.devices.dropout_sequence}),
            None,
            window,
            cx,
        );
    }

    /// Asks the host for the saved dropout records; skipped in fixtures, which
    /// carry their own copy.
    pub(in crate::frontend) fn devices_refresh_dropouts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.options.fixture.is_some() {
            return;
        }
        self.request(
            "device_dropouts",
            json!({}),
            Some("deviceDropouts"),
            window,
            cx,
        );
    }

    fn devices_maybe_read_dropouts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewing =
            dropout_list_viewing(&self.page, self.devices_enabled(), &self.settings_section);
        if viewing {
            if !self.devices.dropouts_viewed {
                self.devices.dropouts_viewed = true;
                self.devices_refresh_dropouts(window, cx);
            }
        } else {
            self.devices.dropouts_viewed = false;
        }
    }

    /// Asks before deleting the saved dropout records, as history deletion does.
    pub(in crate::frontend) fn confirm_clear_device_dropouts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            label("settings.devices.dropout.clearConfirmTitle"),
            label("settings.devices.dropout.clearConfirmBody"),
            label("settings.devices.dropout.clear"),
            true,
            |this, window, cx| {
                this.devices_perform_clear_dropouts(window, cx);
            },
            window,
            cx,
        );
    }

    pub(in crate::frontend) fn devices_perform_clear_dropouts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.options.fixture.is_some() {
            if let Some(value) = self.data.get_mut("deviceDropouts") {
                value["records"] = json!([]);
                value["total"] = json!(0);
            }
            cx.notify();
            return;
        }
        self.ui.busy.insert("clearDeviceDropouts".into());
        self.request("clear_device_dropouts", json!({}), None, window, cx);
    }

    /// Rows of the connection tree as the current filters, search and order
    /// show them.
    pub(in crate::frontend) fn devices_tree_rows(&self) -> Vec<Row> {
        let filters = self.devices.filters();
        build_tree_rows(
            &self.devices.entries,
            self.devices.show_software,
            &filters,
            &self.query,
            &self.sort,
            self.descending,
            &self.devices.tree_collapsed,
        )
    }

    /// Folds or unfolds one tree row. While a search or filter narrows the
    /// list every row with a match below it stays open, as in the process tree.
    pub(in crate::frontend) fn devices_tree_expand(
        &mut self,
        key: &str,
        expand: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if self.page != "devices"
            || self.devices.view != "tree"
            || !self.query.trim().is_empty()
            || self.devices.narrowing()
        {
            return;
        }
        let Some(row) = self
            .rows
            .iter()
            .find(|row| row.key == key && row.expandable)
        else {
            return;
        };
        let expand = expand.unwrap_or(!row.expanded);
        if expand {
            self.devices.tree_collapsed.remove(key);
        } else {
            self.devices.tree_collapsed.insert(key.to_owned());
        }
        self.rebuild_rows(false, cx);
    }

    fn devices_window_visible(&self) -> bool {
        self.host.get_window("main").is_some_and(|window| {
            window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
        })
    }

    fn devices_start_watch(&mut self) {
        if self.options.fixture.is_some() || !self.devices_enabled() {
            return;
        }
        let host = self.host.clone();
        self.devices.try_start_watch(|| {
            crate::dispatch::invoke(&host, "watch_devices", json!({}))
                .map(|_| ())
                .map_err(|error| {
                    error
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| "watchFailed".to_owned())
                })
        });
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

    /// Reads the DriverStore diagnosis for the present devices' active INFs.
    pub(in crate::frontend) fn devices_load_driver_store(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = active_driver_infs(&self.devices.entries);
        self.request(
            "list_driver_store",
            json!({"activeInfs": active}),
            Some("driverStore"),
            window,
            cx,
        );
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
        if !self.devices.view_loaded {
            let view: String = self.prefs.get(DEVICES_VIEW_PREFERENCE, "category".into());
            self.devices.view = if DEVICE_VIEWS.contains(&view.as_str()) {
                view
            } else {
                "category".into()
            };
            self.devices.view_loaded = true;
        }
        self.devices.active_epoch = goodgood_core::standby::active();
        self.devices.seen_standby = true;
        self.devices_sync_dropout(window, cx);
        self.devices.dropouts_viewed = true;
        self.devices_refresh_dropouts(window, cx);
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
                    self.devices.ports = Default::default();
                    self.devices.read_at = Some(now_ms());
                }
            }
            self.devices.failed = false;
            self.devices.unresponsive = false;
            self.devices.read_started = None;
            if self.devices.view == "driverStore" {
                self.devices_load_driver_store(window, cx);
            }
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
        if self.devices.loaded && self.devices.view == "driverStore" {
            self.devices_load_driver_store(window, cx);
        }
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
        self.devices_sync_dropout(window, cx);
        self.devices_maybe_read_dropouts(window, cx);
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
                self.devices_refresh_dropouts(window, cx);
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
                    if self.devices.view == "driverStore" {
                        self.devices_load_driver_store(window, cx);
                    }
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
        self.devices_refresh_dropouts(window, cx);
    }

    pub(in crate::frontend) fn devices_action(
        &mut self,
        action: DevicesAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DevicesAction::Refresh => {
                self.devices_refresh(window, cx);
                self.devices_refresh_dropouts(window, cx);
                if self.devices.loaded && self.devices.view == "driverStore" {
                    self.devices_load_driver_store(window, cx);
                }
            }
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
                self.devices.ports_open = false;
                self.query.clear();
                self.search
                    .update(cx, |search, cx| search.set_value("", window, cx));
                self.queries.insert("devices".into(), String::new());
            }
            DevicesAction::ToggleSoftware(on) => self.devices.show_software = on,
            DevicesAction::SetView(view) => {
                let view = if DEVICE_VIEWS.contains(&view.as_str()) {
                    view
                } else {
                    "category".into()
                };
                if view != self.devices.view {
                    if let Some(key) = self.selected.get("devices").cloned() {
                        match self
                            .devices
                            .translate_selection(&self.devices.view, &view, &key)
                        {
                            Some(translated) => {
                                self.selected.insert("devices".into(), translated);
                            }
                            None => {
                                self.selected.remove("devices");
                            }
                        }
                    }
                    self.devices.view = view;
                    self.prefs.set(DEVICES_VIEW_PREFERENCE, &self.devices.view);
                }
                if self.devices.view == "driverStore" && self.devices.loaded {
                    self.devices_load_driver_store(window, cx);
                }
            }
            DevicesAction::ShowPorts(open) => {
                self.devices.ports_open = open;
                if open {
                    self.selected.remove("devices");
                }
            }
            DevicesAction::SelectEntry(index) => {
                if let Some(key) = self.devices.selection_key_for_entry(index) {
                    self.devices.ports_open = false;
                    self.last_select = None;
                    self.selected.insert("devices".into(), key);
                }
            }
            DevicesAction::SetDropout(on) => {
                self.prefs.set(DEVICE_DROPOUT_PREFERENCE, on);
                self.devices_sync_dropout(window, cx);
                if !on {
                    let total = self
                        .data
                        .get("deviceDropouts")
                        .and_then(|value| value["total"].as_u64());
                    if total != Some(0) {
                        self.ask(
                            label("settings.devices.dropout.confirmTitle"),
                            label("settings.devices.dropout.confirmBody"),
                            label("settings.devices.dropout.confirmDelete"),
                            true,
                            |this, window, cx| this.devices_perform_clear_dropouts(window, cx),
                            window,
                            cx,
                        );
                    }
                } else {
                    self.devices_refresh_dropouts(window, cx);
                }
            }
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
        if !self.devices.begin_save() {
            return;
        }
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
            let result = receiver.recv().await.unwrap_or(Err(Value::Null));
            let _ = this.update_in(cx, |this, _, cx| {
                this.devices.finish_save();
                this.devices_saved(result);
                cx.notify();
            });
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
            self.devices_sync_dropout(window, cx);
            self.pending
                .retain(|_, pending| pending.command != "list_devices");
            let sequence = self.devices.dropout_sequence;
            self.devices = DeviceState::default();
            self.devices.dropout_sequence = sequence;
            self.devices.dropout_sent = Some(false);
            self.data.remove("devices");
            self.data.remove("driverStore");
            self.selected.remove("devices");
            if self.page == "devices" {
                self.act(Action::Page(PAGES[0].0.into()), window, cx);
            }
        } else {
            self.devices_sync_dropout(window, cx);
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
                self.devices.ports = Default::default();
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

    /// The device's right-click menu: tree folding, moving to performance or
    /// logs with evidence, copying its public hardware ID, or opening Device
    /// Manager.
    pub(in crate::frontend) fn device_row_menu(&self, row: &Row) -> Vec<MenuItem> {
        let hardware_id = text(&row.raw, "hardwareId").to_owned();
        let mut items = Vec::new();
        if self.devices.view == "tree" && row.expandable {
            let locked = !self.query.trim().is_empty() || self.devices.narrowing();
            for (expand, name, glyph) in [
                (true, "common.expand", "ChevronDown"),
                (false, "common.collapse", "ChevronRight"),
            ] {
                items.push(
                    MenuItem::new(label(name), Action::TreeExpand(row.key.clone(), expand))
                        .icon(glyph)
                        .disabled(locked || row.expanded == expand),
                );
            }
            items.push(MenuItem::separator());
        }
        if let Some(group) = self.devices.group_for_key(&row.key) {
            let mut moves = Vec::new();
            if let Some(target) = performance_target(group, &self.snapshot["hardware"]) {
                moves.push(
                    MenuItem::new(
                        label("devicesPage.menu.viewInPerformance"),
                        Action::Device(target),
                    )
                    .icon("GaugeIcon"),
                );
            }
            if group.problem && self.logs_enabled() {
                moves.push(
                    MenuItem::new(
                        label("devicesPage.menu.viewInLogs"),
                        Action::Logs(super::logs::LogsAction::Related(
                            label("devicesPage.log.relatedName"),
                            device_log_related(),
                        )),
                    )
                    .icon("NotesIcon"),
                );
            }
            if !moves.is_empty() {
                items.extend(moves);
                items.push(MenuItem::separator());
            }
        }
        items.push(
            MenuItem::new(
                label("devicesPage.menu.copyHardwareId"),
                Action::Copy(hardware_id.clone(), "devicesPage.copyWhat.hardwareId"),
            )
            .icon("CopyIcon")
            .disabled(hardware_id.is_empty()),
        );
        items.push(
            MenuItem::new(
                label("devicesPage.menu.openDeviceManager"),
                Action::Invoke("open_device_manager".into(), json!({})),
            )
            .icon("ExternalLinkIcon"),
        );
        items
    }

    /// The shown device list as copied text, using only public fields.
    pub(in crate::frontend) fn devices_copy_list(&self) -> Option<String> {
        let mut seen = HashSet::new();
        let groups: Vec<&DeviceGroup> = self
            .rows
            .iter()
            .filter(|row| row.section.is_none())
            .filter_map(|row| self.devices.group_for_key(&row.key))
            .filter(|group| seen.insert(group.key.clone()))
            .collect();
        (!groups.is_empty()).then(|| device_copy_text(&groups))
    }

    /// The selected device row as copied text, without its header.
    pub(in crate::frontend) fn devices_copy_selected(&self) -> Option<String> {
        let key = self.selected.get("devices")?;
        self.devices.group_for_key(key).map(device_copy_row)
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
        DEVICES_PREFERENCE, DeviceStatus, PortsSummary, active_driver_infs, build_tree_rows,
        device_copy_row, device_copy_text, device_log_related, devnode_key, dropout_list_viewing,
        group_devices, group_key, hardware_id_copy, link_speed_text, performance_target,
        port_speed_text, ports_in_display_order, ports_summary, system_summary,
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
    use goodgood_core::tr;
    use std::collections::HashSet;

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
            ports: Default::default(),
            read_at: None,
        }
    }

    fn view_from_inventory(inventory: &inventory::Inventory) -> DeviceListView {
        DeviceListView::from_inventory(inventory)
    }

    #[test]
    fn save_attempts_are_serialized_until_finished() {
        let mut state = super::DeviceState::default();
        assert!(state.begin_save());
        assert!(
            !state.begin_save(),
            "a second click is ignored while saving"
        );
        state.finish_save();
        assert!(state.begin_save(), "a finished save releases the guard");
        state.finish_save();
        assert!(
            state.begin_save(),
            "cancellation or failure also releases it"
        );
        state.finish_save();
    }

    #[test]
    fn failed_watch_start_stays_retryable_until_it_succeeds() {
        let mut state = super::DeviceState::default();
        let mut attempts = 0;
        assert!(!state.try_start_watch(|| {
            attempts += 1;
            Err("watchFailed".to_owned())
        }));
        assert!(!state.watch_active);
        assert_eq!(attempts, 1);
        assert!(state.try_start_watch(|| {
            attempts += 1;
            Ok(())
        }));
        assert!(state.watch_active);
        assert_eq!(attempts, 2);
        let called = std::cell::Cell::new(false);
        assert!(!state.try_start_watch(|| {
            called.set(true);
            Ok(())
        }));
        assert!(!called.get(), "an active watch is not started twice");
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
    fn link_notices_distinguish_partial_unavailable_and_complete() {
        let mut state = super::DeviceState {
            links: LinkReadStatus::Complete,
            ..Default::default()
        };
        assert_eq!(state.links_notice_key(), None);
        state.links = LinkReadStatus::Partial;
        let partial = state.links_notice_key().expect("partial notice");
        state.links = LinkReadStatus::Unavailable;
        let unavailable = state.links_notice_key().expect("unavailable notice");
        assert_ne!(partial, unavailable);
        assert_ne!(label(partial), label(unavailable));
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
    fn usb_speeds_use_the_low_speed_wording() {
        assert_eq!(
            link_speed_text(Some(LinkSpeed::Usb { mbps: 1 })),
            label("devicesPage.link.usbLow")
        );
        assert_ne!(
            label("devicesPage.link.usbLow"),
            tr!("devicesPage.link.mbps", speed = 1)
        );
        assert_eq!(
            link_speed_text(Some(LinkSpeed::Usb { mbps: 12 })),
            tr!("devicesPage.link.mbps", speed = 12)
        );
        assert_eq!(
            link_speed_text(Some(LinkSpeed::Usb { mbps: 480 })),
            tr!("devicesPage.link.mbps", speed = 480)
        );
        assert_eq!(
            link_speed_text(Some(LinkSpeed::Usb { mbps: 5_000 })),
            tr!("devicesPage.link.gbps", speed = 5)
        );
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
        let hardware = value["snapshot"]["hardware"].clone();
        let groups = group_devices(&view.devices);
        let default_report = crate::commands::devices::report_from_view(&view, false, 0);
        let all_report = crate::commands::devices::report_from_view(&view, true, 0);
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
        assert_eq!(state.devnode_count(), 13);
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
        assert_eq!(state.ports.connectors.len(), 6);
        assert_eq!(state.ports.empty, 3);
        assert_eq!(state.ports.unconfirmed, 1);
        assert_eq!(state.device_count(), 10);
        assert_eq!(state.total_items(), 10);
        assert_eq!(state.device_count(), default_report.summary.included);
        assert_eq!(default_report.devices.len(), state.device_count());
        assert_eq!(default_report.summary.total, state.groups.len());
        assert_eq!(
            default_report.summary.excluded_software,
            state.hidden_software()
        );
        assert_eq!(
            all_report.summary.included,
            state.groups.len(),
            "including software groups matches every screen group"
        );
        assert_eq!(all_report.devices.len(), state.groups.len());
        let hub_key = devnode_key(r"USB\VID_0009&PID_0010\MOCKHUB0001");
        let rows = build_tree_rows(
            &state.entries,
            false,
            &[("software", "hide".into())],
            "",
            "name",
            false,
            &HashSet::new(),
        );
        assert!(rows.iter().any(|row| row.key == hub_key && row.expanded));
        assert!(rows.iter().any(|row| row.depth == 1));
        assert!(rows.iter().any(|row| row.raw["dim"] == false));
        let targets: std::collections::BTreeSet<String> = state
            .groups
            .iter()
            .filter_map(|group| performance_target(group, &hardware))
            .collect();
        assert!(targets.contains("disk:0"));
        assert!(targets.contains("gpu:7001"));
        assert!(targets.contains("nic:1"));
        let dropouts: crate::commands::devices::DropoutListView =
            serde_json::from_value(value["deviceDropouts"].clone()).unwrap();
        assert_eq!(dropouts.records.len(), 3);
        assert_eq!(dropouts.total, 3);
    }

    #[test]
    fn new_device_page_and_settings_keys_exist_in_every_language() {
        let page_keys = [
            "view.category",
            "view.tree",
            "figure.ports",
            "figure.portsNote",
            "figure.portsUnconfirmed",
            "ports.title",
            "ports.description",
            "ports.unread",
            "ports.unreadNote",
            "ports.emptyCount",
            "ports.unconfirmed",
            "ports.unconfirmedTag",
            "ports.location",
            "ports.supported",
            "ports.speed11",
            "ports.speed20",
            "ports.speed3",
            "ports.typeC",
            "ports.yes",
            "ports.no",
            "ports.state",
            "ports.emptyState",
            "ports.inUse",
            "ports.internal",
            "ports.device",
            "ports.noDevice",
            "ports.unknownDevice",
            "dropout.title",
            "dropout.heading",
            "dropout.off",
            "dropout.openSettings",
            "dropout.empty",
            "dropout.gap",
            "dropout.unknownModel",
            "dropout.replugNote",
            "linksUnavailable",
            "link.usbLow",
            "status.problemBelow",
            "menu.viewInPerformance",
            "menu.viewInLogs",
            "log.relatedName",
            "detail.viewInPerformance",
            "detail.viewInLogs",
        ];
        let settings_keys = [
            "devices.dropout.title",
            "devices.dropout.desc",
            "devices.dropout.clear",
            "devices.dropout.clearConfirmTitle",
            "devices.dropout.clearConfirmBody",
            "devices.dropout.cleared",
            "devices.dropout.clearError",
            "devices.dropout.error",
            "devices.dropout.confirmTitle",
            "devices.dropout.confirmBody",
            "devices.dropout.confirmDelete",
        ];
        let placeholders = |value: &str| -> std::collections::BTreeSet<String> {
            let mut found = std::collections::BTreeSet::new();
            let mut rest = value;
            while let Some(start) = rest.find('{') {
                let after = &rest[start + 1..];
                let Some(end) = after.find('}') else {
                    break;
                };
                found.insert(after[..end].to_owned());
                rest = &after[end + 1..];
            }
            found
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../locales");
        let lookup = |catalog: &serde_json::Value, key: &str| -> String {
            key.split('.')
                .try_fold(catalog, |value, part| value.get(part))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("missing key {key}"))
        };
        let source_page: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("ko-KR/devicesPage.json")).unwrap(),
        )
        .unwrap();
        let source_settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("ko-KR/settings.json")).unwrap(),
        )
        .unwrap();
        for locale in [
            "ko-KR", "en-US", "es-ES", "de-DE", "ja-JP", "fr-FR", "ru-RU",
        ] {
            let page: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(root.join(locale).join("devicesPage.json")).unwrap(),
            )
            .unwrap();
            let settings: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(root.join(locale).join("settings.json")).unwrap(),
            )
            .unwrap();
            for key in page_keys {
                let value = lookup(&page, key);
                assert!(!value.is_empty(), "{locale} devicesPage {key} is empty");
                assert_eq!(
                    placeholders(&value),
                    placeholders(&lookup(&source_page, key)),
                    "{locale} devicesPage {key} placeholders"
                );
            }
            for key in settings_keys {
                let value = lookup(&settings, key);
                assert!(!value.is_empty(), "{locale} settings {key} is empty");
                assert_eq!(
                    placeholders(&value),
                    placeholders(&lookup(&source_settings, key)),
                    "{locale} settings {key} placeholders"
                );
            }
        }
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
            ports: Default::default(),
            read_at: None,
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
                grouped: false,
                collapsed_groups: Vec::new(),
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

    fn named(
        group: u32,
        id: &str,
        parent: Option<&str>,
        software: bool,
        kind: DeviceKind,
        name: &str,
    ) -> DeviceEntry {
        let mut raw = core_device(group, kind, DeviceBus::Usb);
        raw.instance_id = inventory::private_text(id.to_owned());
        raw.parent = parent.map(|value| inventory::private_text(value.to_owned()));
        raw.software = software;
        raw.display_name = Some(inventory::private_text(name.to_owned()));
        raw.description = Some(name.to_owned());
        entry_from_core(raw)
    }

    #[test]
    fn tree_rows_fold_unfold_and_hide_software_with_lifted_children() {
        let root_id = r"TEST\ROOT\1";
        let child_id = r"TEST\CHILD\2";
        let software_id = r"TEST\SOFTWARE\3";
        let leaf_id = r"TEST\LEAF\4";
        let entries = vec![
            named(1, root_id, None, false, DeviceKind::Hub, "A Root Hub"),
            named(
                2,
                child_id,
                Some(root_id),
                false,
                DeviceKind::Mouse,
                "B Child Mouse",
            ),
            named(3, software_id, None, true, DeviceKind::Other, "C Software"),
            named(
                4,
                leaf_id,
                Some(software_id),
                false,
                DeviceKind::Keyboard,
                "Z Leaf",
            ),
        ];
        let root_key = devnode_key(root_id);
        let child_key = devnode_key(child_id);
        let software_key = devnode_key(software_id);
        let leaf_key = devnode_key(leaf_id);
        let all_open = build_tree_rows(
            &entries,
            false,
            &[("software", "hide".into())],
            "",
            "name",
            false,
            &HashSet::new(),
        );
        assert_eq!(
            all_open
                .iter()
                .map(|row| row.key.as_str())
                .collect::<Vec<_>>(),
            [root_key.as_str(), child_key.as_str(), leaf_key.as_str()]
        );
        assert!(all_open[0].expandable && all_open[0].expanded);
        assert_eq!(all_open[1].depth, 1);
        let folded = build_tree_rows(
            &entries,
            false,
            &[("software", "hide".into())],
            "",
            "name",
            false,
            &HashSet::from([root_key.clone()]),
        );
        assert_eq!(
            folded
                .iter()
                .map(|row| row.key.as_str())
                .collect::<Vec<_>>(),
            [root_key.as_str(), leaf_key.as_str()]
        );
        assert!(folded[0].expandable && !folded[0].expanded);
        assert_eq!(folded[1].depth, 0);
        let unfolded = build_tree_rows(
            &entries,
            false,
            &[("software", "hide".into())],
            "",
            "name",
            false,
            &HashSet::new(),
        );
        assert_eq!(
            unfolded
                .iter()
                .map(|row| row.key.as_str())
                .collect::<Vec<_>>(),
            [root_key.as_str(), child_key.as_str(), leaf_key.as_str()]
        );
        assert!(unfolded[0].expanded);
        assert_eq!(unfolded[1].depth, 1);
        let shown = build_tree_rows(
            &entries,
            true,
            &[("software", "show".into())],
            "",
            "name",
            false,
            &HashSet::new(),
        );
        assert!(shown.iter().any(|row| row.key == software_key));
        let child = shown.iter().find(|row| row.key == leaf_key).unwrap();
        assert_eq!(child.depth, 1);
        assert_eq!(
            shown
                .iter()
                .find(|row| row.key == software_key)
                .unwrap()
                .depth,
            0
        );
    }

    #[test]
    fn collapsed_tree_row_reports_a_problem_below_it() {
        let root_id = r"TEST\ROOT\1";
        let child_id = r"TEST\CHILD\2";
        let mut child = named(
            2,
            child_id,
            Some(root_id),
            false,
            DeviceKind::Mouse,
            "Broken Mouse",
        );
        child.device.problem_code = Some(28);
        child.problem = Some(ProblemView {
            code: 28,
            meaning_key: "devices.problem.28.meaning".into(),
            check_key: "devices.problem.28.check".into(),
            is_error: true,
            is_disabled: false,
        });
        let entries = vec![
            named(1, root_id, None, false, DeviceKind::Hub, "A Root Hub"),
            child,
        ];
        let root_key = devnode_key(root_id);
        let rows = build_tree_rows(
            &entries,
            false,
            &[("software", "hide".into())],
            "",
            "name",
            false,
            &HashSet::from([root_key.clone()]),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, root_key);
        assert_eq!(rows[0].raw["problemBelow"], 1);
        // Expanding the row clears the collapsed summary.
        let open = build_tree_rows(
            &entries,
            false,
            &[("software", "hide".into())],
            "",
            "name",
            false,
            &HashSet::new(),
        );
        assert!(open.iter().all(|row| row.raw.get("problemBelow").is_none()));
    }

    #[test]
    fn tree_rows_keep_matches_with_dimmed_ancestors_and_filter_children() {
        let root_id = r"TEST\ROOT\1";
        let child_id = r"TEST\CHILD\2";
        let sibling_id = r"TEST\SIBLING\3";
        let entries = vec![
            named(1, root_id, None, false, DeviceKind::Hub, "Root Hub"),
            named(
                2,
                child_id,
                Some(root_id),
                false,
                DeviceKind::Storage,
                "Matching Disk",
            ),
            named(
                3,
                sibling_id,
                Some(root_id),
                false,
                DeviceKind::Mouse,
                "Other Mouse",
            ),
        ];
        let root_key = devnode_key(root_id);
        let child_key = devnode_key(child_id);
        let searched = build_tree_rows(
            &entries,
            false,
            &[("software", "hide".into())],
            "Matching",
            "name",
            false,
            &Default::default(),
        );
        assert_eq!(
            searched
                .iter()
                .map(|row| row.key.as_str())
                .collect::<Vec<_>>(),
            [root_key.as_str(), child_key.as_str()]
        );
        assert!(searched[0].expanded);
        assert!(searched[0].raw["dim"].as_bool().unwrap());
        assert!(!searched[1].raw["dim"].as_bool().unwrap());
        let filtered = build_tree_rows(
            &entries,
            false,
            &[("kind", "storage".into())],
            "",
            "name",
            false,
            &Default::default(),
        );
        assert_eq!(
            filtered
                .iter()
                .map(|row| row.key.as_str())
                .collect::<Vec<_>>(),
            [root_key.as_str(), child_key.as_str()]
        );
        assert!(filtered[0].raw["dim"].as_bool().unwrap());
    }

    #[test]
    fn switching_the_layout_keeps_the_same_device_selected() {
        let first_id = r"TEST\MOUSE\1";
        let second_id = r"TEST\MOUSE\2";
        let entries = vec![
            named(1, first_id, None, false, DeviceKind::Mouse, "Mouse"),
            named(
                1,
                second_id,
                None,
                false,
                DeviceKind::Mouse,
                "Mouse Interface",
            ),
        ];
        let mut state = super::DeviceState::default();
        state.install(list_view(entries));
        let category_key = group_key(&state.entries[..1]);
        assert_eq!(state.groups[0].key, category_key);
        let tree_key = state
            .translate_selection("category", "tree", &category_key)
            .expect("tree key");
        assert_eq!(tree_key, devnode_key(first_id));
        assert_eq!(
            state.translate_selection("tree", "category", &tree_key),
            Some(category_key)
        );
        // A single-entry group keeps one key in both layouts.
        let mut one = super::DeviceState::default();
        one.install(list_view(vec![named(
            9,
            r"TEST\ONE\9",
            None,
            false,
            DeviceKind::Keyboard,
            "Keyboard",
        )]));
        assert_eq!(
            one.translate_selection("category", "tree", &one.groups[0].key),
            Some(one.groups[0].key.clone())
        );
    }

    #[test]
    fn empty_usb_ports_have_a_value_unconfirmed_and_unread_state() {
        let connector = |confirmed| goodgood_core::devices::ports::UsbConnector {
            hub: 0,
            port: 1,
            companion_hub: None,
            companion_port: None,
            maximum: Some(LinkSpeed::Usb { mbps: 5_000 }),
            type_c: false,
            user_connectable: true,
            in_use: false,
            device: None,
            confirmed,
        };
        let ports = |connectors, empty, unconfirmed| goodgood_core::devices::ports::UsbPorts {
            connectors,
            empty,
            unconfirmed,
        };
        assert_eq!(
            ports_summary(
                &ports(vec![connector(true)], 2, 0),
                LinkReadStatus::Complete
            ),
            PortsSummary::Known {
                empty: 2,
                unconfirmed: 0
            }
        );
        assert_eq!(
            ports_summary(
                &ports(vec![connector(true), connector(false)], 2, 1),
                LinkReadStatus::Partial
            ),
            PortsSummary::Known {
                empty: 2,
                unconfirmed: 1
            }
        );
        assert_eq!(
            ports_summary(&ports(Vec::new(), 0, 0), LinkReadStatus::Unavailable),
            PortsSummary::Unread
        );
        assert_eq!(
            ports_summary(&ports(Vec::new(), 0, 0), LinkReadStatus::Complete),
            PortsSummary::Unread
        );
        assert_eq!(
            port_speed_text(Some(LinkSpeed::Usb { mbps: 5_000 })),
            label("devicesPage.ports.speed3")
        );
        assert_eq!(
            port_speed_text(Some(LinkSpeed::Usb { mbps: 480 })),
            label("devicesPage.ports.speed20")
        );
        assert_eq!(
            port_speed_text(Some(LinkSpeed::Usb { mbps: 12 })),
            label("devicesPage.ports.speed11")
        );
        assert_eq!(port_speed_text(None), label("devicesPage.link.notReported"));
    }

    #[test]
    fn dropout_records_are_read_only_while_a_relevant_view_is_open() {
        assert!(dropout_list_viewing("devices", true, "rules"));
        assert!(!dropout_list_viewing("devices", false, "language"));
        assert!(dropout_list_viewing("settings", false, "language"));
        assert!(!dropout_list_viewing("settings", true, "rules"));
        assert!(!dropout_list_viewing("processes", true, "language"));
    }

    #[test]
    fn empty_usb_ports_are_listed_before_ports_in_use() {
        let connector = |port, in_use| goodgood_core::devices::ports::UsbConnector {
            hub: 0,
            port,
            companion_hub: None,
            companion_port: None,
            maximum: None,
            type_c: false,
            user_connectable: true,
            in_use,
            device: None,
            confirmed: true,
        };
        let connectors = vec![
            connector(1, true),
            connector(2, false),
            connector(3, true),
            connector(4, false),
        ];
        let ordered: Vec<u32> = ports_in_display_order(&connectors)
            .into_iter()
            .map(|connector| connector.port)
            .collect();
        assert_eq!(ordered, [2, 4, 1, 3]);
    }

    #[test]
    fn performance_links_a_device_only_on_matching_numbers_or_identifiers() {
        let hardware = serde_json::json!({
            "disks": [
                {"info": {"index": 0, "model": "Same Disk"}},
                {"info": {"index": 1, "model": "Same Disk"}},
            ],
            "gpus": [{"info": {"id": "7001"}}],
            "nics": [{"info": {"id": "1"}}],
        });
        let target = |entry: DeviceEntry| {
            let groups = group_devices(&[entry]);
            performance_target(&groups[0], &hardware)
        };
        // Two disks with the same name are not linked by name alone.
        let mut disk = named(
            1,
            r"SCSI\DISK\ONE",
            None,
            false,
            DeviceKind::Storage,
            "Same Disk",
        );
        assert_eq!(target(disk.clone()), None);
        disk.device.disk_number = Some(1);
        assert_eq!(target(disk.clone()), Some("disk:1".into()));
        disk.device.disk_number = Some(7);
        assert_eq!(target(disk), None);

        let mut gpu = named(
            2,
            r"PCI\VEN_1&DEV_2\ONE",
            None,
            false,
            DeviceKind::Graphics,
            "Graphics",
        );
        assert_eq!(target(gpu.clone()), None);
        gpu.device.adapter_luid = Some("7001".into());
        assert_eq!(target(gpu.clone()), Some("gpu:7001".into()));
        gpu.device.adapter_luid = Some("9999".into());
        assert_eq!(target(gpu), None);

        let mut nic = named(
            3,
            r"USB\VID_1&PID_2\ONE",
            None,
            false,
            DeviceKind::Network,
            "Network",
        );
        assert_eq!(target(nic.clone()), None);
        nic.device.interface_id = Some("1".into());
        assert_eq!(target(nic.clone()), Some("nic:1".into()));
        nic.device.interface_id = Some("2".into());
        assert_eq!(target(nic), None);
    }

    #[test]
    fn device_logs_conditions_match_install_and_driver_events_only() {
        use goodgood_core::event_log::{Audit, Event, Level};
        let event = |channel: &str, provider: &str, id: u16| Event {
            record: 1,
            time: 0,
            id,
            level: Level::Information,
            audit: Some(Audit::Success),
            channel: channel.into(),
            provider: provider.into(),
            data: Box::from(""),
            file: None,
        };
        let related = device_log_related();
        assert!(related.subject.is_none());
        for admitted in [
            event("System", "Microsoft-Windows-UserPnp", 20001),
            event("System", "Microsoft-Windows-UserPnp", 20003),
            event("System", "Microsoft-Windows-Kernel-PnP", 410),
            event("System", "Microsoft-Windows-Kernel-PnP", 411),
            event("System", "Service Control Manager", 7000),
            event("System", "Service Control Manager", 7031),
            event("System", "Service Control Manager", 7046),
        ] {
            assert!(related.admits(&admitted), "{admitted:?}");
        }
        for rejected in [
            event("Application", "Microsoft-Windows-UserPnp", 20001),
            event("System", "Other Provider", 20001),
            event("System", "Microsoft-Windows-UserPnp", 20004),
            event("System", "Microsoft-Windows-Kernel-PnP", 412),
            event("System", "Service Control Manager", 7047),
        ] {
            assert!(!related.admits(&rejected), "{rejected:?}");
        }
    }

    #[test]
    fn active_driver_infs_are_lowercased_deduplicated_and_sorted() {
        let mut first = device(1, DeviceKind::Other, DeviceBus::Usb);
        first.device.driver = Some(goodgood_core::devices::DriverInfo {
            inf: Some("OEM12.INF".into()),
            ..Default::default()
        });
        let mut second = device(2, DeviceKind::Other, DeviceBus::Usb);
        second.device.driver = Some(goodgood_core::devices::DriverInfo {
            inf: Some("oem12.inf".into()),
            ..Default::default()
        });
        let mut third = device(3, DeviceKind::Other, DeviceBus::Usb);
        third.device.driver = Some(goodgood_core::devices::DriverInfo {
            inf: Some("display.inf".into()),
            ..Default::default()
        });
        let fourth = device(4, DeviceKind::Other, DeviceBus::Usb);
        assert_eq!(
            active_driver_infs(&[first, second, third, fourth]),
            ["display.inf", "oem12.inf"]
        );
    }
}
