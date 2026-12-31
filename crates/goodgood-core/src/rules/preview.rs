//! What the rules would do to the programs running now, worked out without
//! doing it.
//!
//! The preview asks the same engine the live rules use which rule a process
//! name selects and which processors that rule pins it to
//! (`RuleEngine::match_process`), then compares the result with what the
//! process has today. The only thing it reads from the system is a process's
//! processor set, through the caller's `read_affinity`; nothing is changed.
//! Whether a change would be allowed is an estimate from the rights of the
//! process and of GoodGood, and the preview says so with its verdicts.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{Matched, ProcessRule, RuleEngine, lowercase_into, matching_power_rules};
use crate::actions::{ActionError, AffinityMask, AffinityRead, Priority};
use crate::power::KeepAwake;

/// Rows listed per rule; the rest is only counted.
pub const PER_RULE_LIMIT: usize = 200;
/// Processor sets read in one preview, and the time they may take.
pub const AFFINITY_READS: usize = 2048;
pub const AFFINITY_BUDGET: Duration = Duration::from_millis(300);

/// A running process as the latest sample describes it.
#[derive(Debug, Clone, Copy)]
pub struct CurrentProcess<'a> {
    pub pid: u32,
    pub create_time: i64,
    pub name: &'a str,
    /// The base priority Windows reports (4, 6, 8, 10, 13 or 24 for a class).
    pub base_priority: i32,
    pub efficiency: bool,
    pub elevated: Option<bool>,
    pub session_id: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub per_rule: usize,
    pub affinity_reads: usize,
    pub affinity_budget: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_rule: PER_RULE_LIMIT,
            affinity_reads: AFFINITY_READS,
            affinity_budget: AFFINITY_BUDGET,
        }
    }
}

/// What the preview knows about GoodGood itself.
#[derive(Debug, Clone, Copy)]
pub struct Context {
    pub self_elevated: bool,
    /// A privileged service is running and can apply rules for GoodGood.
    pub service_available: bool,
    /// The session GoodGood runs in, when the sample shows it. Without it
    /// another session is not taken to be out of reach.
    pub own_session: Option<u32>,
    pub limits: Limits,
}

/// Processors of one group, as numbers (a mask does not survive a trip
/// through a script number).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessorSet {
    pub group: u16,
    pub processors: Vec<u8>,
}

impl From<AffinityMask> for ProcessorSet {
    fn from(mask: AffinityMask) -> Self {
        Self {
            group: mask.group,
            processors: (0u8..64).filter(|n| mask.mask >> n & 1 == 1).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Change {
    /// `from` is None when the process has a base priority between two classes.
    Priority {
        from: Option<Priority>,
        to: Priority,
    },
    Efficiency {
        from: bool,
        to: bool,
    },
    Affinity {
        from: ProcessorSet,
        to: ProcessorSet,
    },
    /// The process's CPU use is limited with a Job Object hard cap. The
    /// preview cannot read an existing cap, so any rule with one sets it.
    CpuCap {
        percent: u8,
    },
}

/// How applying the rule to this process is expected to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// Something about the process changes, with GoodGood's own rights.
    WillChange,
    /// The process already has everything the rule sets.
    AlreadySet,
    /// It changes, but only the privileged service can do it.
    ViaService,
    /// The process is elevated or belongs to another session, and neither
    /// GoodGood nor a service can change it.
    LikelyDenied,
    /// Windows would refuse the processor set for this process.
    LikelyFailed,
    /// The machine cannot give the processors the rule names, and the rule
    /// sets nothing else, or the process runs across processor groups.
    Unsupported,
    /// The processor set could not be read, so the result is not known.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRow {
    pub rule_id: String,
    pub name: String,
    pub pid: u32,
    pub create_time: i64,
    pub verdict: Verdict,
    pub changes: Vec<Change>,
    /// The rule's processors are not usable here; its other settings still apply.
    pub affinity_unsupported: bool,
}

/// How one rule fares against the running programs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSummary {
    pub rule_id: String,
    /// The rule is enabled and sets something per process.
    pub active: bool,
    /// An enabled rule above it has the same program name, so this one never
    /// runs.
    pub shadowed: bool,
    /// Running processes it applies to, listed or not.
    pub matched: u32,
    /// Rows were left out past the limit.
    pub truncated: bool,
    /// Its processors do not exist on this machine, or are all reserved by
    /// another rule.
    pub affinity_unsupported: bool,
}

/// A running program that holds a rule's power plan or keep-awake request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerPreview {
    pub rule_id: String,
    pub power_plan: Option<String>,
    pub keep_awake: Option<KeepAwake>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulePreview {
    pub rules: Vec<RuleSummary>,
    pub rows: Vec<PreviewRow>,
    pub power: Vec<PowerPreview>,
}

fn class_of(base: i32) -> Option<Priority> {
    Some(match base {
        4 => Priority::Idle,
        6 => Priority::BelowNormal,
        8 => Priority::Normal,
        10 => Priority::AboveNormal,
        13 => Priority::High,
        24 => Priority::Realtime,
        _ => return None,
    })
}

/// The changes to priority and efficiency mode, worked out in the order
/// `apply_rule` applies them: efficiency mode first (turning it on also sets
/// idle priority, turning it off returns idle to normal), then the priority
/// the rule names, which wins.
fn instance_changes(rule: &ProcessRule, process: &CurrentProcess) -> Vec<Change> {
    let current = class_of(process.base_priority);
    let mut priority = current;
    let mut efficiency = process.efficiency;
    if let Some(on) = rule.efficiency {
        efficiency = on;
        if on {
            priority = Some(Priority::Idle);
        } else if priority == Some(Priority::Idle) {
            priority = Some(Priority::Normal);
        }
    }
    if let Some(wanted) = rule.priority {
        priority = Some(wanted);
    }
    let mut changes = Vec::new();
    if rule.efficiency.is_some() && efficiency != process.efficiency {
        changes.push(Change::Efficiency {
            from: process.efficiency,
            to: efficiency,
        });
    }
    if let Some(to) = priority
        && priority != current
    {
        changes.push(Change::Priority { from: current, to });
    }
    if let Some(percent) = rule.cpu_cap {
        changes.push(Change::CpuCap { percent });
    }
    changes
}

enum Reach {
    Direct,
    Service,
    Denied,
}

/// Who can change this process. Processes that run elevated or in another
/// session (other users, services) are out of reach for a GoodGood without
/// administrator rights; the service can reach them when it runs.
fn reach(process: &CurrentProcess, context: &Context) -> Reach {
    let beyond = process.elevated == Some(true)
        || context
            .own_session
            .is_some_and(|own| own != process.session_id);
    match (beyond, context.self_elevated, context.service_available) {
        (false, ..) | (true, true, _) => Reach::Direct,
        (true, false, true) => Reach::Service,
        (true, false, false) => Reach::Denied,
    }
}

/// Previews `engine`'s rules against `processes`. With `only`, rows are made
/// for that rule alone (every rule still gets its summary).
pub fn preview<'a>(
    engine: &RuleEngine,
    processes: impl IntoIterator<Item = CurrentProcess<'a>>,
    context: &Context,
    only: Option<&str>,
    mut read_affinity: impl FnMut(u32, i64) -> Result<AffinityRead, ActionError>,
) -> RulePreview {
    let rules = engine.rules();
    // The engine skips instances whose identity is not known yet.
    let processes: Vec<CurrentProcess> = processes
        .into_iter()
        .filter(|p| p.create_time > 0)
        .collect();
    let mut summaries: Vec<RuleSummary> = rules
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            let active = rule.enabled && rule.has_instance_action();
            let key = rule.name.trim().to_lowercase();
            RuleSummary {
                rule_id: rule.id.clone(),
                active,
                shadowed: active && engine.by_name.get(&key) != Some(&index),
                matched: 0,
                truncated: false,
                affinity_unsupported: false,
            }
        })
        .collect();
    let mut rows: Vec<PreviewRow> = Vec::new();
    let mut listed = vec![0usize; rules.len()];
    let mut reads_left = context.limits.affinity_reads;
    let deadline = Instant::now() + context.limits.affinity_budget;
    let mut name = String::new();
    for process in &processes {
        lowercase_into(&mut name, process.name);
        let Some(matched) = engine.match_process(&name) else {
            continue;
        };
        let rule = &rules[matched.index];
        let summary = &mut summaries[matched.index];
        summary.matched += 1;
        summary.affinity_unsupported |= matched.unsupported;
        if only.is_some_and(|id| id != rule.id) {
            continue;
        }
        if listed[matched.index] >= context.limits.per_rule {
            summary.truncated = true;
            continue;
        }
        let row = row_for(
            rule,
            matched,
            process,
            context,
            &mut reads_left,
            deadline,
            &mut read_affinity,
        );
        if let Some(row) = row {
            listed[matched.index] += 1;
            rows.push(row);
        } else {
            // It exited between the sample and the read.
            summaries[matched.index].matched -= 1;
        }
    }
    let power = if rules.iter().any(|r| r.enabled && r.has_power_action()) {
        matching_power_rules(rules, processes.iter().map(|p| p.name))
            .into_iter()
            .filter(|r| only.is_none_or(|id| id == r.id))
            .map(|r| PowerPreview {
                rule_id: r.id.clone(),
                power_plan: r.power_plan.clone(),
                keep_awake: r.keep_awake,
            })
            .collect()
    } else {
        Vec::new()
    };
    RulePreview {
        rules: summaries,
        rows,
        power,
    }
}

/// The row for one process, or None when it is gone.
fn row_for(
    rule: &ProcessRule,
    matched: Matched,
    process: &CurrentProcess,
    context: &Context,
    reads_left: &mut usize,
    deadline: Instant,
    read_affinity: &mut impl FnMut(u32, i64) -> Result<AffinityRead, ActionError>,
) -> Option<PreviewRow> {
    let mut changes = instance_changes(rule, process);
    let mut affinity_unsupported = matched.unsupported;
    let mut denied = false;
    let mut failed = false;
    let mut unknown = false;
    if let Some(target) = matched.affinity {
        if *reads_left == 0 || Instant::now() >= deadline {
            unknown = true;
        } else {
            *reads_left -= 1;
            match read_affinity(process.pid, process.create_time) {
                Ok(read) if read.current.group != target.group => affinity_unsupported = true,
                Ok(read) if target.mask & !read.allowed != 0 => failed = true,
                Ok(read) if read.current == target => {}
                Ok(read) => changes.push(Change::Affinity {
                    from: read.current.into(),
                    to: target.into(),
                }),
                Err(ActionError::NotFound) => return None,
                Err(ActionError::AccessDenied) => denied = true,
                Err(ActionError::Unsupported) => affinity_unsupported = true,
                Err(_) => unknown = true,
            }
        }
    }
    // A rule whose only setting is processors the machine cannot give is
    // never run on the process.
    let runs = rule.has_non_affinity_action() || matched.affinity.is_some();
    let reach = reach(process, context);
    let verdict = if !runs {
        Verdict::Unsupported
    } else if denied || matches!(reach, Reach::Denied) {
        Verdict::LikelyDenied
    } else if failed {
        Verdict::LikelyFailed
    } else if unknown {
        Verdict::Unknown
    } else if changes.is_empty() {
        if affinity_unsupported {
            Verdict::Unsupported
        } else {
            Verdict::AlreadySet
        }
    } else if matches!(reach, Reach::Service) {
        Verdict::ViaService
    } else {
        Verdict::WillChange
    };
    Some(PreviewRow {
        rule_id: rule.id.clone(),
        name: process.name.to_string(),
        pid: process.pid,
        create_time: process.create_time,
        verdict,
        changes,
        affinity_unsupported,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashSet};

    use super::{
        Change, Context, CurrentProcess, Limits, PreviewRow, ProcessorSet, RulePreview, Verdict,
        preview,
    };
    use crate::actions::{ActionError, AffinityMask, AffinityRead, Priority};
    use crate::hardware::{CorePreset, CpuInfo, CpuThread};
    use crate::power::KeepAwake;
    use crate::rules::{AffinityRule, ProcessRule, RuleEngine};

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

    fn rule(id: &str, name: &str) -> ProcessRule {
        ProcessRule {
            id: id.into(),
            name: name.into(),
            enabled: true,
            ..Default::default()
        }
    }

    fn pinned(id: &str, name: &str, list: &[u8], reserve: bool) -> ProcessRule {
        ProcessRule {
            affinity: Some(AffinityRule::Processors {
                group: 0,
                processors: list.to_vec(),
            }),
            reserve,
            ..rule(id, name)
        }
    }

    fn engine(rules: Vec<ProcessRule>) -> RuleEngine {
        let mut engine = RuleEngine::with_cpu(hybrid());
        engine.set_rules(rules);
        engine
    }

    fn process(pid: u32, name: &str) -> CurrentProcess<'_> {
        CurrentProcess {
            pid,
            create_time: i64::from(pid) + 100,
            name,
            base_priority: 8,
            efficiency: false,
            elevated: Some(false),
            session_id: 1,
        }
    }

    fn context() -> Context {
        Context {
            self_elevated: false,
            service_available: false,
            own_session: Some(1),
            limits: Limits::default(),
        }
    }

    /// A process that runs on every processor of the machine.
    fn everywhere(_: u32, _: i64) -> Result<AffinityRead, ActionError> {
        Ok(AffinityRead {
            current: AffinityMask {
                group: 0,
                mask: 0xff,
            },
            allowed: 0xff,
        })
    }

    fn count_by_verdict(rows: &[PreviewRow]) -> std::collections::HashMap<Verdict, usize> {
        let mut counts = std::collections::HashMap::new();
        for row in rows {
            *counts.entry(row.verdict).or_insert(0) += 1;
        }
        counts
    }

    fn run(engine: &RuleEngine, processes: &[CurrentProcess], context: &Context) -> RulePreview {
        preview(engine, processes.iter().copied(), context, None, everywhere)
    }

    fn set(group: u16, processors: &[u8]) -> ProcessorSet {
        ProcessorSet {
            group,
            processors: processors.to_vec(),
        }
    }

    #[test]
    fn the_preview_matches_exactly_what_applying_would_run() {
        let mut off = rule("off", "off.exe");
        off.enabled = false;
        off.efficiency = Some(true);
        let rules = vec![
            ProcessRule {
                priority: Some(Priority::High),
                ..rule("first", "Game.EXE")
            },
            // A second rule for the same program never runs.
            ProcessRule {
                efficiency: Some(true),
                ..rule("shadowed", "game.exe")
            },
            ProcessRule {
                priority: Some(Priority::Idle),
                ..pinned("tool", "tool.exe", &[0, 1, 2], false)
            },
            pinned("game-cores", "pin.exe", &[0, 1], true),
            // All of its processors are reserved by "game-cores".
            pinned("lost", "lost.exe", &[1], false),
            // Processor 9 is not on this machine.
            pinned("gone", "gone.exe", &[0, 9], false),
            perf_rule(),
            ProcessRule {
                priority: Some(Priority::Idle),
                ..pinned("both", "both.exe", &[9], false)
            },
            off,
            // Nothing to do per process.
            ProcessRule {
                power_plan: Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into()),
                ..rule("power", "power.exe")
            },
        ];
        let engine_for_preview = engine(rules.clone());
        let names = [
            "GAME.exe",
            "game.exe",
            "Tool.Exe",
            "pin.exe",
            "lost.exe",
            "gone.exe",
            "perf.exe",
            "both.exe",
            "off.exe",
            "power.exe",
            "unrelated.exe",
        ];
        let processes: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| process(i as u32 + 1, name))
            .collect();
        let shown = run(&engine_for_preview, &processes, &context());

        let mut live = engine(rules);
        let mut executed = BTreeSet::new();
        let mut affinities = std::collections::HashMap::new();
        live.apply_with(
            processes.iter().map(|p| (p.pid, p.create_time, p.name)),
            |rule, affinity, pid, _| {
                executed.insert((rule.id.clone(), pid));
                affinities.insert((rule.id.clone(), pid), affinity);
                Ok(())
            },
        );
        // Every process the engine ran a rule on has a row, and a row exists
        // only for those, except processes whose rule had nothing left to run.
        let ran: BTreeSet<(String, u32)> = shown
            .rows
            .iter()
            .filter(|row| {
                !(row.verdict == Verdict::Unsupported
                    && engine_for_preview
                        .rules()
                        .iter()
                        .find(|r| r.id == row.rule_id)
                        .is_some_and(|r| !r.has_non_affinity_action()))
            })
            .map(|row| (row.rule_id.clone(), row.pid))
            .collect();
        assert_eq!(ran, executed);
        assert!(!executed.is_empty());
        // The processors the engine would hand over are the ones the row shows.
        for row in &shown.rows {
            let target = affinities.get(&(row.rule_id.clone(), row.pid));
            let shown_to = row.changes.iter().find_map(|c| match c {
                Change::Affinity { to, .. } => Some(to.clone()),
                _ => None,
            });
            if let Some(Some(mask)) = target {
                assert_eq!(shown_to, Some(ProcessorSet::from(*mask)), "{}", row.rule_id);
            }
        }
        // The reservation shows in the preview exactly as in the engine.
        let tool = shown.rows.iter().find(|r| r.rule_id == "tool").unwrap();
        assert!(tool.changes.contains(&Change::Affinity {
            from: set(0, &[0, 1, 2, 3, 4, 5, 6, 7]),
            to: set(0, &[2]),
        }));
        // And the unsupported ones are told apart.
        let by_id = |id: &str| shown.rows.iter().find(|r| r.rule_id == id);
        assert_eq!(by_id("lost").unwrap().verdict, Verdict::Unsupported);
        assert_eq!(by_id("gone").unwrap().verdict, Verdict::Unsupported);
        let both = by_id("both").unwrap();
        assert!(both.affinity_unsupported);
        assert_eq!(both.verdict, Verdict::WillChange);
        assert!(by_id("off").is_none() && by_id("shadowed").is_none());
        assert!(by_id("power").is_none());
    }

    /// A rule for the performance cores (processors 0 to 3) of `hybrid()`.
    fn perf_rule() -> ProcessRule {
        ProcessRule {
            affinity: Some(AffinityRule::Cores {
                preset: CorePreset::Performance,
            }),
            ..rule("perf", "perf.exe")
        }
    }

    #[test]
    fn a_preset_gives_the_cpu_kind_and_a_disabled_or_hidden_rule_matches_nothing() {
        let mut off = pinned("off", "game.exe", &[0], false);
        off.enabled = false;
        let engine = engine(vec![perf_rule(), off]);
        let processes = [process(1, "perf.exe"), process(2, "game.exe")];
        let shown = run(&engine, &processes, &context());
        assert_eq!(shown.rows.len(), 1);
        assert_eq!(
            shown.rows[0].changes,
            [Change::Affinity {
                from: set(0, &[0, 1, 2, 3, 4, 5, 6, 7]),
                to: set(0, &[0, 1, 2, 3]),
            }]
        );
        let off = shown.rules.iter().find(|r| r.rule_id == "off").unwrap();
        assert_eq!((off.active, off.matched), (false, 0));
    }

    #[test]
    fn duplicate_names_leave_the_second_rule_shadowed_with_no_matches() {
        let engine = engine(vec![
            ProcessRule {
                priority: Some(Priority::High),
                ..rule("a", "dup.exe")
            },
            ProcessRule {
                priority: Some(Priority::Idle),
                ..rule("b", " DUP.exe ")
            },
        ]);
        let shown = run(
            &engine,
            &[process(1, "dup.exe"), process(2, "DUP.EXE")],
            &context(),
        );
        let summary = |id: &str| {
            shown
                .rules
                .iter()
                .find(|r| r.rule_id == id)
                .unwrap()
                .clone()
        };
        assert_eq!((summary("a").shadowed, summary("a").matched), (false, 2));
        assert_eq!((summary("b").shadowed, summary("b").matched), (true, 0));
        assert!(shown.rows.iter().all(|r| r.rule_id == "a"));
    }

    #[test]
    fn efficiency_and_priority_are_worked_out_in_the_order_the_engine_applies_them() {
        let case = |rule: ProcessRule, base: i32, efficiency: bool| {
            let engine = engine(vec![rule]);
            let mut p = process(1, "x.exe");
            p.base_priority = base;
            p.efficiency = efficiency;
            run(&engine, &[p], &context()).rows.remove(0)
        };
        let eco_on = ProcessRule {
            efficiency: Some(true),
            ..rule("r", "x.exe")
        };
        // Efficiency mode on also sets idle priority.
        let row = case(eco_on.clone(), 8, false);
        assert_eq!(
            row.changes,
            [
                Change::Efficiency {
                    from: false,
                    to: true
                },
                Change::Priority {
                    from: Some(Priority::Normal),
                    to: Priority::Idle
                }
            ]
        );
        assert_eq!(row.verdict, Verdict::WillChange);
        // An explicit priority in the same rule wins over that.
        let both = ProcessRule {
            priority: Some(Priority::High),
            ..eco_on.clone()
        };
        let row = case(both, 8, false);
        assert!(row.changes.contains(&Change::Priority {
            from: Some(Priority::Normal),
            to: Priority::High
        }));
        // Already in efficiency mode at idle priority: nothing to change.
        let row = case(eco_on.clone(), 4, true);
        assert_eq!((row.changes.len(), row.verdict), (0, Verdict::AlreadySet));
        // Turned off: idle goes back to normal, other priorities stay.
        let eco_off = ProcessRule {
            efficiency: Some(false),
            ..rule("r", "x.exe")
        };
        let row = case(eco_off.clone(), 4, true);
        assert_eq!(
            row.changes,
            [
                Change::Efficiency {
                    from: true,
                    to: false
                },
                Change::Priority {
                    from: Some(Priority::Idle),
                    to: Priority::Normal
                }
            ]
        );
        let row = case(eco_off, 13, true);
        assert_eq!(
            row.changes,
            [Change::Efficiency {
                from: true,
                to: false
            }]
        );
        // A base priority between two classes is a change to any class.
        let high = ProcessRule {
            priority: Some(Priority::High),
            ..rule("r", "x.exe")
        };
        let row = case(high, 9, false);
        assert_eq!(
            row.changes,
            [Change::Priority {
                from: None,
                to: Priority::High
            }]
        );
    }

    #[test]
    fn processor_sets_are_compared_with_what_the_process_has() {
        let engine = engine(vec![pinned("p", "x.exe", &[0, 1], false)]);
        let one = |read: Result<AffinityRead, ActionError>| {
            preview(
                &engine,
                [process(1, "x.exe")],
                &context(),
                None,
                move |_, _| read.clone(),
            )
            .rows
            .remove(0)
        };
        let read = |group, mask, allowed| {
            Ok(AffinityRead {
                current: AffinityMask { group, mask },
                allowed,
            })
        };
        assert_eq!(one(read(0, 0b11, 0xff)).verdict, Verdict::AlreadySet);
        let row = one(read(0, 0xff, 0xff));
        assert_eq!(row.verdict, Verdict::WillChange);
        // The processors the process may not use make Windows refuse.
        assert_eq!(one(read(0, 0b100, 0b100)).verdict, Verdict::LikelyFailed);
        // A process in another group, or across groups, cannot be pinned.
        assert_eq!(one(read(1, 0b1, 0b1)).verdict, Verdict::Unsupported);
        assert_eq!(
            one(Err(ActionError::Unsupported)).verdict,
            Verdict::Unsupported
        );
        assert_eq!(
            one(Err(ActionError::AccessDenied)).verdict,
            Verdict::LikelyDenied
        );
        assert_eq!(
            one(Err(ActionError::Os("x".into()))).verdict,
            Verdict::Unknown
        );
        // A process that exited leaves no row and is not counted.
        let shown = preview(&engine, [process(1, "x.exe")], &context(), None, |_, _| {
            Err(ActionError::NotFound)
        });
        assert!(shown.rows.is_empty());
        assert_eq!(shown.rules[0].matched, 0);
    }

    #[test]
    fn nothing_is_read_for_a_rule_without_processors() {
        let engine = engine(vec![ProcessRule {
            priority: Some(Priority::High),
            ..rule("p", "x.exe")
        }]);
        let mut reads = 0;
        let shown = preview(
            &engine,
            [process(1, "x.exe"), process(2, "y.exe")],
            &context(),
            None,
            |_, _| {
                reads += 1;
                Err(ActionError::NotFound)
            },
        );
        assert_eq!((reads, shown.rows.len()), (0, 1));
    }

    #[test]
    fn rights_decide_between_direct_service_and_denied() {
        let engine = engine(vec![ProcessRule {
            priority: Some(Priority::High),
            ..rule("p", "x.exe")
        }]);
        let verdict = |elevated: Option<bool>, session: u32, me: bool, service: bool| {
            let mut p = process(1, "x.exe");
            p.elevated = elevated;
            p.session_id = session;
            let ctx = Context {
                self_elevated: me,
                service_available: service,
                ..context()
            };
            run(&engine, &[p], &ctx).rows[0].verdict
        };
        assert_eq!(verdict(Some(false), 1, false, false), Verdict::WillChange);
        assert_eq!(verdict(None, 1, false, false), Verdict::WillChange);
        assert_eq!(verdict(Some(true), 1, false, false), Verdict::LikelyDenied);
        assert_eq!(verdict(Some(true), 1, false, true), Verdict::ViaService);
        // Another session: other users and services.
        assert_eq!(verdict(None, 0, false, false), Verdict::LikelyDenied);
        assert_eq!(verdict(None, 0, false, true), Verdict::ViaService);
        // GoodGood running as administrator reaches them itself.
        assert_eq!(verdict(Some(true), 1, true, false), Verdict::WillChange);
        assert_eq!(verdict(None, 0, true, true), Verdict::WillChange);
        // Applying runs even when nothing differs, so it is refused all the same.
        let mut already = process(1, "x.exe");
        already.base_priority = 13;
        already.elevated = Some(true);
        assert_eq!(
            run(&engine, &[already], &context()).rows[0].verdict,
            Verdict::LikelyDenied
        );
        already.elevated = Some(false);
        assert_eq!(
            run(&engine, &[already], &context()).rows[0].verdict,
            Verdict::AlreadySet
        );
    }

    #[test]
    fn rows_per_rule_and_processor_reads_are_limited() {
        let engine = engine(vec![pinned("p", "x.exe", &[0, 1], false)]);
        let processes: Vec<_> = (1..=30).map(|pid| process(pid, "x.exe")).collect();
        let ctx = Context {
            limits: Limits {
                per_rule: 10,
                ..Limits::default()
            },
            ..context()
        };
        let mut reads = 0;
        let shown = preview(&engine, processes.iter().copied(), &ctx, None, |_, _| {
            reads += 1;
            everywhere(0, 0)
        });
        assert_eq!(shown.rows.len(), 10);
        assert_eq!(reads, 10);
        assert_eq!(shown.rules[0].matched, 30);
        assert!(shown.rules[0].truncated);
        // Past the read allowance the answer is not known, not guessed.
        let ctx = Context {
            limits: Limits {
                affinity_reads: 4,
                ..Limits::default()
            },
            ..context()
        };
        let shown = run(&engine, &processes, &ctx);
        let counts = count_by_verdict(&shown.rows);
        assert_eq!(counts[&Verdict::WillChange], 4);
        assert_eq!(counts[&Verdict::Unknown], 26);
        // And past the time allowance.
        let ctx = Context {
            limits: Limits {
                affinity_budget: std::time::Duration::ZERO,
                ..Limits::default()
            },
            ..context()
        };
        let shown = run(&engine, &processes, &ctx);
        assert!(shown.rows.iter().all(|r| r.verdict == Verdict::Unknown));
    }

    #[test]
    fn one_rule_can_be_asked_for_and_unknown_identities_are_skipped() {
        let engine = engine(vec![
            ProcessRule {
                priority: Some(Priority::High),
                ..rule("a", "a.exe")
            },
            ProcessRule {
                priority: Some(Priority::High),
                ..rule("b", "b.exe")
            },
        ]);
        let mut unknown = process(3, "a.exe");
        unknown.create_time = -1;
        let mut zero = process(4, "a.exe");
        zero.create_time = 0;
        let processes = [process(1, "a.exe"), process(2, "b.exe"), unknown, zero];
        let shown = preview(&engine, processes, &context(), Some("a"), everywhere);
        assert_eq!(shown.rows.iter().map(|r| r.pid).collect::<Vec<_>>(), [1]);
        let by = |id: &str| {
            shown
                .rules
                .iter()
                .find(|r| r.rule_id == id)
                .unwrap()
                .matched
        };
        assert_eq!((by("a"), by("b")), (1, 1));
    }

    #[test]
    fn power_rules_show_when_their_program_is_running() {
        let power = ProcessRule {
            power_plan: Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into()),
            keep_awake: Some(KeepAwake::Display),
            ..rule("p", "Render.exe")
        };
        let mut off = rule("off", "other.exe");
        off.enabled = false;
        off.keep_awake = Some(KeepAwake::System);
        let engine = engine(vec![power, off]);
        let shown = run(
            &engine,
            &[process(1, "render.EXE"), process(2, "other.exe")],
            &context(),
        );
        assert_eq!(shown.power.len(), 1);
        assert_eq!(shown.power[0].rule_id, "p");
        assert_eq!(shown.power[0].keep_awake, Some(KeepAwake::Display));
        assert!(shown.rows.is_empty());
        let none = run(&engine, &[process(2, "other.exe")], &context());
        assert!(none.power.is_empty());
    }

    #[test]
    fn processor_sets_list_the_numbers_not_a_mask() {
        let all = ProcessorSet::from(AffinityMask {
            group: 2,
            mask: u64::MAX,
        });
        assert_eq!(all.processors.len(), 64);
        assert_eq!(all.processors[63], 63);
        let some = ProcessorSet::from(AffinityMask {
            group: 0,
            mask: 0b1010_0001,
        });
        assert_eq!(some.processors, [0, 5, 7]);
    }

    #[test]
    fn previewing_changes_nothing_the_engine_remembers() {
        // The same engine still applies everything once afterwards.
        let rules = vec![ProcessRule {
            priority: Some(Priority::High),
            ..rule("p", "x.exe")
        }];
        let mut engine = engine(rules);
        let processes = [process(1, "x.exe")];
        let _ = run(&engine, &processes, &context());
        let mut ran = HashSet::new();
        engine.apply_with(
            processes.iter().map(|p| (p.pid, p.create_time, p.name)),
            |_, _, pid, _| {
                ran.insert(pid);
                Ok(())
            },
        );
        assert_eq!(ran, HashSet::from([1]));
        assert_eq!(engine.stats()["p"].applied, 1);
    }

    #[test]
    fn a_cpu_cap_is_previewed_as_a_change() {
        let rule = ProcessRule {
            cpu_cap: Some(40),
            ..rule("cap", "cap.exe")
        };
        let engine = engine(vec![rule]);
        let processes = [process(1, "cap.exe")];
        let previewed = run(&engine, &processes, &context());
        assert_eq!(previewed.rows.len(), 1);
        assert_eq!(previewed.rows[0].verdict, Verdict::WillChange);
        assert!(
            previewed.rows[0]
                .changes
                .contains(&Change::CpuCap { percent: 40 })
        );
    }
}
