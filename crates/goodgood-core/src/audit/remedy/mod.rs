//! Remedies for the audited items, and undoing them.
//!
//! Compiled only with the `remediation` feature, which is on by default and in
//! shipped builds; `--no-default-features` turns it off. Nothing here has run
//! against a real server yet. A change is made only by
//! an elevated process a person or a deployment command started for it, only
//! after the values it replaces were saved, and only for the settings listed in
//! `targets`: neither a policy file nor a saved record can name another one.

mod access;
pub mod apply;
pub mod plan;
pub mod policy;
pub mod store;
pub mod system;
pub mod targets;

use serde::{Deserialize, Serialize};

pub use access::Authority;
pub use targets::{Kind, Target};

/// What a target holds. `Missing` is a setting that is not there, which is
/// restored by removing it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    tag = "type",
    content = "value",
    deny_unknown_fields
)]
pub enum Setting {
    Missing,
    Number(u32),
    Text(String),
    Service(ServiceSetting),
    /// A secret that is there. What it holds is never read, so it can be
    /// removed but not restored.
    Secret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceSetting {
    pub start: Start,
    pub running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Start {
    Auto,
    AutoDelayed,
    Manual,
    Disabled,
}

/// A target and what it is to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub target: &'static Target,
    pub setting: Setting,
}

/// A failed read or write: what was being done and the Win32 error code. Never
/// the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Error {
    pub operation: &'static str,
    pub code: u32,
}

impl Error {
    pub const fn new(operation: &'static str, code: u32) -> Self {
        Self { operation, code }
    }
}

/// Where settings are read and written: Windows, or a table in the tests.
pub trait System {
    fn read(&self, target: &Target) -> Result<Setting, Error>;
    /// Writes the changes of one item together: some are only accepted as a
    /// group (the lockout values), some share one template. An error may leave
    /// part of them written; the caller reads back.
    fn write(&self, changes: &[Change]) -> Result<(), Error>;
    /// Seconds since each password was set, for the enabled local accounts
    /// whose password expires.
    fn password_ages(&self) -> Result<Vec<u32>, Error>;
    /// Notes, until Windows restarts, that an item only counts after that.
    fn mark_restart(&self, item: &str) -> Result<(), Error>;
    /// Whether Windows has yet to restart after a change of the item.
    fn restart_pending(&self, item: &str) -> Result<bool, Error>;
    /// Removes the note made by `mark_restart` once the change is undone or
    /// never took effect.
    fn clear_restart(&self, item: &str) -> Result<(), Error> {
        let _ = item;
        Ok(())
    }
}

/// A volatile key: its values, named by item, are gone after a restart. The
/// clock is not asked, as it may be set in between.
const PENDING_RESTART: &str = r"SOFTWARE\GoodGoodPendingRestart";

/// Items applied but not in effect yet are not good yet.
pub(super) fn mark_pending(findings: &mut [super::Finding], system: &dyn System) {
    for finding in findings {
        // Unless it is known that nothing is pending, "good" is not claimed.
        if finding.status == super::Status::Good
            && plan::takes_restart(finding.id)
            && system.restart_pending(finding.id) != Ok(false)
        {
            finding.status = super::Status::Manual;
            finding.reason = Some("pendingRestart");
        }
    }
}
