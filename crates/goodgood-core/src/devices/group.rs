//! Physical device groups shared by the device page, saved reports and the
//! console.
//!
//! A physical device can expose several devnodes (for example a mouse with a
//! keyboard interface). All consumers group those devnodes by
//! [`Device::group`](super::Device::group) and pick the same representative
//! devnode, name, driver, link, judgment and problem so their rows and counts
//! agree.

use super::inventory::{ListedDevice, ProblemInfo};
use super::judge::{Judgment, Outcome};
use super::{DeviceBus, DeviceCategory, DeviceKind, DeviceLink, DriverInfo};

/// The status of one physical device group as the page and report show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStatus {
    Problem,
    Disabled,
    Slow,
    Normal,
    Unknown,
}

/// The devnode fields needed to group devices and choose a representative.
pub trait GroupMember {
    fn group_id(&self) -> u32;
    fn software(&self) -> bool;
    fn display_name(&self) -> Option<&str>;
    fn description(&self) -> Option<&str>;
    fn manufacturer(&self) -> Option<&str>;
    fn hardware_id(&self) -> Option<&str>;
    fn kind(&self) -> DeviceKind;
    fn bus(&self) -> DeviceBus;
    fn link(&self) -> Option<DeviceLink>;
    fn driver(&self) -> Option<&DriverInfo>;
    fn problem_code(&self) -> Option<u32>;
    fn error_problem_code(&self) -> Option<u32>;
    fn disabled_problem_code(&self) -> Option<u32>;
    fn judgment(&self) -> Option<Judgment>;
    fn hidden_by_default(&self) -> bool;
}

impl GroupMember for ListedDevice {
    fn group_id(&self) -> u32 {
        self.device.group
    }

    fn software(&self) -> bool {
        self.device.software
    }

    fn display_name(&self) -> Option<&str> {
        self.device
            .display_name
            .as_ref()
            .map(super::PrivateText::as_str)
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

    fn driver(&self) -> Option<&DriverInfo> {
        self.device.driver.as_ref()
    }

    fn problem_code(&self) -> Option<u32> {
        self.device.problem_code
    }

    fn error_problem_code(&self) -> Option<u32> {
        self.problem
            .filter(|problem| problem.is_error)
            .map(|problem| problem.code)
    }

    fn disabled_problem_code(&self) -> Option<u32> {
        self.problem
            .filter(|problem| problem.is_disabled)
            .map(|problem| problem.code)
    }

    fn judgment(&self) -> Option<Judgment> {
        self.judgment
    }

    fn hidden_by_default(&self) -> bool {
        ListedDevice::hidden_by_default(self)
    }
}

/// The shared chosen values for one physical device group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupSelection {
    /// Index of the representative devnode in the group's member slice.
    pub representative: usize,
    pub kind: DeviceKind,
    pub category: DeviceCategory,
    pub bus: DeviceBus,
    /// Representative-friendly name for the screen only; it can be private.
    pub name: Option<String>,
    pub description: Option<String>,
    pub manufacturer: Option<String>,
    pub hardware_id: Option<String>,
    pub driver: Option<DriverInfo>,
    pub link: Option<DeviceLink>,
    pub judgment: Option<Judgment>,
    pub error_problem_codes: Vec<u32>,
    pub disabled_problem_code: Option<u32>,
    pub problem_code: Option<u32>,
    pub problem: bool,
    pub disabled: bool,
    pub slow: bool,
    pub software: bool,
    pub hidden_by_default: bool,
    pub status: GroupStatus,
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn link_score(link: &DeviceLink) -> u8 {
    u8::from(link.current.is_some()) + u8::from(link.maximum.is_some())
}

fn outcome_severity(outcome: Outcome) -> u8 {
    match outcome {
        Outcome::Problem => 2,
        Outcome::Note => 1,
        Outcome::NotJudged => 0,
    }
}

fn representative_index<M: GroupMember + ?Sized>(members: &[&M]) -> usize {
    let score = |member: &&M| {
        let software = member.software();
        let display = nonempty(member.display_name()).is_some();
        let description = nonempty(member.description()).is_some();
        let hardware = member.hardware_id().is_some();
        (i32::from(!software) << 3)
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

/// Splits items into physical device groups by `group_id`, preserving the
/// input order of both groups and members. Values are indices into `items`.
pub fn group_indices<M: GroupMember>(items: &[M]) -> Vec<Vec<usize>> {
    let mut ids: Vec<u32> = Vec::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let id = item.group_id();
        if let Some(position) = ids.iter().position(|known| *known == id) {
            groups[position].push(index);
        } else {
            ids.push(id);
            groups.push(vec![index]);
        }
    }
    groups
}

/// Chooses the representative devnode and group-level values for one group.
pub fn select_group<M: GroupMember + ?Sized>(members: &[&M]) -> GroupSelection {
    let representative = representative_index(members);
    let primary = members[representative];
    let error_problem_codes = {
        let mut codes = Vec::new();
        for code in members
            .iter()
            .filter_map(|member| member.error_problem_code())
        {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        codes
    };
    let disabled_problem_code = members
        .iter()
        .find_map(|member| member.disabled_problem_code());
    let problem = !error_problem_codes.is_empty();
    let disabled = !problem && disabled_problem_code.is_some();
    let judgment = {
        let mut worst: Option<Judgment> = None;
        for judgment in members.iter().filter_map(|member| member.judgment()) {
            let replace = worst.is_none_or(|current| {
                outcome_severity(judgment.outcome) > outcome_severity(current.outcome)
            });
            if replace {
                worst = Some(judgment);
            }
        }
        worst
    };
    let slow = judgment.is_some_and(|judgment| judgment.outcome == Outcome::Problem);
    let status = if problem {
        GroupStatus::Problem
    } else if disabled {
        GroupStatus::Disabled
    } else if slow {
        GroupStatus::Slow
    } else if members
        .iter()
        .any(|member| member.problem_code() == Some(0))
    {
        GroupStatus::Normal
    } else {
        GroupStatus::Unknown
    };
    let first_description = members
        .iter()
        .find_map(|member| nonempty(member.description()).map(str::to_owned));
    let first_manufacturer = members
        .iter()
        .find_map(|member| nonempty(member.manufacturer()).map(str::to_owned));
    let first_hardware_id = members
        .iter()
        .find_map(|member| member.hardware_id().map(str::to_owned));
    let description = nonempty(primary.description())
        .map(str::to_owned)
        .or(first_description);
    let manufacturer = nonempty(primary.manufacturer())
        .map(str::to_owned)
        .or(first_manufacturer);
    let hardware_id = primary
        .hardware_id()
        .map(str::to_owned)
        .or(first_hardware_id);
    let name = nonempty(primary.display_name())
        .or(nonempty(primary.description()))
        .or(nonempty(primary.hardware_id()))
        .map(str::to_owned);
    let bus = members
        .iter()
        .map(|member| member.bus())
        .find(|bus| *bus != DeviceBus::Other)
        .unwrap_or(DeviceBus::Other);
    let link = members
        .iter()
        .filter_map(|member| member.link())
        .max_by_key(link_score);
    let driver = primary
        .driver()
        .cloned()
        .or_else(|| members.iter().find_map(|member| member.driver().cloned()));
    let kind = primary.kind();
    GroupSelection {
        representative,
        kind,
        category: kind.category(),
        bus,
        name,
        description,
        manufacturer,
        hardware_id,
        driver,
        link,
        judgment,
        error_problem_codes,
        disabled_problem_code,
        problem_code: primary.problem_code(),
        problem,
        disabled,
        slow,
        software: members.iter().all(|member| member.software()),
        hidden_by_default: members.iter().all(|member| member.hidden_by_default()),
        status,
    }
}

/// One grouped physical device from the shared inventory: member indices into
/// the input list plus the shared selection.
pub struct ListedGroup {
    pub members: Vec<usize>,
    pub selection: GroupSelection,
}

/// Groups the shared inventory like the screen and selects each group's
/// representative values.
pub fn group_listed(devices: &[ListedDevice]) -> Vec<ListedGroup> {
    group_indices(devices)
        .into_iter()
        .map(|members| {
            let refs: Vec<&ListedDevice> = members.iter().map(|&index| &devices[index]).collect();
            let selection = select_group(&refs);
            ListedGroup { members, selection }
        })
        .collect()
}

/// Resolves the selected problem of a group the same way both the page and the
/// saved report do: an error code first, then a disabled code.
pub fn group_problem(selection: &GroupSelection) -> Option<ProblemInfo> {
    let code = selection
        .error_problem_codes
        .first()
        .copied()
        .or(selection.disabled_problem_code)?;
    super::inventory::problem_info(code)
}
