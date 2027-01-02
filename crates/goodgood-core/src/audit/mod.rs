//! Read-only checks against KISA's 2026 guide for critical information
//! infrastructure: 64 Windows Server items or 18 PC items.
//!
//! Nothing here changes a setting. Each module in `checks` reads facts and
//! hands them to pure functions that judge them; a value that could not be
//! read is never judged good.

pub mod catalog;
mod checks;
mod context;
mod digest;
pub mod evidence;
mod registry;
#[cfg(any(test, feature = "remediation"))]
pub mod remedy;
pub mod report;
pub mod screens;

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

pub use catalog::Item;
use context::Context;
pub use context::{Domain, OsInfo};

/// Version of the serialized report.
pub const SCHEMA: u32 = 1;
pub const STANDARD: &str = "KISA-2026";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Profile {
    Server,
    Pc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Area {
    Account,
    Service,
    Patch,
    Log,
    Security,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    High,
    Medium,
    Low,
}

/// How an item can be remedied. Remedies are not implemented here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Grade {
    /// Little side effect.
    Auto,
    /// May affect work; needs approval.
    Approve,
    /// May cut remote access or a server role; guidance only for now.
    Impact,
    /// Cannot be decided or written safely by a program.
    Guide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Good,
    Vulnerable,
    Manual,
    NotApplicable,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum FactValue {
    Flag(bool),
    Number(i64),
    Text(String),
    List(Vec<String>),
    /// The setting does not exist, which is not a failed read.
    Missing,
}

/// One piece of evidence. `key` names a label (`audit.fact.<key>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub key: &'static str,
    pub value: FactValue,
    /// Names an account, host, share, path or command: hidden unless the user
    /// asks for the original.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

impl Fact {
    pub fn new(key: &'static str, value: FactValue) -> Self {
        Self {
            key,
            value,
            sensitive: false,
        }
    }

    pub fn sensitive(key: &'static str, value: FactValue) -> Self {
        Self {
            key,
            value,
            sensitive: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: &'static str,
    pub status: Status,
    /// Only part of what the item covers could be read.
    pub partial: bool,
    /// Why, when the status alone does not say (`audit.reason.<reason>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    pub facts: Vec<Fact>,
}

impl Finding {
    pub fn new(id: &'static str, status: Status) -> Self {
        Self {
            id,
            status,
            partial: false,
            reason: None,
            facts: Vec::new(),
        }
    }

    pub fn because(mut self, reason: &'static str) -> Self {
        self.reason = Some(reason);
        self
    }

    pub fn fact(mut self, fact: Fact) -> Self {
        self.facts.push(fact);
        self
    }

    pub fn partial(mut self) -> Self {
        self.partial = true;
        self
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub total: usize,
    pub good: usize,
    pub vulnerable: usize,
    pub manual: usize,
    pub not_applicable: usize,
    pub unreadable: usize,
}

impl Summary {
    pub fn of<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> Self {
        let mut summary = Self::default();
        for finding in findings {
            summary.total += 1;
            *match finding.status {
                Status::Good => &mut summary.good,
                Status::Vulnerable => &mut summary.vulnerable,
                Status::Manual => &mut summary.manual,
                Status::NotApplicable => &mut summary.not_applicable,
                Status::Unreadable => &mut summary.unreadable,
            } += 1;
        }
        summary
    }

    /// Good items out of the applicable ones, in percent. Manual and
    /// unreadable items count as not good.
    pub fn compliance(&self) -> Option<f64> {
        let applicable = self.total - self.not_applicable;
        (applicable > 0).then_some(self.good as f64 * 100. / applicable as f64)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub schema: u32,
    pub standard: &'static str,
    pub profile: Profile,
    pub os: OsInfo,
    pub domain: Domain,
    pub elevated: bool,
    /// Unix ms.
    pub checked_at: i64,
    pub duration_ms: u64,
    pub summary: Summary,
    /// One per catalog item, in catalog order.
    pub findings: Vec<Finding>,
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// Runs every check of the profile, or of the one this Windows calls for.
/// Takes seconds: call it on its own thread, only when asked.
pub fn run(profile: Option<Profile>) -> Report {
    let started = Instant::now();
    let checked_at = unix_ms();
    let context = Context::read(profile);
    let mut found = Vec::new();
    for check in checks::of(context.profile) {
        found.extend(check(&context));
    }
    #[cfg_attr(not(feature = "remediation"), allow(unused_mut))]
    let mut findings = in_catalog_order(context.profile, found);
    #[cfg(feature = "remediation")]
    remedy::mark_pending(&mut findings, &remedy::system::Windows::reader());
    Report {
        schema: SCHEMA,
        standard: STANDARD,
        profile: context.profile,
        os: context.os,
        domain: context.domain,
        elevated: context.elevated,
        checked_at,
        duration_ms: started.elapsed().as_millis() as u64,
        summary: Summary::of(&findings),
        findings,
    }
}

/// One finding per item; an item no check answered is unreadable, not absent.
fn in_catalog_order(profile: Profile, mut found: Vec<Finding>) -> Vec<Finding> {
    catalog::items(profile)
        .iter()
        .map(|item| {
            found
                .iter()
                .position(|finding| finding.id == item.id)
                .map(|index| found.swap_remove(index))
                .unwrap_or_else(|| Finding::new(item.id, Status::Unreadable).because("checkFailed"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_is_answered_once_and_an_unanswered_one_is_unreadable() {
        let found = vec![
            Finding::new("PC-02", Status::Good),
            Finding::new("PC-01", Status::Vulnerable),
        ];
        let findings = in_catalog_order(Profile::Pc, found);
        assert_eq!(findings.len(), 18);
        assert_eq!(findings[0].status, Status::Vulnerable);
        assert_eq!(findings[1].status, Status::Good);
        assert!(
            findings[2..]
                .iter()
                .all(|finding| finding.status == Status::Unreadable)
        );
    }

    #[test]
    fn manual_and_unreadable_items_lower_the_compliance() {
        let findings = [
            Finding::new("PC-01", Status::Good),
            Finding::new("PC-02", Status::Manual),
            Finding::new("PC-03", Status::Unreadable),
            Finding::new("PC-04", Status::Vulnerable),
            Finding::new("PC-05", Status::NotApplicable),
        ];
        assert_eq!(Summary::of(&findings).compliance(), Some(25.));
        assert_eq!(Summary::default().compliance(), None);
    }
}
