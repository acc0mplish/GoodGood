//! Rules that give programs a priority, efficiency mode or processor set as
//! they start: the engine checks every new process instance against the rules
//! once, and every running one again whenever the rules change.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};

pub mod events;
pub mod preview;

use crate::actions::{self, ActionError, AffinityMask, Priority};
use crate::hardware::{CorePreset, CpuInfo, cpu_info};
use crate::power::{self, KeepAwake, PowerState};
use crate::process::ProcessRow;

/// Smallest and largest CPU cap a rule may set, percent.
pub const CPU_CAP_MIN: u8 = 10;
pub const CPU_CAP_MAX: u8 = 95;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRule {
    pub id: String,
    /// Executable file name, matched case-insensitively (`chrome.exe`).
    pub name: String,
    pub enabled: bool,
    pub priority: Option<Priority>,
    /// `Some(true)` turns efficiency mode on, `Some(false)` off.
    pub efficiency: Option<bool>,
    /// Processors the program's processes are pinned to.
    #[serde(default, deserialize_with = "lenient_affinity")]
    pub affinity: Option<AffinityRule>,
    /// The processors of `affinity` are kept away from every other rule's set
    /// in the same processor group.
    #[serde(default, deserialize_with = "lenient_reserve")]
    pub reserve: bool,
    /// Upper limit on the process's CPU use, percent (10–95), through a
    /// Windows Job Object hard cap. Read as none when out of range.
    #[serde(default, deserialize_with = "lenient_cpu_cap")]
    pub cpu_cap: Option<u8>,
    /// Power plan (canonical GUID text) the machine switches to while the
    /// program runs. Read as none when the text is not a GUID.
    #[serde(default, deserialize_with = "lenient_power_plan")]
    pub power_plan: Option<String>,
    /// Keep-awake request while the program runs. Read as none when unknown.
    #[serde(default, deserialize_with = "lenient_keep_awake")]
    pub keep_awake: Option<KeepAwake>,
}

/// Which processors a rule pins its programs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AffinityRule {
    /// Processors of one group, by their numbers within that group.
    Processors { group: u16, processors: Vec<u8> },
    /// Every processor of one kind on a hybrid CPU.
    Cores { preset: CorePreset },
}

impl AffinityRule {
    /// Whether the rule names processors a group can have (64 at most).
    fn is_valid(&self) -> bool {
        match self {
            Self::Processors { processors, .. } => {
                !processors.is_empty() && processors.iter().all(|p| *p < 64)
            }
            Self::Cores { .. } => true,
        }
    }
}

/// A rule's processor set is read as none when a hand edit or a newer version
/// wrote it badly, so one field never resets the whole settings file.
fn lenient_affinity<'de, D: Deserializer<'de>>(d: D) -> Result<Option<AffinityRule>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value::<AffinityRule>(value)
        .ok()
        .filter(AffinityRule::is_valid))
}

fn lenient_reserve<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)?
        .as_bool()
        .unwrap_or(false))
}

/// Keeps only a GUID that parses, in the canonical form the marker uses.
fn lenient_power_plan<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(value
        .as_str()
        .and_then(power::parse_guid)
        .map(|guid| power::format_guid(&guid)))
}

fn lenient_keep_awake<'de, D: Deserializer<'de>>(d: D) -> Result<Option<KeepAwake>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value::<KeepAwake>(value).ok())
}

fn lenient_cpu_cap<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(value
        .as_u64()
        .and_then(|percent| u8::try_from(percent).ok())
        .filter(|percent| (CPU_CAP_MIN..=CPU_CAP_MAX).contains(percent)))
}

impl ProcessRule {
    /// Whether applying the rule changes a process at all.
    pub fn has_instance_action(&self) -> bool {
        self.has_non_affinity_action() || self.affinity.is_some()
    }

    fn has_non_affinity_action(&self) -> bool {
        self.priority.is_some() || self.efficiency.is_some() || self.cpu_cap.is_some()
    }

    /// Whether the rule switches the power plan or asks to keep the machine awake
    /// for as long as its program runs.
    pub fn has_power_action(&self) -> bool {
        self.power_plan.is_some() || self.keep_awake.is_some()
    }
}

/// What a rule has done since GoodGood started (or since it was last edited).
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleStats {
    pub applied: u32,
    /// Processes it could not change without administrator rights.
    pub denied: u32,
    /// Processes whose processor set this machine cannot give (several
    /// processor groups, or no such processors on this CPU). Nothing changed.
    pub unsupported: u32,
    /// Transport or other unexpected errors; never silently replayed.
    pub failed: u32,
    /// Whether a running program currently holds this rule's power plan or
    /// keep-awake request. Set by the power arbiter, not by `apply`.
    pub power_active: bool,
    /// What that power request is doing: applied, failed, or stopped by the
    /// user. Set by the power arbiter together with `power_active`.
    pub power_state: Option<PowerState>,
}

/// A rule's processor set on this machine, worked out when the rules change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Pinned to this set, or to none when the rule has no affinity.
    Ready(Option<AffinityMask>),
    /// The rule asks for processors this machine cannot give.
    Unsupported,
}

#[derive(Default)]
pub struct RuleEngine {
    rules: Vec<ProcessRule>,
    /// Plan of each rule, parallel to `rules`.
    plans: Vec<Plan>,
    /// Read once, when a rule first asks for a core preset.
    cpu: Option<CpuInfo>,
    /// Active rule (index into `rules`) by lowercase executable name.
    by_name: HashMap<String, usize>,
    /// Process instances already checked.
    seen: HashSet<(u32, i64)>,
    stats: HashMap<String, RuleStats>,
    /// Check every process on the next call, not just new ones.
    recheck: bool,
    /// Keep one `RuleOutcome` per process the rules acted on (or could not
    /// act on). Off unless a host drains them, so nothing accumulates.
    record_outcomes: bool,
    outcomes: Vec<RuleOutcome>,
}

/// The rule a process name selects and what applying it would pin the process
/// to. The same answer drives the live engine and the preview, so the preview
/// cannot disagree with what the engine does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Matched {
    /// Index into `RuleEngine::rules`.
    index: usize,
    /// The rule's processor set on this machine (None when it has none).
    affinity: Option<AffinityMask>,
    /// The rule asks for processors this machine cannot give.
    unsupported: bool,
}

/// Which parts of a rule an attempt covered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempted {
    pub priority: bool,
    pub efficiency: bool,
    pub affinity: bool,
    #[serde(default)]
    pub cpu_cap: bool,
}

/// How one check of a process ended; mirrors what `RuleStats` counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Applied,
    Denied,
    Unsupported,
    Failed,
}

/// One process a rule acted on in a call of `apply_with`. Holds names the
/// settings file already has and the process number, nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleOutcome {
    pub rule_id: String,
    pub rule_name: String,
    pub pid: u32,
    pub created: i64,
    pub kind: OutcomeKind,
    pub attempted: Attempted,
    /// The executor ran (or tried to run) the rule on this process, as
    /// opposed to the engine noting that the processor set is unsupported.
    pub executed: bool,
}

impl RuleEngine {
    pub fn set_rules(&mut self, rules: Vec<ProcessRule>) {
        self.by_name.clear();
        for (i, r) in rules.iter().enumerate() {
            if r.enabled && r.has_instance_action() {
                // The first rule for a name wins.
                self.by_name
                    .entry(r.name.trim().to_lowercase())
                    .or_insert(i);
            }
        }
        self.plans = plan_affinities(&rules, &mut self.cpu);
        // An edited rule starts counting again.
        let old: HashMap<&str, &ProcessRule> =
            self.rules.iter().map(|r| (r.id.as_str(), r)).collect();
        self.stats.retain(|id, _| {
            rules.iter().any(|r| {
                &r.id == id
                    && old.get(id.as_str()).is_some_and(|o| {
                        // Every field but the id: a field added later counts too.
                        ProcessRule {
                            id: r.id.clone(),
                            ..(*o).clone()
                        } == *r
                    })
            })
        });
        self.rules = rules;
        self.recheck = true;
    }

    /// A rule engine that already knows the machine's processors, so planning
    /// reads nothing from the system. The preview builds one from the CPU of
    /// the latest snapshot.
    pub fn with_cpu(cpu: CpuInfo) -> Self {
        Self {
            cpu: Some(cpu),
            ..Self::default()
        }
    }

    /// The rules the engine was given, in order.
    pub fn rules(&self) -> &[ProcessRule] {
        &self.rules
    }

    /// Records an outcome for every process the rules act on, to be taken
    /// with `drain_outcomes`.
    pub fn record_outcomes(&mut self, on: bool) {
        self.record_outcomes = on;
        if !on {
            self.outcomes.clear();
        }
    }

    pub fn drain_outcomes(&mut self) -> Vec<RuleOutcome> {
        std::mem::take(&mut self.outcomes)
    }

    /// The active rule for an executable name (already lowercase) and its
    /// processor set. This is the calculation of "what to change"; it reads and
    /// changes nothing.
    fn match_process(&self, lower_name: &str) -> Option<Matched> {
        let &index = self.by_name.get(lower_name)?;
        let (affinity, unsupported) = match self.plans[index] {
            Plan::Ready(affinity) => (affinity, false),
            Plan::Unsupported => (None, true),
        };
        Some(Matched {
            index,
            affinity,
            unsupported,
        })
    }

    /// Applies the rules to processes that started since the last call (to all
    /// of them right after the rules changed).
    pub fn apply(&mut self, processes: &[ProcessRow]) {
        self.apply_with(
            processes
                .iter()
                .map(|p| (p.pid, p.create_time, p.name.as_ref())),
            apply_rule,
        );
    }

    /// The host can execute matched rules outside the sampling thread and
    /// route them through a privileged service without changing matching.
    /// `execute` receives the rule's processor set on this machine (None when
    /// it has none).
    pub fn apply_with<'a>(
        &mut self,
        processes: impl IntoIterator<Item = (u32, i64, &'a str)>,
        mut execute: impl FnMut(&ProcessRule, Option<AffinityMask>, u32, i64) -> Result<(), ActionError>,
    ) {
        if self.by_name.is_empty() {
            // Nothing to do; adding a rule rechecks everything anyway.
            self.seen.clear();
            self.recheck = false;
            return;
        }
        let processes = processes.into_iter();
        let mut seen = HashSet::with_capacity(processes.size_hint().0);
        let mut name = String::new();
        for (pid, created, process_name) in processes {
            let key = (pid, created);
            seen.insert(key);
            if !self.recheck && self.seen.contains(&key) {
                continue;
            }
            lowercase_into(&mut name, process_name);
            let Some(matched) = self.match_process(&name) else {
                continue;
            };
            let rule = &self.rules[matched.index];
            let mut attempted = Attempted {
                priority: rule.priority.is_some(),
                efficiency: rule.efficiency.is_some(),
                affinity: matched.affinity.is_some(),
                cpu_cap: rule.cpu_cap.is_some(),
            };
            if matched.unsupported {
                self.stats.entry(rule.id.clone()).or_default().unsupported += 1;
                if self.record_outcomes {
                    self.outcomes.push(RuleOutcome {
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        pid,
                        created,
                        kind: OutcomeKind::Unsupported,
                        attempted: Attempted {
                            affinity: true,
                            ..Attempted::default()
                        },
                        executed: false,
                    });
                }
                // Priority and efficiency mode still apply.
                if !rule.has_non_affinity_action() {
                    continue;
                }
                attempted.affinity = false;
            }
            let result = execute(rule, matched.affinity, pid, created);
            let stats = self.stats.entry(rule.id.clone()).or_default();
            let kind = match result {
                Ok(()) => {
                    stats.applied += 1;
                    Some(OutcomeKind::Applied)
                }
                Err(ActionError::AccessDenied) => {
                    stats.denied += 1;
                    Some(OutcomeKind::Denied)
                }
                Err(ActionError::Unsupported) => {
                    stats.unsupported += 1;
                    Some(OutcomeKind::Unsupported)
                }
                Err(ActionError::NotFound) => None,
                Err(_) => {
                    stats.failed += 1;
                    Some(OutcomeKind::Failed)
                }
            };
            if let (true, Some(kind)) = (self.record_outcomes, kind) {
                self.outcomes.push(RuleOutcome {
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    pid,
                    created,
                    kind,
                    attempted,
                    executed: true,
                });
            }
        }
        self.seen = seen;
        self.recheck = false;
    }

    pub fn stats(&self) -> HashMap<String, RuleStats> {
        self.stats.clone()
    }

    /// A different executor (service started/stopped/restarted) starts a fresh
    /// accounting period and retries processes denied under the old rights.
    pub fn reset_executor(&mut self) {
        self.stats.clear();
        self.recheck = true;
    }
}

/// `name` lowercased the way stored rule names are, reusing `buffer`.
fn lowercase_into(buffer: &mut String, name: &str) {
    buffer.clear();
    if name.is_ascii() {
        buffer.push_str(name);
        buffer.make_ascii_lowercase();
    } else {
        // Match the full-string mapping used for stored rules, including
        // context-sensitive letters such as Greek final sigma.
        *buffer = name.to_lowercase();
    }
}

/// The enabled rules with a power action whose program is among `names`,
/// matched the way the rest of the rules match: names are compared in
/// lowercase and the rule's name is trimmed.
pub fn matching_power_rules<N: AsRef<str>>(
    rules: &[ProcessRule],
    names: impl IntoIterator<Item = N>,
) -> Vec<&ProcessRule> {
    let candidates: Vec<&ProcessRule> = rules
        .iter()
        .filter(|r| r.enabled && r.has_power_action())
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let running: HashSet<String> = names
        .into_iter()
        .map(|n| n.as_ref().to_lowercase())
        .collect();
    candidates
        .into_iter()
        .filter(|r| running.contains(&r.name.trim().to_lowercase()))
        .collect()
}

/// Works out every rule's processor set. A rule whose processors are missing on
/// this machine is `Unsupported`; processors that another enabled rule
/// reserves are taken out of the sets of the other rules in the same group.
fn plan_affinities(rules: &[ProcessRule], cpu: &mut Option<CpuInfo>) -> Vec<Plan> {
    let own: Vec<Option<AffinityMask>> = rules
        .iter()
        .map(|rule| match (rule.enabled, &rule.affinity) {
            (true, Some(AffinityRule::Processors { group, processors })) => {
                processors_mask(cpu.get_or_insert_with(cpu_info), *group, processors)
            }
            (true, Some(AffinityRule::Cores { preset })) => {
                cpu.get_or_insert_with(cpu_info).preset_mask(*preset)
            }
            _ => None,
        })
        .collect();
    rules
        .iter()
        .enumerate()
        .map(|(i, rule)| {
            let Some(mine) = own[i] else {
                return if rule.enabled && rule.affinity.is_some() {
                    Plan::Unsupported
                } else {
                    Plan::Ready(None)
                };
            };
            let reserved = rules
                .iter()
                .enumerate()
                .filter(|&(j, other)| j != i && other.enabled && other.reserve)
                .filter_map(|(j, _)| own[j])
                .filter(|set| set.group == mine.group)
                .fold(0u64, |taken, set| taken | set.mask);
            match mine.mask & !reserved {
                0 => Plan::Unsupported,
                mask => Plan::Ready(Some(AffinityMask {
                    group: mine.group,
                    mask,
                })),
            }
        })
        .collect()
}

/// The mask of processors of one group, or None when one of them is not on
/// this machine. A machine whose topology could not be read cannot prove a
/// processor missing, so the mask is kept and the system decides.
fn processors_mask(cpu: &CpuInfo, group: u16, processors: &[u8]) -> Option<AffinityMask> {
    if processors.is_empty() || processors.iter().any(|p| *p >= 64) {
        return None;
    }
    if !cpu.threads.is_empty()
        && processors
            .iter()
            .any(|p| cpu.thread_index(group, *p).is_none())
    {
        return None;
    }
    let mask = processors.iter().fold(0u64, |mask, p| mask | 1u64 << *p);
    Some(AffinityMask { group, mask })
}

pub fn apply_rule(
    rule: &ProcessRule,
    affinity: Option<AffinityMask>,
    pid: u32,
    create_time: i64,
) -> Result<(), ActionError> {
    // Efficiency mode first: turning it on also lowers the priority, which an
    // explicit priority in the same rule then overrides.
    if let Some(on) = rule.efficiency {
        actions::set_efficiency_mode(pid, create_time, on)?;
    }
    if let Some(priority) = rule.priority {
        actions::set_priority(pid, create_time, priority)?;
    }
    if let Some(mask) = affinity {
        actions::set_affinity(pid, create_time, mask)?;
    }
    if let Some(percent) = rule.cpu_cap {
        actions::set_cpu_cap(pid, create_time, percent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AffinityRule, ProcessRule, RuleEngine};
    use crate::actions::Priority;
    use crate::hardware::{CorePreset, CpuInfo, CpuThread};
    use crate::power::KeepAwake;

    /// A hybrid CPU in one group: processors 0..4 are performance cores, 4..6
    /// efficiency cores, 6..8 LP E-cores.
    fn hybrid() -> CpuInfo {
        let threads = (0u8..8)
            .map(|processor| CpuThread {
                group: 0,
                processor,
                core: u32::from(processor),
                efficient: processor >= 4,
                low_power: processor >= 6,
                l3_group: None,
            })
            .collect();
        CpuInfo {
            threads,
            ..Default::default()
        }
    }

    fn rule(id: &str, name: &str, affinity: Option<AffinityRule>, reserve: bool) -> ProcessRule {
        ProcessRule {
            id: id.into(),
            name: name.into(),
            enabled: true,
            affinity,
            reserve,
            ..Default::default()
        }
    }

    fn processors(group: u16, list: &[u8]) -> Option<AffinityRule> {
        Some(AffinityRule::Processors {
            group,
            processors: list.to_vec(),
        })
    }

    #[test]
    fn unicode_case_variants_match_stored_rules_once_per_process() {
        for (saved, running) in [
            ("EDITOR.EXE", "editor.exe"),
            ("РЕДАКТОР.EXE", "Редактор.exe"),
            ("ÉDITEUR.EXE", "éditeur.exe"),
            ("ΟΣ-1.EXE", "ος-1.exe"),
        ] {
            let mut engine = RuleEngine::default();
            engine.set_rules(vec![ProcessRule {
                id: "rule".into(),
                name: saved.into(),
                enabled: true,
                efficiency: Some(true),
                ..Default::default()
            }]);
            let mut applied = Vec::new();
            for _ in 0..2 {
                engine.apply_with(
                    [(1, 1, saved), (2, 2, running), (3, 3, "unrelated.exe")],
                    |_, _, pid, _| {
                        applied.push(pid);
                        Ok(())
                    },
                );
            }
            assert_eq!(applied, [1, 2], "{saved} / {running}");
            assert_eq!(engine.stats()["rule"].applied, 2);
        }
    }

    #[test]
    fn rules_with_only_processors_count_as_instance_actions() {
        let mut engine = RuleEngine {
            cpu: Some(hybrid()),
            ..Default::default()
        };
        engine.set_rules(vec![rule(
            "pin",
            "pin.exe",
            Some(AffinityRule::Cores {
                preset: CorePreset::Performance,
            }),
            false,
        )]);
        let mut seen = Vec::new();
        engine.apply_with([(7, 7, "PIN.EXE")], |_, affinity, pid, _| {
            seen.push((affinity, pid));
            Ok(())
        });
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0.map(|m| m.mask), Some(0b1111));
        assert_eq!(engine.stats()["pin"].applied, 1);
    }

    #[test]
    fn a_preset_is_the_cpu_kind_and_missing_kinds_are_unsupported() {
        let cpu = hybrid();
        assert_eq!(
            cpu.preset_mask(CorePreset::Performance).map(|m| m.mask),
            Some(0b1111)
        );
        // LP E-cores are left out of the efficiency preset...
        assert_eq!(
            cpu.preset_mask(CorePreset::Efficiency).map(|m| m.mask),
            Some(0b0011_0000)
        );
        // ...unless there are no other efficiency cores.
        let lp_only = CpuInfo {
            threads: (0u8..2)
                .map(|processor| CpuThread {
                    group: 0,
                    processor,
                    efficient: true,
                    low_power: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            lp_only.preset_mask(CorePreset::Efficiency).map(|m| m.mask),
            Some(0b11)
        );
        // A CPU without efficiency cores has no kinds to ask for.
        let uniform = CpuInfo {
            threads: (0u8..4)
                .map(|processor| CpuThread {
                    group: 0,
                    processor,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(uniform.preset_mask(CorePreset::Performance), None);
        assert_eq!(uniform.preset_mask(CorePreset::Efficiency), None);
    }

    #[test]
    fn a_preset_spanning_processor_groups_is_unsupported() {
        let cpu = CpuInfo {
            threads: vec![
                CpuThread {
                    group: 0,
                    processor: 0,
                    ..Default::default()
                },
                CpuThread {
                    group: 1,
                    processor: 0,
                    ..Default::default()
                },
                CpuThread {
                    group: 1,
                    processor: 1,
                    efficient: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(cpu.preset_mask(CorePreset::Performance), None);
    }

    /// `hybrid()` plus two processors in group 1.
    fn two_groups() -> CpuInfo {
        let mut cpu = hybrid();
        cpu.threads.extend((0u8..2).map(|processor| CpuThread {
            group: 1,
            processor,
            ..Default::default()
        }));
        cpu
    }

    #[test]
    fn processors_missing_from_the_machine_are_unsupported_not_failed() {
        let mut engine = RuleEngine {
            cpu: Some(two_groups()),
            ..Default::default()
        };
        engine.set_rules(vec![
            // Processor 9 does not exist in group 0.
            rule("gone", "gone.exe", processors(0, &[0, 9]), false),
            // Group 3 does not exist.
            rule("group", "group.exe", processors(3, &[0]), false),
            rule("here", "here.exe", processors(0, &[0, 1]), false),
        ]);
        let mut calls = Vec::new();
        engine.apply_with(
            [(1, 1, "gone.exe"), (2, 2, "group.exe"), (3, 3, "here.exe")],
            |rule, affinity, _, _| {
                calls.push((rule.id.clone(), affinity.map(|m| (m.group, m.mask))));
                Ok(())
            },
        );
        assert_eq!(calls, [("here".to_string(), Some((0u16, 0b11u64)))]);
        let stats = engine.stats();
        assert_eq!((stats["gone"].unsupported, stats["gone"].failed), (1, 0));
        assert_eq!((stats["group"].unsupported, stats["group"].failed), (1, 0));
        assert_eq!(stats["here"].applied, 1);
    }

    #[test]
    fn an_unreadable_topology_keeps_the_requested_processors() {
        let mut engine = RuleEngine {
            cpu: Some(CpuInfo::default()),
            ..Default::default()
        };
        engine.set_rules(vec![rule("any", "any.exe", processors(0, &[0, 9]), false)]);
        let mut calls = Vec::new();
        engine.apply_with([(1, 1, "any.exe")], |_, affinity, _, _| {
            calls.push(affinity.map(|m| (m.group, m.mask)));
            Ok(())
        });
        assert_eq!(calls, [Some((0u16, 0b10_0000_0001u64))]);
    }

    #[test]
    fn reserved_processors_leave_the_other_rules_sets() {
        let mut engine = RuleEngine {
            cpu: Some(two_groups()),
            ..Default::default()
        };
        engine.set_rules(vec![
            rule("game", "game.exe", processors(0, &[0, 1]), true),
            rule("tool", "tool.exe", processors(0, &[0, 1, 2]), false),
            // Entirely reserved elsewhere: unsupported, not an empty mask.
            rule("lost", "lost.exe", processors(0, &[1]), false),
            // A different group is never affected by group 0's reservation.
            rule("other", "other.exe", processors(1, &[0, 1]), false),
        ]);
        let mut calls = Vec::new();
        engine.apply_with(
            [
                (1, 1, "game.exe"),
                (2, 2, "tool.exe"),
                (3, 3, "lost.exe"),
                (4, 4, "other.exe"),
            ],
            |rule, affinity, _, _| {
                calls.push((rule.id.clone(), affinity.map(|m| (m.group, m.mask))));
                Ok(())
            },
        );
        assert!(calls.contains(&("game".into(), Some((0, 0b11)))));
        assert!(calls.contains(&("tool".into(), Some((0, 0b100)))));
        assert!(calls.contains(&("other".into(), Some((1, 0b11)))));
        assert!(!calls.iter().any(|(id, _)| id == "lost"));
        let stats = engine.stats();
        assert_eq!(stats["lost"].unsupported, 1);
        assert_eq!(stats["tool"].applied, 1);
    }

    #[test]
    fn unsupported_rules_still_apply_their_priority_and_count_it() {
        let mut engine = RuleEngine {
            cpu: Some(uniform_cpu()),
            ..Default::default()
        };
        engine.set_rules(vec![ProcessRule {
            priority: Some(Priority::Idle),
            ..rule(
                "both",
                "both.exe",
                Some(AffinityRule::Cores {
                    preset: CorePreset::Efficiency,
                }),
                false,
            )
        }]);
        let mut calls = Vec::new();
        engine.apply_with([(5, 5, "both.exe")], |_, affinity, _, _| {
            calls.push(affinity);
            Ok(())
        });
        assert_eq!(calls, [None]);
        let stats = engine.stats()["both"];
        assert_eq!((stats.applied, stats.unsupported), (1, 1));
    }

    fn uniform_cpu() -> CpuInfo {
        CpuInfo {
            threads: vec![CpuThread::default()],
            ..Default::default()
        }
    }

    #[test]
    fn a_disabled_rule_reserves_nothing() {
        let mut off = rule("off", "off.exe", processors(0, &[0]), true);
        off.enabled = false;
        let mut engine = RuleEngine::default();
        engine.set_rules(vec![
            off,
            rule("tool", "tool.exe", processors(0, &[0]), false),
        ]);
        let mut calls = Vec::new();
        engine.apply_with([(9, 9, "tool.exe")], |_, affinity, _, _| {
            calls.push(affinity.map(|m| m.mask));
            Ok(())
        });
        assert_eq!(calls, [Some(0b1)]);
    }

    #[test]
    fn an_unreadable_affinity_field_loads_as_none_and_keeps_the_rule() {
        let rules: Vec<ProcessRule> = serde_json::from_str(
            r#"[
                {"id":"a","name":"a.exe","enabled":true,"priority":"idle","efficiency":null,
                 "affinity":{"kind":"x"},"reserve":"yes"},
                {"id":"b","name":"b.exe","enabled":true,"priority":null,"efficiency":null,
                 "affinity":{"kind":"processors","group":0,"processors":[]}},
                {"id":"c","name":"c.exe","enabled":true,"priority":null,"efficiency":null,
                 "affinity":{"kind":"processors","group":0,"processors":[64]}},
                {"id":"d","name":"d.exe","enabled":true,"priority":null,"efficiency":null,
                 "affinity":{"kind":"cores","preset":"performance"},"reserve":true}
            ]"#,
        )
        .unwrap();
        assert_eq!(rules[0].affinity, None);
        assert!(!rules[0].reserve);
        assert_eq!(rules[0].priority, Some(Priority::Idle));
        assert_eq!(rules[1].affinity, None);
        assert_eq!(rules[2].affinity, None);
        assert_eq!(
            rules[3].affinity,
            Some(AffinityRule::Cores {
                preset: CorePreset::Performance
            })
        );
        assert!(rules[3].reserve);
    }

    #[test]
    fn a_rule_without_the_new_fields_loads_unchanged() {
        let rule: ProcessRule = serde_json::from_str(
            r#"{"id":"a","name":"a.exe","enabled":true,"priority":"high","efficiency":true}"#,
        )
        .unwrap();
        assert_eq!(rule.affinity, None);
        assert!(!rule.reserve);
        assert_eq!(rule.priority, Some(Priority::High));
        assert_eq!(rule.efficiency, Some(true));
    }

    #[test]
    fn unreadable_power_fields_load_as_none_and_keep_the_rule() {
        let rules: Vec<ProcessRule> = serde_json::from_str(
            r#"[
                {"id":"a","name":"a.exe","enabled":true,"priority":null,"efficiency":null,
                 "powerPlan":5,"keepAwake":"turbo"},
                {"id":"b","name":"b.exe","enabled":true,"priority":null,"efficiency":null,
                 "powerPlan":"not-a-guid","keepAwake":"display"},
                {"id":"c","name":"c.exe","enabled":true,"priority":"idle","efficiency":null,
                 "powerPlan":"8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C","keepAwake":"system"}
            ]"#,
        )
        .unwrap();
        assert_eq!(rules[0].power_plan, None);
        assert_eq!(rules[0].keep_awake, None);
        assert!(!rules[0].has_power_action());
        assert_eq!(rules[1].power_plan, None);
        assert_eq!(rules[1].keep_awake, Some(KeepAwake::Display));
        assert!(rules[1].has_power_action());
        assert!(!rules[1].has_instance_action());
        assert_eq!(
            rules[2].power_plan.as_deref(),
            Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c")
        );
        assert_eq!(rules[2].keep_awake, Some(KeepAwake::System));
        assert_eq!(rules[2].priority, Some(Priority::Idle));
    }

    #[test]
    fn power_fields_round_trip_and_old_rules_read_without_them() {
        let rule: ProcessRule = serde_json::from_str(
            r#"{"id":"a","name":"a.exe","enabled":true,"priority":"high","efficiency":true}"#,
        )
        .unwrap();
        assert_eq!(rule.power_plan, None);
        assert_eq!(rule.keep_awake, None);
        let power_rule = ProcessRule {
            power_plan: Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into()),
            keep_awake: Some(KeepAwake::Display),
            ..rule.clone()
        };
        let text = serde_json::to_string(&power_rule).unwrap();
        let back: ProcessRule = serde_json::from_str(&text).unwrap();
        assert_eq!(back, power_rule);
        assert!(back.has_power_action());
    }
    #[test]
    fn outcomes_are_recorded_only_when_a_host_asks_and_follow_the_stats() {
        use super::{Attempted, OutcomeKind};
        use crate::actions::ActionError;
        let rules = vec![ProcessRule {
            priority: Some(Priority::Idle),
            ..rule("r", "r.exe", None, false)
        }];
        let run = |record: bool| {
            let mut engine = RuleEngine::default();
            engine.record_outcomes(record);
            engine.set_rules(rules.clone());
            engine.apply_with(
                [
                    (1, 1, "r.exe"),
                    (2, 2, "R.EXE"),
                    (3, 3, "R.exe"),
                    (4, 4, "r.exe"),
                    (5, 5, "r.exe"),
                ],
                |_, _, pid, _| match pid {
                    1 => Ok(()),
                    2 => Err(ActionError::AccessDenied),
                    3 => Err(ActionError::Os("boom".into())),
                    4 => Err(ActionError::NotFound),
                    _ => Err(ActionError::Unsupported),
                },
            );
            engine
        };
        let mut quiet = run(false);
        assert!(quiet.drain_outcomes().is_empty());
        let mut engine = run(true);
        let outcomes = engine.drain_outcomes();
        // The exited process is not an event, as it is not a statistic.
        let seen: Vec<_> = outcomes.iter().map(|o| (o.pid, o.kind)).collect();
        assert_eq!(
            seen,
            [
                (1, OutcomeKind::Applied),
                (2, OutcomeKind::Denied),
                (3, OutcomeKind::Failed),
                (5, OutcomeKind::Unsupported),
            ]
        );
        assert!(
            outcomes
                .iter()
                .all(|o| o.executed && o.rule_name == "r.exe")
        );
        assert_eq!(
            outcomes[0].attempted,
            Attempted {
                priority: true,
                ..Default::default()
            }
        );
        assert!(!Attempted::default().cpu_cap);
        let stats = engine.stats()["r"];
        assert_eq!(
            (stats.applied, stats.denied, stats.failed, stats.unsupported),
            (1, 1, 1, 1)
        );
        // Taking them leaves none behind, and a quiet engine counts the same.
        assert!(engine.drain_outcomes().is_empty());
        assert_eq!(quiet.stats()["r"].applied, 1);
    }

    #[test]
    fn an_unsupported_processor_set_is_noted_apart_from_the_rest_of_the_rule() {
        use super::OutcomeKind;
        let mut engine = RuleEngine {
            cpu: Some(uniform_cpu()),
            ..Default::default()
        };
        engine.record_outcomes(true);
        let pin_only = rule("pin", "pin.exe", processors(0, &[0, 9]), false);
        let both = ProcessRule {
            priority: Some(Priority::Idle),
            ..rule("both", "both.exe", processors(0, &[0, 9]), false)
        };
        engine.set_rules(vec![pin_only, both]);
        engine.apply_with([(1, 1, "pin.exe"), (2, 2, "both.exe")], |_, _, _, _| Ok(()));
        let seen: Vec<_> = engine
            .drain_outcomes()
            .into_iter()
            .map(|o| (o.rule_id, o.kind, o.executed, o.attempted.affinity))
            .collect();
        assert_eq!(
            seen,
            [
                ("pin".to_string(), OutcomeKind::Unsupported, false, true),
                ("both".to_string(), OutcomeKind::Unsupported, false, true),
                ("both".to_string(), OutcomeKind::Applied, true, false),
            ]
        );
    }

    #[test]
    fn cpu_cap_loads_in_range_and_counts_as_an_instance_action() {
        let rules: Vec<ProcessRule> = serde_json::from_str(
            r#"[
                {"id":"a","name":"a.exe","enabled":true,"cpuCap":50},
                {"id":"b","name":"b.exe","enabled":true,"cpuCap":5},
                {"id":"c","name":"c.exe","enabled":true,"cpuCap":96},
                {"id":"d","name":"d.exe","enabled":true,"cpuCap":"50"},
                {"id":"e","name":"e.exe","enabled":true,"cpuCap":10},
                {"id":"f","name":"f.exe","enabled":true,"cpuCap":95}
            ]"#,
        )
        .unwrap();
        assert_eq!(rules[0].cpu_cap, Some(50));
        assert!(rules[0].has_instance_action());
        assert_eq!(rules[1].cpu_cap, None);
        assert_eq!(rules[2].cpu_cap, None);
        assert_eq!(rules[3].cpu_cap, None);
        assert_eq!(rules[4].cpu_cap, Some(10));
        assert_eq!(rules[5].cpu_cap, Some(95));
        let text = serde_json::to_string(&rules[0]).unwrap();
        let back: ProcessRule = serde_json::from_str(&text).unwrap();
        assert_eq!(back, rules[0]);
        // An old rule without the field still loads.
        let old: ProcessRule =
            serde_json::from_str(r#"{"id":"x","name":"x.exe","enabled":true}"#).unwrap();
        assert_eq!(old.cpu_cap, None);
        assert!(!old.has_instance_action());
    }

    #[test]
    fn a_cpu_cap_only_rule_executes_and_marks_its_attempt() {
        let mut engine = RuleEngine::default();
        engine.record_outcomes(true);
        engine.set_rules(vec![ProcessRule {
            cpu_cap: Some(40),
            ..rule("cap", "cap.exe", None, false)
        }]);
        let mut calls = Vec::new();
        engine.apply_with([(9, 9, "cap.exe")], |rule, _, pid, _| {
            calls.push((rule.cpu_cap, pid));
            Ok(())
        });
        assert_eq!(calls, [(Some(40), 9)]);
        let outcomes = engine.drain_outcomes();
        assert!(outcomes[0].attempted.cpu_cap);
        assert!(!outcomes[0].attempted.priority);
        assert_eq!(engine.stats()["cap"].applied, 1);
    }

    #[test]
    fn power_rules_match_running_names_the_way_the_other_rules_do() {
        let mut disabled = rule("off", "game.exe", None, false);
        disabled.enabled = false;
        disabled.keep_awake = Some(KeepAwake::System);
        let power = ProcessRule {
            keep_awake: Some(KeepAwake::Display),
            ..rule("on", " Game.EXE ", None, false)
        };
        let plain = rule("plain", "game.exe", None, false);
        let rules = vec![disabled, power, plain];
        let found = super::matching_power_rules(&rules, ["GAME.exe", "other.exe"]);
        assert_eq!(
            found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["on"]
        );
        assert!(super::matching_power_rules(&rules, ["other.exe"]).is_empty());
        assert!(super::matching_power_rules(&[], ["game.exe"]).is_empty());
    }
}
