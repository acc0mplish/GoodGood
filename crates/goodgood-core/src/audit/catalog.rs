//! The KISA 2026 item table: identity only. Titles and criteria are interface
//! text and live in `locales/*/audit.json` under the item's number.

use super::{Area, Grade, Profile, Severity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub id: &'static str,
    pub area: Area,
    pub severity: Severity,
    pub grade: Grade,
}

const fn item(id: &'static str, area: Area, severity: Severity, grade: Grade) -> Item {
    Item {
        id,
        area,
        severity,
        grade,
    }
}

/// Windows Server items. W-47 is High in the guide's list and Low on its own
/// page; the list's value is used.
#[rustfmt::skip]
pub const SERVER: [Item; 64] = [
    item("W-01", Area::Account, Severity::High, Grade::Guide),
    item("W-02", Area::Account, Severity::High, Grade::Approve),
    item("W-03", Area::Account, Severity::High, Grade::Guide),
    item("W-04", Area::Account, Severity::High, Grade::Approve),
    item("W-05", Area::Account, Severity::High, Grade::Approve),
    item("W-06", Area::Account, Severity::High, Grade::Guide),
    item("W-07", Area::Account, Severity::Medium, Grade::Approve),
    item("W-08", Area::Account, Severity::Medium, Grade::Approve),
    item("W-09", Area::Account, Severity::High, Grade::Approve),
    item("W-10", Area::Account, Severity::Medium, Grade::Auto),
    item("W-11", Area::Account, Severity::Medium, Grade::Impact),
    item("W-12", Area::Account, Severity::Medium, Grade::Approve),
    item("W-13", Area::Account, Severity::Medium, Grade::Auto),
    item("W-14", Area::Account, Severity::Medium, Grade::Guide),
    item("W-15", Area::Service, Severity::High, Grade::Approve),
    item("W-16", Area::Service, Severity::High, Grade::Impact),
    item("W-17", Area::Service, Severity::High, Grade::Impact),
    item("W-18", Area::Service, Severity::High, Grade::Approve),
    item("W-19", Area::Service, Severity::High, Grade::Guide),
    item("W-20", Area::Service, Severity::High, Grade::Impact),
    item("W-21", Area::Service, Severity::High, Grade::Impact),
    item("W-22", Area::Service, Severity::High, Grade::Impact),
    item("W-23", Area::Service, Severity::High, Grade::Impact),
    item("W-24", Area::Service, Severity::High, Grade::Impact),
    item("W-25", Area::Service, Severity::High, Grade::Guide),
    item("W-26", Area::Service, Severity::High, Grade::Guide),
    item("W-27", Area::Service, Severity::High, Grade::Guide),
    item("W-28", Area::Service, Severity::Medium, Grade::Auto),
    item("W-29", Area::Service, Severity::Medium, Grade::Impact),
    item("W-30", Area::Service, Severity::Medium, Grade::Impact),
    item("W-31", Area::Service, Severity::Medium, Grade::Impact),
    item("W-32", Area::Service, Severity::Medium, Grade::Guide),
    item("W-33", Area::Service, Severity::Low, Grade::Guide),
    item("W-34", Area::Service, Severity::Medium, Grade::Approve),
    item("W-35", Area::Service, Severity::Medium, Grade::Guide),
    item("W-36", Area::Service, Severity::Medium, Grade::Impact),
    item("W-37", Area::Service, Severity::Medium, Grade::Guide),
    item("W-38", Area::Patch, Severity::High, Grade::Guide),
    item("W-39", Area::Patch, Severity::High, Grade::Guide),
    item("W-40", Area::Log, Severity::Medium, Grade::Auto),
    item("W-41", Area::Log, Severity::Medium, Grade::Approve),
    item("W-42", Area::Log, Severity::Low, Grade::Auto),
    item("W-43", Area::Log, Severity::Medium, Grade::Impact),
    item("W-44", Area::Security, Severity::High, Grade::Impact),
    item("W-45", Area::Security, Severity::High, Grade::Guide),
    item("W-46", Area::Security, Severity::High, Grade::Impact),
    item("W-47", Area::Security, Severity::High, Grade::Impact),
    item("W-48", Area::Security, Severity::High, Grade::Auto),
    item("W-49", Area::Security, Severity::High, Grade::Impact),
    item("W-50", Area::Security, Severity::High, Grade::Auto),
    item("W-51", Area::Security, Severity::High, Grade::Approve),
    item("W-52", Area::Security, Severity::High, Grade::Approve),
    item("W-53", Area::Security, Severity::High, Grade::Guide),
    item("W-54", Area::Security, Severity::Medium, Grade::Approve),
    item("W-55", Area::Security, Severity::Medium, Grade::Auto),
    item("W-56", Area::Security, Severity::Medium, Grade::Impact),
    item("W-57", Area::Security, Severity::Low, Grade::Approve),
    item("W-58", Area::Security, Severity::Medium, Grade::Impact),
    item("W-59", Area::Security, Severity::Medium, Grade::Impact),
    item("W-60", Area::Security, Severity::Medium, Grade::Impact),
    item("W-61", Area::Security, Severity::Medium, Grade::Guide),
    item("W-62", Area::Security, Severity::Medium, Grade::Guide),
    item("W-63", Area::Security, Severity::Medium, Grade::Guide),
    item("W-64", Area::Security, Severity::Medium, Grade::Impact),
];

#[rustfmt::skip]
pub const PC: [Item; 18] = [
    item("PC-01", Area::Account, Severity::High, Grade::Approve),
    item("PC-02", Area::Account, Severity::High, Grade::Approve),
    item("PC-03", Area::Account, Severity::Medium, Grade::Auto),
    item("PC-04", Area::Service, Severity::High, Grade::Impact),
    item("PC-05", Area::Service, Severity::High, Grade::Approve),
    item("PC-06", Area::Service, Severity::High, Grade::Guide),
    item("PC-07", Area::Service, Severity::Medium, Grade::Guide),
    item("PC-08", Area::Service, Severity::Medium, Grade::Guide),
    item("PC-09", Area::Service, Severity::Low, Grade::Impact),
    item("PC-10", Area::Patch, Severity::High, Grade::Guide),
    item("PC-11", Area::Patch, Severity::High, Grade::Guide),
    item("PC-12", Area::Security, Severity::Medium, Grade::Approve),
    item("PC-13", Area::Security, Severity::High, Grade::Guide),
    item("PC-14", Area::Security, Severity::High, Grade::Guide),
    item("PC-15", Area::Security, Severity::High, Grade::Impact),
    item("PC-16", Area::Security, Severity::High, Grade::Impact),
    item("PC-17", Area::Security, Severity::High, Grade::Auto),
    item("PC-18", Area::Security, Severity::Medium, Grade::Approve),
];

pub fn items(profile: Profile) -> &'static [Item] {
    match profile {
        Profile::Server => &SERVER,
        Profile::Pc => &PC,
    }
}

pub fn find(id: &str) -> Option<&'static Item> {
    SERVER.iter().chain(&PC).find(|item| item.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_consecutive() {
        for (items, prefix) in [(&SERVER[..], "W"), (&PC[..], "PC")] {
            for (index, item) in items.iter().enumerate() {
                assert_eq!(item.id, format!("{prefix}-{:02}", index + 1));
            }
        }
    }
}
