//! Applying a plan and undoing it.
//!
//! What is written was saved first. A step is saved as `Started`, written, read
//! back and only then `Applied`; a process that ends anywhere in between leaves
//! a record from which every value can still be put back.

use std::cmp::Reverse;
use std::collections::HashSet;

use serde::Serialize;

use super::plan::{Edit, Effect, Plan, Step};
use super::store::{Record, SCHEMA, Saved, State, Store};
use super::targets::{self, AccountField};
use super::{Change, Error, Kind, Setting, Start, System, Target};
use crate::audit::catalog;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemOutcome {
    pub item: String,
    pub result: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

/// `audit.outcome.<name>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Applied,
    /// Not started: the values it replaces could not be saved.
    NotSaved,
    /// The value changed since the plan was made; nothing was written.
    ChangedMeanwhile,
    /// Failed, and what was written was put back.
    Reverted,
    /// Failed, and putting back failed too: a person has to look.
    Inconsistent,
    /// An item it depends on failed.
    NotReached,
    RolledBack,
    /// Undone except for a removed secret.
    PartlyRolledBack,
    /// Someone changed the value after it was applied: left as it is.
    ChangedByOthers,
    /// The record names a target or value this version does not write.
    Refused,
    /// Another applied item stands on this one: undo that first.
    StillNeeded,
}

/// The table an id is looked up in: `targets::find`, or a test's own.
type Find = fn(&str) -> Option<&'static Target>;

const ERROR_INVALID_DATA: u32 = 13;
const ERROR_ARITHMETIC_OVERFLOW: u32 = 534;
const MISMATCH: Error = Error::new("verify", ERROR_INVALID_DATA);

/// Applies the steps in order. `now` is Unix ms.
pub fn apply(plan: &Plan, system: &dyn System, store: &dyn Store, now: i64) -> Vec<ItemOutcome> {
    apply_with(targets::find, plan, system, store, now)
}

/// Undoes the applied records, newest first: all, or those of `items`. Also
/// settles records a process left `Started`.
pub fn rollback(
    items: Option<&[String]>,
    system: &dyn System,
    store: &dyn Store,
) -> Result<Vec<ItemOutcome>, Error> {
    rollback_with(targets::find, items, system, store)
}

fn apply_with(
    find: Find,
    plan: &Plan,
    system: &dyn System,
    store: &dyn Store,
    now: i64,
) -> Vec<ItemOutcome> {
    let mut last = store.records().map(|records| {
        records
            .iter()
            .map(|record| record.sequence)
            .max()
            .unwrap_or(0)
    });
    let mut failed = Vec::new();
    let mut outcomes = Vec::new();
    for step in &plan.steps {
        let (result, error) = if step.after.is_some_and(|item| failed.contains(&item)) {
            (Outcome::NotReached, None)
        } else {
            match &mut last {
                Ok(last) => match last.checked_add(1) {
                    Some(next) => {
                        *last = next;
                        run(find, step, system, store, next, now)
                    }
                    // A sequence past `u64::MAX` would wrap into older records.
                    None => (
                        Outcome::NotSaved,
                        Some(Error::new("record sequence", ERROR_ARITHMETIC_OVERFLOW)),
                    ),
                },
                // Without the records there is no knowing which numbers are free.
                Err(error) => (Outcome::NotSaved, Some(*error)),
            }
        };
        if result != Outcome::Applied {
            failed.push(step.item);
        }
        outcomes.push(ItemOutcome {
            item: step.item.into(),
            result,
            effect: (result == Outcome::Applied).then_some(step.effect),
            error,
        });
    }
    outcomes
}

fn run(
    find: Find,
    step: &Step,
    system: &dyn System,
    store: &dyn Store,
    sequence: u64,
    now: i64,
) -> (Outcome, Option<Error>) {
    // Nothing is written that `rollback` would later refuse to undo.
    let known = step
        .edits
        .iter()
        .all(|edit| find(edit.change.target.id) == Some(edit.change.target));
    if !known || !allowed(step.item, &step.edits) {
        return (Outcome::Refused, None);
    }
    for edit in &step.edits {
        match system.read(edit.change.target) {
            Ok(current) if current == edit.before => {}
            Ok(_) => return (Outcome::ChangedMeanwhile, None),
            Err(error) => return (Outcome::NotSaved, Some(error)),
        }
    }
    // The plan was made before the store lock, so check again that growth of
    // the audit policy will not meet a machine that halts when auditing fails.
    if step.item == "W-40" {
        let Some(crash) = find("lsa.crashOnAuditFail") else {
            return (Outcome::Refused, None);
        };
        match system.read(crash) {
            Ok(Setting::Number(0) | Setting::Missing) => {}
            Ok(_) => return (Outcome::ChangedMeanwhile, None),
            Err(error) => return (Outcome::NotSaved, Some(error)),
        }
        match system.restart_pending("W-50") {
            Ok(false) => {}
            Ok(true) => return (Outcome::ChangedMeanwhile, None),
            Err(error) => return (Outcome::NotSaved, Some(error)),
        }
    }
    let marked = step.effect == Effect::Restart;
    if marked && let Err(error) = system.mark_restart(step.item) {
        return (Outcome::NotSaved, Some(error));
    }
    let mut record = Record {
        schema: SCHEMA,
        sequence,
        item: step.item.into(),
        at: now,
        state: State::Started,
        values: step
            .edits
            .iter()
            .map(|edit| Saved {
                target: edit.change.target.id.into(),
                before: edit.before.clone(),
                after: edit.change.setting.clone(),
            })
            .collect(),
    };
    if let Err(error) = store.put(&record) {
        // Nothing was written, so nothing waits for a restart.
        if marked {
            let _ = system.clear_restart(step.item);
        }
        return (Outcome::NotSaved, Some(error));
    }
    // A removed secret cannot come back, so it goes only once the rest holds.
    let (kept, secrets): (Vec<&Edit>, Vec<&Edit>) = step
        .edits
        .iter()
        .partition(|edit| edit.change.target.reversible());
    let mut failure = make(system, &kept)
        .and_then(|()| make(system, &secrets))
        .err();
    let result = match failure {
        None => Outcome::Applied,
        Some(error) => match revert(system, &kept, &secrets) {
            // It was told to stop, but what it handed to Windows may still
            // write the values: `rollback` has to look again.
            Outcome::Reverted if error.operation == "secedit.wait" => Outcome::Inconsistent,
            result => result,
        },
    };
    if result == Outcome::Reverted
        && marked
        && let Err(error) = system.clear_restart(step.item)
    {
        failure = failure.or(Some(error));
    }
    record.state = match result {
        Outcome::Applied => State::Applied,
        Outcome::Reverted => State::Reverted,
        // Stays `Started` for `rollback` to settle.
        _ => return (result, failure),
    };
    // Should this fail, the record still says `Started`, which `rollback`
    // settles by looking at the values.
    let saved = store.put(&record);
    (result, failure.or(saved.err()))
}

/// Writes one group and reads it back.
fn make(system: &dyn System, edits: &[&Edit]) -> Result<(), Error> {
    if edits.is_empty() {
        return Ok(());
    }
    let changes: Vec<_> = edits.iter().map(|edit| edit.change.clone()).collect();
    system.write(&changes)?;
    for change in &changes {
        if system.read(change.target)? != change.setting {
            return Err(MISMATCH);
        }
    }
    Ok(())
}

/// Puts back what a failed step may have written.
fn revert(system: &dyn System, kept: &[&Edit], secrets: &[&Edit]) -> Outcome {
    let holds = |edit: &&Edit, wanted: &Setting| {
        system
            .read(edit.change.target)
            .is_ok_and(|current| current == *wanted)
    };
    let mut removed = false;
    for edit in secrets {
        match system.read(edit.change.target) {
            Ok(current) if current == edit.before => {}
            Ok(current) if current == edit.change.setting => removed = true,
            // It may be gone: leave the rest as requested rather than guess.
            _ => return Outcome::Inconsistent,
        }
    }
    if removed {
        // The old state is out of reach. Either the new one is complete after
        // all, or a person has to look.
        let complete = kept
            .iter()
            .chain(secrets)
            .all(|edit| holds(edit, &edit.change.setting));
        return if complete {
            Outcome::Applied
        } else {
            Outcome::Inconsistent
        };
    }
    let back = |edit: &&Edit| {
        system
            .read(edit.change.target)
            .is_ok_and(|current| is_back(edit.change.target, &current, &edit.before))
    };
    if !kept.iter().all(back) {
        let changes: Vec<_> = kept
            .iter()
            .map(|edit| Change {
                target: edit.change.target,
                setting: restored(edit.change.target, &edit.before),
            })
            .collect();
        // Whatever the write reports, reading back is what counts.
        let _ = put_back(system, &changes);
    }
    if kept.iter().all(back) {
        Outcome::Reverted
    } else {
        Outcome::Inconsistent
    }
}

/// Writes the group. Where that fails, the values that stand alone are tried
/// one by one, so that one service that will not start does not hold up the
/// others. The first error is the one returned.
fn put_back(system: &dyn System, changes: &[Change]) -> Result<(), Error> {
    let written = system.write(changes);
    if written.is_err() && changes.len() > 1 {
        for change in changes {
            let grouped = matches!(change.target.kind, Kind::Account(_) | Kind::Template(_));
            let there = system
                .read(change.target)
                .is_ok_and(|current| current == change.setting);
            if !grouped && !there {
                let _ = system.write(std::slice::from_ref(change));
            }
        }
    }
    written
}

fn rollback_with(
    find: Find,
    items: Option<&[String]>,
    system: &dyn System,
    store: &dyn Store,
) -> Result<Vec<ItemOutcome>, Error> {
    let records = store.records()?;
    // Undo W-40 before W-50: the longer audit trail goes before "shut down
    // when auditing fails" comes back, whichever was recorded first.
    let mut order: Vec<&Record> = records
        .iter()
        .filter(|record| matches!(record.state, State::Started | State::Applied))
        .collect();
    order.sort_by_key(|record| {
        let group = match record.item.as_str() {
            "W-40" => 0,
            "W-50" => 2,
            _ => 1,
        };
        (group, Reverse(record.sequence))
    });
    // Active records not yet undone: a W-40 in here still leaves its audit
    // trail in place when W-50 is undone.
    let mut remaining: HashSet<u64> = order.iter().map(|record| record.sequence).collect();
    // Newer changes that are still in place: an older record must not write
    // over them.
    let mut standing: Vec<&Record> = Vec::new();
    let mut outcomes = Vec::new();
    for record in &order {
        let record = *record;
        if items.is_some_and(|items| !items.contains(&record.item)) {
            standing.push(record);
            continue;
        }
        let audit_trail_remains = record.item == "W-50"
            && order
                .iter()
                .any(|other| other.item == "W-40" && remaining.contains(&other.sequence));
        // With "shut down when auditing fails" back on, the longer audit trail
        // of W-40 could stop the machine.
        let (result, mut error) = if audit_trail_remains {
            (Outcome::StillNeeded, None)
        } else {
            undo(find, record, &standing, system, store)
        };
        // A record left half written is settled once what it changed is back,
        // even where someone else has changed another value since: repeating
        // the rollback must not report the same external change forever.
        let settled = matches!(result, Outcome::RolledBack | Outcome::PartlyRolledBack)
            || result == Outcome::ChangedByOthers && record.state == State::Started;
        if settled {
            remaining.remove(&record.sequence);
            let saved = store.put(&Record {
                state: State::RolledBack,
                ..record.clone()
            });
            error = error.or(saved.err());
            if let Err(clear) = system.clear_restart(&record.item) {
                error = error.or(Some(clear));
            }
        } else {
            standing.push(record);
        }
        outcomes.push(ItemOutcome {
            item: record.item.clone(),
            result,
            effect: None,
            error,
        });
    }
    Ok(outcomes)
}

fn undo(
    find: Find,
    record: &Record,
    standing: &[&Record],
    system: &dyn System,
    store: &dyn Store,
) -> (Outcome, Option<Error>) {
    let Some(edits) = edits_of(find, record) else {
        return (Outcome::Refused, None);
    };
    // The whole group, as some values are only accepted together; those someone
    // else has changed are left out.
    let mut changes = Vec::new();
    let (mut write, mut others, mut lost) = (false, false, false);
    let mut covered = false;
    for edit in &edits {
        let target = edit.change.target;
        let current = match system.read(target) {
            Ok(current) => current,
            Err(error) => return (Outcome::Inconsistent, Some(error)),
        };
        if !target.reversible() {
            lost |= edit.before == Setting::Secret && current == Setting::Missing;
            continue;
        }
        if is_back(target, &current, &edit.before) {
            changes.push(Change {
                target,
                setting: current,
            });
            continue;
        }
        let ours = current == edit.change.setting
            || same_start(&current, &edit.change.setting)
            || record.state == State::Started
                && halfway(&current, &edit.before, &edit.change.setting);
        let setting = restored(target, &edit.before);
        let newer = standing
            .iter()
            .any(|newer| overrides(newer, target, &current, &setting));
        if ours && !newer {
            write = true;
            changes.push(Change { target, setting });
        } else {
            covered |= newer;
            others = true;
        }
    }
    // An applied record is undone as a whole or not at all; one left half
    // written is cleaned up value by value.
    if others && (record.state == State::Applied || !write) {
        let result = if covered {
            Outcome::StillNeeded
        } else {
            Outcome::ChangedByOthers
        };
        return (result, None);
    }
    if write {
        // Says that the values may be part old and part new, should this
        // process end here. Both are saved either way, so a failure to say it
        // does not stop the restore.
        let _ = store.put(&Record {
            state: State::Started,
            ..record.clone()
        });
        let written = put_back(system, &changes);
        for change in &changes {
            match system.read(change.target) {
                Ok(current) if is_back(change.target, &current, &change.setting) => {}
                Ok(_) => return (Outcome::Inconsistent, written.err().or(Some(MISMATCH))),
                Err(error) => return (Outcome::Inconsistent, Some(error)),
            }
        }
    }
    let result = if others {
        Outcome::ChangedByOthers
    } else if lost {
        Outcome::PartlyRolledBack
    } else {
        Outcome::RolledBack
    };
    (result, None)
}

/// The record's values as edits, or `None` when it asks for anything this
/// version would not write.
fn edits_of(find: Find, record: &Record) -> Option<Vec<Edit>> {
    if record.schema != SCHEMA {
        return None;
    }
    let edits = record
        .values
        .iter()
        .map(|saved| {
            Some(Edit {
                change: Change {
                    target: find(&saved.target)?,
                    setting: saved.after.clone(),
                },
                before: saved.before.clone(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    allowed(&record.item, &edits).then_some(edits)
}

/// Whether an item's edits may be written and later undone.
fn allowed(item: &str, edits: &[Edit]) -> bool {
    catalog::find(item).is_some()
        && !edits.is_empty()
        && edits.iter().enumerate().all(|(index, edit)| {
            let Change { target, setting } = &edit.change;
            let change = match target.kind {
                // A secret can only be removed.
                Kind::Secret { .. } => *setting == Setting::Missing,
                // Services are neither installed nor removed.
                Kind::Service(_) => {
                    (edit.before == Setting::Missing) == (*setting == Setting::Missing)
                }
                _ => true,
            };
            change
                && fits(target, &edit.before)
                && fits(target, setting)
                && edits[..index]
                    .iter()
                    .all(|earlier| earlier.change.target.id != target.id)
        })
}

/// Whether this kind of target can hold the value.
pub(super) fn fits(target: &Target, setting: &Setting) -> bool {
    match (target.kind, setting) {
        (Kind::Dword { .. }, Setting::Number(_) | Setting::Missing) => true,
        (Kind::Text { .. }, Setting::Missing) => true,
        // A NUL would cut the string short when written.
        (Kind::Text { .. }, Setting::Text(text)) => text.len() <= 32 * 1024 && !text.contains('\0'),
        (Kind::Secret { .. }, Setting::Secret | Setting::Missing) => true,
        (Kind::Account(field), Setting::Number(number)) => match field {
            AccountField::MinLength => *number <= 256,
            AccountField::History => *number <= 1024,
            AccountField::LockoutThreshold => *number <= 999,
            // Seconds, with the largest value meaning forever.
            AccountField::MaxAge
            | AccountField::MinAge
            | AccountField::LockoutDuration
            | AccountField::LockoutWindow => true,
        },
        (Kind::Template(_) | Kind::Guest, Setting::Number(number)) => *number <= 1,
        (Kind::Service(_), Setting::Service(_) | Setting::Missing) => true,
        (Kind::Audit(_), Setting::Number(number)) => *number <= 3,
        (Kind::LogSize(_), Setting::Number(bytes)) => *bytes > 0,
        _ => false,
    }
}

/// What undoing writes. `CrashOnAuditFail` 2 is what Windows sets once it has
/// already shut ordinary users out; it is never written back.
fn restored(target: &Target, before: &Setting) -> Setting {
    match (target.kind, before) {
        (
            Kind::Dword {
                name: "CrashOnAuditFail",
                ..
            },
            Setting::Number(2),
        ) => Setting::Number(0),
        _ => before.clone(),
    }
}

/// Whether the value is as it was before, or as undoing would leave it.
fn is_back(target: &Target, current: &Setting, before: &Setting) -> bool {
    if let (Kind::LogSize(_), Setting::Number(current), Setting::Number(before)) =
        (target.kind, current, before)
    {
        // Windows rounds a log's size up to 64 KB.
        return current == before || Some(*current) == before.checked_next_multiple_of(64 * 1024);
    }
    current == before || *current == restored(target, before)
}

/// A service that stopped, or was started, by itself is still as it was set.
fn same_start(current: &Setting, after: &Setting) -> bool {
    matches!((current, after), (Setting::Service(current), Setting::Service(after))
        if current.start == after.start)
}

/// A service is written in two moves, so a process that ended between them
/// leaves a mix of the old and the new.
fn halfway(current: &Setting, before: &Setting, after: &Setting) -> bool {
    let (Setting::Service(current), Setting::Service(before), Setting::Service(after)) =
        (current, before, after)
    else {
        return false;
    };
    // Delayed start is set after automatic start, and a disabled service that
    // is to run again is started as manual first.
    let passing = current.start == Start::Auto
        && [before.start, after.start].contains(&Start::AutoDelayed)
        || current.start == Start::Manual && before.start == Start::Disabled && before.running;
    (current.start == before.start || current.start == after.start || passing)
        && (current.running == before.running || current.running == after.running)
}

/// Whether writing `setting` would undo what a newer record put there.
fn overrides(newer: &Record, target: &Target, current: &Setting, setting: &Setting) -> bool {
    newer.values.iter().any(|saved| {
        saved.target == target.id
            && saved.after != *setting
            // One left `Started` may never have written its value.
            && (newer.state == State::Applied || saved.after == *current)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

    use super::super::ServiceSetting;
    use super::super::store::Directory;
    use super::*;

    const fn target(id: &'static str, kind: Kind) -> Target {
        Target { id, kind }
    }

    const fn dword(name: &'static str) -> Kind {
        Kind::Dword { path: "test", name }
    }

    static TABLE: [Target; 8] = [
        target("lsa.crashOnAuditFail", dword("CrashOnAuditFail")),
        target("log", Kind::LogSize("Security")),
        target("audit", Kind::Audit(1)),
        target("logon", dword("AutoAdminLogon")),
        target(
            "password",
            Kind::Secret {
                path: "test",
                name: "DefaultPassword",
            },
        ),
        target("threshold", Kind::Account(AccountField::LockoutThreshold)),
        target("duration", Kind::Account(AccountField::LockoutDuration)),
        target("service", Kind::Service("test")),
    ];

    fn lookup(id: &str) -> Option<&'static Target> {
        TABLE.iter().find(|target| target.id == id)
    }

    fn number(value: u32) -> Setting {
        Setting::Number(value)
    }

    fn service(start: Start, running: bool) -> Setting {
        Setting::Service(ServiceSetting { start, running })
    }

    type Values = BTreeMap<&'static str, Setting>;

    fn original() -> Values {
        BTreeMap::from([
            ("lsa.crashOnAuditFail", number(1)),
            ("log", number(1 << 20)),
            ("audit", number(0)),
            ("logon", number(1)),
            ("password", Setting::Secret),
            ("threshold", number(0)),
            ("duration", number(1800)),
            ("service", service(Start::Auto, true)),
        ])
    }

    #[derive(Debug, Clone, Copy)]
    enum Fault {
        /// Makes this many moves, then fails.
        Fail(usize),
        /// Reports success and writes nothing.
        Pretend,
        /// Makes this many moves, then the process ends.
        Die(usize),
    }

    const FAULTS: [Fault; 7] = [
        Fault::Fail(0),
        Fault::Fail(1),
        Fault::Fail(usize::MAX),
        Fault::Pretend,
        Fault::Die(0),
        Fault::Die(1),
        Fault::Die(usize::MAX),
    ];

    struct Machine {
        values: RefCell<Values>,
        writes: Cell<usize>,
        faults: RefCell<Vec<(usize, Fault)>>,
        unreadable: Cell<Option<&'static str>>,
        marks: RefCell<Vec<String>>,
        no_marks: Cell<bool>,
    }

    impl Machine {
        fn new(faults: &[(usize, Fault)]) -> Self {
            Self {
                values: RefCell::new(original()),
                writes: Cell::new(0),
                faults: RefCell::new(faults.to_vec()),
                unreadable: Cell::new(None),
                marks: RefCell::default(),
                no_marks: Cell::new(false),
            }
        }

        fn get(&self, id: &str) -> Setting {
            self.values.borrow()[id].clone()
        }

        fn set(&self, id: &'static str, setting: Setting) {
            self.values.borrow_mut().insert(id, setting);
        }

        fn repair(&self) {
            self.faults.borrow_mut().clear();
            self.unreadable.set(None);
        }

        /// A service takes two moves, its start type first.
        fn make(&self, changes: &[Change], mut moves: usize) {
            for change in changes {
                let id = lookup(change.target.id).unwrap().id;
                if moves == 0 {
                    return;
                }
                moves -= 1;
                if let Setting::Service(wanted) = change.setting {
                    let Setting::Service(old) = self.get(id) else {
                        panic!("not a service");
                    };
                    self.set(id, service(wanted.start, old.running));
                    if moves == 0 {
                        return;
                    }
                    moves -= 1;
                }
                self.set(id, change.setting.clone());
            }
        }
    }

    impl System for Machine {
        fn read(&self, target: &Target) -> Result<Setting, Error> {
            if self.unreadable.get() == Some(target.id) {
                return Err(Error::new("read", 5));
            }
            Ok(self.get(target.id))
        }

        fn password_ages(&self) -> Result<Vec<u32>, Error> {
            Ok(Vec::new())
        }

        fn mark_restart(&self, item: &str) -> Result<(), Error> {
            if self.no_marks.get() {
                return Err(Error::new("mark", 5));
            }
            self.marks.borrow_mut().push(item.to_owned());
            Ok(())
        }

        fn restart_pending(&self, item: &str) -> Result<bool, Error> {
            Ok(self.marks.borrow().iter().any(|marked| marked == item))
        }

        fn clear_restart(&self, item: &str) -> Result<(), Error> {
            self.marks.borrow_mut().retain(|marked| marked != item);
            Ok(())
        }

        fn write(&self, changes: &[Change]) -> Result<(), Error> {
            let index = self.writes.replace(self.writes.get() + 1);
            let fault = self
                .faults
                .borrow()
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, fault)| *fault);
            match fault {
                None => self.make(changes, usize::MAX),
                Some(Fault::Pretend) => {}
                Some(Fault::Fail(moves)) => {
                    self.make(changes, moves);
                    return Err(Error::new("write", 31));
                }
                Some(Fault::Die(moves)) => {
                    self.make(changes, moves);
                    resume_unwind(Box::new("process ended"));
                }
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Memory {
        records: RefCell<Vec<Record>>,
        puts: Cell<usize>,
        failing: Cell<Option<usize>>,
    }

    impl Store for Memory {
        fn records(&self) -> Result<Vec<Record>, Error> {
            Ok(self.records.borrow().clone())
        }

        fn put(&self, record: &Record) -> Result<(), Error> {
            if self.failing.get() == Some(self.puts.replace(self.puts.get() + 1)) {
                return Err(Error::new("record write", 112));
            }
            let mut records = self.records.borrow_mut();
            records.retain(|old| old.sequence != record.sequence);
            records.push(record.clone());
            records.sort_by_key(|record| record.sequence);
            Ok(())
        }
    }

    fn step(item: &'static str, edits: &[(&str, Setting, Setting)]) -> Step {
        Step {
            item,
            edits: edits
                .iter()
                .map(|(id, before, after)| Edit {
                    change: Change {
                        target: lookup(id).unwrap(),
                        setting: after.clone(),
                    },
                    before: before.clone(),
                })
                .collect(),
            effect: Effect::Now,
            after: None,
        }
    }

    fn plan() -> Plan {
        let old = |id: &str| original()[id].clone();
        let edit = |id: &'static str, after: Setting| (id, old(id), after);
        let mut steps = vec![
            step("W-50", &[edit("lsa.crashOnAuditFail", number(0))]),
            step("W-42", &[edit("log", number(10 << 20))]),
            step("W-40", &[edit("audit", number(3))]),
            step(
                "W-52",
                &[edit("password", Setting::Missing), edit("logon", number(0))],
            ),
            step(
                "W-04",
                &[edit("threshold", number(5)), edit("duration", number(3600))],
            ),
            step("W-18", &[edit("service", service(Start::Disabled, false))]),
        ];
        steps[1].after = Some("W-50");
        steps[2].after = Some("W-42");
        Plan {
            steps,
            skipped: Vec::new(),
        }
    }

    fn run_apply(machine: &Machine, store: &Memory) -> Option<Vec<ItemOutcome>> {
        catch_unwind(AssertUnwindSafe(|| {
            apply_with(lookup, &plan(), machine, store, 0)
        }))
        .ok()
    }

    fn run_rollback(
        machine: &Machine,
        store: &dyn Store,
        items: Option<&[String]>,
    ) -> Option<Vec<ItemOutcome>> {
        catch_unwind(AssertUnwindSafe(|| {
            rollback_with(lookup, items, machine, store).unwrap()
        }))
        .ok()
    }

    fn results(outcomes: &[ItemOutcome]) -> Vec<(&str, Outcome)> {
        outcomes
            .iter()
            .map(|outcome| (outcome.item.as_str(), outcome.result))
            .collect()
    }

    /// Every value that is not as it was is in a record that rollback will use.
    fn assert_saved(machine: &Machine, store: &Memory, case: &str) {
        for (id, was) in original() {
            if machine.get(id) == was {
                continue;
            }
            // A removed secret is past restoring: its record may be closed.
            let closed = id == "password" && machine.get(id) == Setting::Missing;
            let saved = store.records.borrow().iter().any(|record| {
                (closed || matches!(record.state, State::Started | State::Applied))
                    && record
                        .values
                        .iter()
                        .any(|saved| saved.target == id && saved.before == was)
            });
            assert!(saved, "{case}: {id} changed and is not saved");
        }
    }

    fn assert_restored(machine: &Machine, case: &str) {
        for (id, was) in original() {
            let now = machine.get(id);
            let gone = id == "password" && now == Setting::Missing;
            assert!(now == was || gone, "{case}: {id} is {now:?}");
        }
    }

    #[test]
    fn what_is_applied_is_undone_except_a_removed_secret() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        let applied = run_apply(&machine, &store).unwrap();
        assert!(applied.iter().all(|one| one.result == Outcome::Applied));
        assert_eq!(machine.get("password"), Setting::Missing);
        assert_eq!(machine.get("service"), service(Start::Disabled, false));
        let undone = run_rollback(&machine, &store, None).unwrap();
        assert_eq!(
            results(&undone),
            [
                ("W-40", Outcome::RolledBack),
                ("W-18", Outcome::RolledBack),
                ("W-04", Outcome::RolledBack),
                ("W-52", Outcome::PartlyRolledBack),
                ("W-42", Outcome::RolledBack),
                ("W-50", Outcome::RolledBack),
            ]
        );
        assert_restored(&machine, "round trip");
        assert!(run_rollback(&machine, &store, None).unwrap().is_empty());
    }

    /// One or two writes going wrong in any way, and one record write failing:
    /// nothing changes without being saved, the report says what happened, and a
    /// later rollback restores everything that can be.
    #[test]
    fn no_failure_leaves_an_unsaved_change() {
        const WRITES: usize = 9;
        const PUTS: usize = 13;
        let mut faults: Vec<Vec<(usize, Fault)>> = vec![Vec::new()];
        for first in 0..WRITES {
            for one in FAULTS {
                faults.push(vec![(first, one)]);
                for second in first + 1..WRITES {
                    for other in FAULTS {
                        faults.push(vec![(first, one), (second, other)]);
                    }
                }
            }
        }
        for (index, faults) in faults.iter().enumerate() {
            // Record failures are combined with up to one write fault.
            let puts = if faults.len() < 2 { 0..PUTS } else { 0..0 };
            for failing in puts.map(Some).chain([None]) {
                let case = format!("case {index}, {faults:?}, put {failing:?}");
                let (machine, store) = (Machine::new(faults), Memory::default());
                store.failing.set(failing);
                let outcomes = run_apply(&machine, &store);
                assert_saved(&machine, &store, &case);
                for outcome in outcomes.iter().flatten() {
                    let plan = plan();
                    let step = plan.steps.iter().find(|s| s.item == outcome.item).unwrap();
                    for edit in &step.edits {
                        let now = machine.get(edit.change.target.id);
                        match outcome.result {
                            Outcome::Applied => assert_eq!(now, edit.change.setting, "{case}"),
                            Outcome::Inconsistent => {}
                            _ => assert_eq!(now, edit.before, "{case}: {outcome:?}"),
                        }
                    }
                }
                machine.repair();
                store.failing.set(None);
                run_rollback(&machine, &store, None).unwrap();
                assert_restored(&machine, &case);
            }
        }
    }

    #[test]
    fn a_rollback_that_fails_or_is_cut_short_can_be_run_again() {
        for at in 0..6 {
            for fault in FAULTS {
                let case = format!("write {at}, {fault:?}");
                let (machine, store) = (Machine::new(&[]), Memory::default());
                run_apply(&machine, &store).unwrap();
                machine.writes.set(0);
                machine.faults.borrow_mut().push((at, fault));
                let first = run_rollback(&machine, &store, None);
                assert_saved(&machine, &store, &case);
                // A restore that did not happen is never reported as done.
                if let Some(first) = first {
                    let failed = first
                        .iter()
                        .filter(|one| one.result == Outcome::Inconsistent);
                    for one in failed {
                        assert!(one.error.is_some(), "{case}");
                    }
                }
                machine.repair();
                run_rollback(&machine, &store, None).unwrap();
                assert_restored(&machine, &case);
            }
        }
    }

    #[test]
    fn a_value_changed_by_someone_else_is_left_and_its_group_is_not_touched() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        run_apply(&machine, &store).unwrap();
        machine.set("duration", number(7200));
        let item = ["W-04".to_string()];
        let undone = run_rollback(&machine, &store, Some(&item)).unwrap();
        assert_eq!(results(&undone), [("W-04", Outcome::ChangedByOthers)]);
        assert_eq!(machine.get("duration"), number(7200));
        assert_eq!(machine.get("threshold"), number(5));
    }

    /// The process ended between the values of one item: each is judged alone.
    #[test]
    fn a_half_written_record_restores_what_is_ours_and_keeps_the_rest() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        run_apply(&machine, &store).unwrap();
        for record in store.records.borrow_mut().iter_mut() {
            record.state = State::Started;
        }
        machine.set("duration", number(7200));
        let item = ["W-04".to_string()];
        let undone = run_rollback(&machine, &store, Some(&item)).unwrap();
        assert_eq!(results(&undone), [("W-04", Outcome::ChangedByOthers)]);
        assert_eq!(machine.get("duration"), number(7200));
        assert_eq!(machine.get("threshold"), number(0));
        // The restored record is closed: rolling back again is empty and safe.
        let saved = store.records.borrow();
        let record = saved
            .iter()
            .find(|record| record.item == "W-04")
            .expect("W-04 record");
        assert_eq!(record.state, State::RolledBack);
        drop(saved);
        let writes = machine.writes.get();
        let again = run_rollback(&machine, &store, Some(&item)).unwrap();
        assert!(again.is_empty());
        assert_eq!(machine.writes.get(), writes);
        assert_eq!(machine.get("duration"), number(7200));
        assert_eq!(machine.get("threshold"), number(0));
    }

    /// The writes of a service pass through start types that are neither the
    /// old nor the new one.
    #[test]
    fn a_service_left_between_the_steps_of_a_restore_is_restored() {
        for (before, between) in [
            (
                service(Start::Disabled, true),
                service(Start::Manual, false),
            ),
            (service(Start::Disabled, true), service(Start::Manual, true)),
            (
                service(Start::AutoDelayed, true),
                service(Start::Auto, false),
            ),
        ] {
            let (machine, store) = (Machine::new(&[]), Memory::default());
            machine.set("service", before.clone());
            let off = service(Start::Disabled, false);
            let plan = Plan {
                steps: vec![step("W-18", &[("service", before.clone(), off)])],
                skipped: Vec::new(),
            };
            apply_with(lookup, &plan, &machine, &store, 0);
            store.records.borrow_mut()[0].state = State::Started;
            machine.set("service", between);
            run_rollback(&machine, &store, None).unwrap();
            assert_eq!(machine.get("service"), before);
        }
    }

    #[test]
    fn one_item_is_not_undone_over_a_newer_change_of_the_same_value() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        let first = step("W-04", &[("threshold", number(0), number(5))]);
        let second = step(
            "W-08",
            &[
                // The group is written together: this one does not change.
                ("threshold", number(5), number(5)),
                ("duration", number(1800), number(3600)),
            ],
        );
        let plan = Plan {
            steps: vec![first, second],
            skipped: Vec::new(),
        };
        apply_with(lookup, &plan, &machine, &store, 0);
        let item = ["W-04".to_string()];
        let undone = run_rollback(&machine, &store, Some(&item)).unwrap();
        assert_eq!(results(&undone), [("W-04", Outcome::StillNeeded)]);
        assert_eq!(machine.get("threshold"), number(5));
        let all = run_rollback(&machine, &store, None).unwrap();
        assert!(all.iter().all(|one| one.result == Outcome::RolledBack));
        assert_restored(&machine, "both");
    }

    #[test]
    fn halting_on_a_full_log_does_not_come_back_under_a_longer_audit_trail() {
        let machine = Machine::new(&[]);
        let store = Memory::default();
        run_apply(&machine, &store).unwrap();
        let only = |item: &str| Some([item.to_owned()]);
        let undone = run_rollback(&machine, &store, only("W-50").as_ref().map(|i| &i[..]));
        assert_eq!(results(&undone.unwrap()), [("W-50", Outcome::StillNeeded)]);
        assert_eq!(machine.get("lsa.crashOnAuditFail"), number(0));
        run_rollback(&machine, &store, only("W-40").as_ref().map(|i| &i[..])).unwrap();
        let undone = run_rollback(&machine, &store, only("W-50").as_ref().map(|i| &i[..]));
        assert_eq!(results(&undone.unwrap()), [("W-50", Outcome::RolledBack)]);
    }

    #[test]
    fn a_change_that_takes_a_restart_is_marked_before_it_is_made() {
        let machine = Machine::new(&[]);
        let mut plan = plan();
        plan.steps.truncate(2);
        plan.steps[0].effect = Effect::Restart;
        apply_with(lookup, &plan, &machine, &Memory::default(), 0);
        assert_eq!(*machine.marks.borrow(), ["W-50"]);

        let machine = Machine::new(&[]);
        machine.no_marks.set(true);
        let outcomes = apply_with(lookup, &plan, &machine, &Memory::default(), 0);
        assert_eq!(outcomes[0].result, Outcome::NotSaved);
        assert_eq!(
            machine.get("lsa.crashOnAuditFail"),
            original()["lsa.crashOnAuditFail"]
        );
    }

    #[test]
    fn a_restart_mark_is_cleared_when_the_change_does_not_stand() {
        let mut plan = plan();
        plan.steps.truncate(1);
        plan.steps[0].effect = Effect::Restart;

        // The record could not be saved: nothing was written, nothing waits.
        let machine = Machine::new(&[]);
        let store = Memory::default();
        store.failing.set(Some(0));
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(outcomes[0].result, Outcome::NotSaved);
        assert!(machine.marks.borrow().is_empty());

        // Writing failed and the value was put back: nothing waits either.
        let machine = Machine::new(&[(0, Fault::Fail(0))]);
        let outcomes = apply_with(lookup, &plan, &machine, &Memory::default(), 0);
        assert_eq!(outcomes[0].result, Outcome::Reverted);
        assert!(machine.marks.borrow().is_empty());

        // Applied: the mark stands until rollback puts the value back.
        let machine = Machine::new(&[]);
        let store = Memory::default();
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(outcomes[0].result, Outcome::Applied);
        assert_eq!(*machine.marks.borrow(), ["W-50"]);
        let undone = rollback_with(lookup, None, &machine, &store).unwrap();
        assert_eq!(results(&undone), [("W-50", Outcome::RolledBack)]);
        assert!(machine.marks.borrow().is_empty());
        assert!(!machine.restart_pending("W-50").unwrap());
    }

    #[test]
    fn one_value_that_cannot_be_put_back_does_not_hold_up_the_others() {
        let machine = Machine::new(&[]);
        machine.set("log", number(10 << 20));
        machine.set("audit", number(3));
        *machine.faults.borrow_mut() = vec![(0, Fault::Fail(0)), (1, Fault::Fail(0))];
        let changes = ["log", "audit"].map(|id| Change {
            target: lookup(id).unwrap(),
            setting: original()[id].clone(),
        });
        assert!(put_back(&machine, &changes).is_err());
        assert_eq!(machine.get("log"), number(10 << 20));
        assert_eq!(machine.get("audit"), original()["audit"]);
    }

    #[test]
    fn a_log_size_windows_rounded_counts_as_put_back() {
        let log = targets::find("eventLog.system").unwrap();
        let back = |current| is_back(log, &number(current), &number(1_000_000));
        assert!(back(1_000_000) && back(16 * 65_536));
        assert!(!back(17 * 65_536) && !back(15 * 65_536));
    }

    #[test]
    fn a_service_that_stopped_by_itself_is_still_put_back() {
        let ours = service(Start::Auto, true);
        assert!(same_start(&service(Start::Auto, false), &ours));
        assert!(!same_start(&service(Start::Disabled, false), &ours));
        assert!(!same_start(&number(2), &ours));
    }

    #[test]
    fn a_change_since_the_plan_stops_that_item_and_those_after_it() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.set("lsa.crashOnAuditFail", number(2));
        let outcomes = run_apply(&machine, &store).unwrap();
        assert_eq!(
            results(&outcomes)[..4],
            [
                ("W-50", Outcome::ChangedMeanwhile),
                ("W-42", Outcome::NotReached),
                ("W-40", Outcome::NotReached),
                ("W-52", Outcome::Applied),
            ]
        );
        assert_eq!(machine.get("audit"), number(0));
    }

    #[test]
    fn a_value_that_cannot_be_read_is_not_written() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.unreadable.set(Some("lsa.crashOnAuditFail"));
        let outcomes = run_apply(&machine, &store).unwrap();
        assert_eq!(outcomes[0].result, Outcome::NotSaved);
        assert_eq!(machine.get("lsa.crashOnAuditFail"), number(1));
    }

    #[test]
    fn a_secret_stays_until_the_other_values_hold() {
        // The fourth write is the first of the item with the secret.
        let (machine, store) = (Machine::new(&[(3, Fault::Pretend)]), Memory::default());
        let outcomes = run_apply(&machine, &store).unwrap();
        assert_eq!(outcomes[3].result, Outcome::Reverted);
        assert_eq!(machine.get("password"), Setting::Secret);
    }

    #[test]
    fn a_failed_last_record_write_is_reported_and_can_still_be_undone() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        store.failing.set(Some(1));
        let outcomes = run_apply(&machine, &store).unwrap();
        assert_eq!(outcomes[0].result, Outcome::Applied);
        assert!(outcomes[0].error.is_some());
        assert_eq!(store.records.borrow()[0].state, State::Started);
        run_rollback(&machine, &store, None).unwrap();
        assert_restored(&machine, "last record write");
    }

    #[test]
    fn the_locked_out_state_of_crash_on_audit_fail_is_never_written_back() {
        for faults in [&[][..], &[(0, Fault::Fail(usize::MAX))][..]] {
            let (machine, store) = (Machine::new(faults), Memory::default());
            machine.set("lsa.crashOnAuditFail", number(2));
            let plan = Plan {
                steps: vec![step(
                    "W-50",
                    &[("lsa.crashOnAuditFail", number(2), number(0))],
                )],
                skipped: Vec::new(),
            };
            apply_with(lookup, &plan, &machine, &store, 0);
            run_rollback(&machine, &store, None).unwrap();
            assert_eq!(machine.get("lsa.crashOnAuditFail"), number(0));
        }
    }

    #[test]
    fn a_record_asking_for_anything_else_is_refused_and_nothing_is_written() {
        let good = Record {
            schema: SCHEMA,
            sequence: 1,
            item: "W-40".into(),
            at: 0,
            state: State::Applied,
            values: vec![Saved {
                target: "audit".into(),
                before: number(3),
                after: number(0),
            }],
        };
        let forged = |change: &dyn Fn(&mut Record)| {
            let mut record = good.clone();
            change(&mut record);
            record
        };
        for record in [
            forged(&|r| r.item = "W-99".into()),
            forged(&|r| r.values[0].target = "run.key".into()),
            forged(&|r| r.values[0].before = number(4)),
            forged(&|r| r.values[0].before = Setting::Text("3".into())),
            forged(&|r| r.values[0].before = Setting::Missing),
            forged(&|r| r.values.push(r.values[0].clone())),
            forged(&|r| r.values.clear()),
            forged(&|r| {
                r.values[0] = Saved {
                    target: "password".into(),
                    before: Setting::Missing,
                    after: Setting::Secret,
                }
            }),
            forged(&|r| {
                r.values[0] = Saved {
                    target: "service".into(),
                    before: Setting::Missing,
                    after: service(Start::Auto, true),
                }
            }),
        ] {
            let (machine, store) = (Machine::new(&[]), Memory::default());
            store.put(&record).unwrap();
            let undone = run_rollback(&machine, &store, None).unwrap();
            assert_eq!(undone[0].result, Outcome::Refused, "{record:?}");
            assert_eq!(machine.writes.get(), 0);
        }
    }

    #[test]
    fn a_step_that_could_not_be_undone_is_not_applied() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        // Present value outside what would be written back.
        machine.set("audit", number(7));
        let plan = Plan {
            steps: vec![step("W-40", &[("audit", number(7), number(3))])],
            skipped: Vec::new(),
        };
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(outcomes[0].result, Outcome::Refused);
        assert_eq!(machine.writes.get(), 0);
    }

    #[test]
    fn auditing_checks_its_safety_conditions_again_before_writing() {
        let plan = Plan {
            steps: vec![step("W-40", &[("audit", number(0), number(3))])],
            skipped: Vec::new(),
        };
        // CrashOnAuditFail turned on after the plan was made.
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.set("lsa.crashOnAuditFail", number(0));
        machine.set("lsa.crashOnAuditFail", number(1));
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(results(&outcomes), [("W-40", Outcome::ChangedMeanwhile)]);
        assert_eq!(machine.writes.get(), 0);
        assert_eq!(machine.get("audit"), number(0));
        assert!(store.records.borrow().is_empty());

        // The restart after W-50 has not happened yet.
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.set("lsa.crashOnAuditFail", number(0));
        machine.marks.borrow_mut().push("W-50".to_owned());
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(results(&outcomes), [("W-40", Outcome::ChangedMeanwhile)]);
        assert_eq!(machine.writes.get(), 0);
        assert!(store.records.borrow().is_empty());

        // Both conditions hold.
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.set("lsa.crashOnAuditFail", number(0));
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(results(&outcomes), [("W-40", Outcome::Applied)]);
        assert_eq!(machine.get("audit"), number(3));
    }

    #[test]
    fn an_older_audit_trail_still_keeps_halting_from_coming_back() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.set("lsa.crashOnAuditFail", number(0));
        let audit_plan = Plan {
            steps: vec![step("W-40", &[("audit", number(0), number(3))])],
            skipped: Vec::new(),
        };
        apply_with(lookup, &audit_plan, &machine, &store, 0);
        machine.set("lsa.crashOnAuditFail", number(1));
        let halt_plan = Plan {
            steps: vec![step(
                "W-50",
                &[("lsa.crashOnAuditFail", number(1), number(0))],
            )],
            skipped: Vec::new(),
        };
        let outcomes = apply_with(lookup, &halt_plan, &machine, &store, 10);
        assert_eq!(results(&outcomes), [("W-50", Outcome::Applied)]);
        // Only W-50 chosen: the older W-40 audit trail stays in place.
        let only = ["W-50".to_string()];
        let undone = run_rollback(&machine, &store, Some(&only)).unwrap();
        assert_eq!(results(&undone), [("W-50", Outcome::StillNeeded)]);
        assert_eq!(machine.get("lsa.crashOnAuditFail"), number(0));
        assert_eq!(machine.get("audit"), number(3));
        // Full rollback restores the audit policy before turning halting on.
        let undone = run_rollback(&machine, &store, None).unwrap();
        assert_eq!(
            results(&undone),
            [("W-40", Outcome::RolledBack), ("W-50", Outcome::RolledBack)]
        );
        assert_restored(&machine, "older W-40");
    }

    #[test]
    fn halting_waits_when_auditing_cannot_be_restored() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        machine.set("lsa.crashOnAuditFail", number(0));
        let audit_plan = Plan {
            steps: vec![step("W-40", &[("audit", number(0), number(3))])],
            skipped: Vec::new(),
        };
        apply_with(lookup, &audit_plan, &machine, &store, 0);
        machine.set("lsa.crashOnAuditFail", number(1));
        let halt_plan = Plan {
            steps: vec![step(
                "W-50",
                &[("lsa.crashOnAuditFail", number(1), number(0))],
            )],
            skipped: Vec::new(),
        };
        apply_with(lookup, &halt_plan, &machine, &store, 10);
        // Someone else changed the audit value after it was applied.
        machine.set("audit", number(1));
        let both = ["W-40".to_string(), "W-50".to_string()];
        let undone = run_rollback(&machine, &store, Some(&both)).unwrap();
        assert_eq!(
            results(&undone),
            [
                ("W-40", Outcome::ChangedByOthers),
                ("W-50", Outcome::StillNeeded)
            ]
        );
        assert_eq!(machine.get("lsa.crashOnAuditFail"), number(0));
        // Once W-40 is actually restored, W-50 may follow.
        machine.set("audit", number(3));
        let only = |item: &str| Some([item.to_owned()]);
        let audit_undone = run_rollback(
            &machine,
            &store,
            only("W-40").as_ref().map(|items| &items[..]),
        )
        .unwrap();
        assert_eq!(results(&audit_undone), [("W-40", Outcome::RolledBack)]);
        let halt_undone = run_rollback(
            &machine,
            &store,
            only("W-50").as_ref().map(|items| &items[..]),
        )
        .unwrap();
        assert_eq!(results(&halt_undone), [("W-50", Outcome::RolledBack)]);
        assert_eq!(machine.get("lsa.crashOnAuditFail"), number(1));
    }

    #[test]
    fn a_sequence_that_would_overflow_is_not_reused() {
        let (machine, store) = (Machine::new(&[]), Memory::default());
        let old = Record {
            schema: SCHEMA,
            sequence: u64::MAX,
            item: "W-13".into(),
            at: 0,
            state: State::RolledBack,
            values: vec![Saved {
                target: "audit".into(),
                before: number(0),
                after: number(3),
            }],
        };
        store.put(&old).unwrap();
        machine.set("lsa.crashOnAuditFail", number(0));
        let plan = Plan {
            steps: vec![step("W-40", &[("audit", number(0), number(3))])],
            skipped: Vec::new(),
        };
        let outcomes = apply_with(lookup, &plan, &machine, &store, 0);
        assert_eq!(results(&outcomes), [("W-40", Outcome::NotSaved)]);
        assert_eq!(outcomes[0].error.unwrap().code, ERROR_ARITHMETIC_OVERFLOW);
        assert_eq!(machine.writes.get(), 0);
        assert_eq!(machine.get("audit"), number(0));
        assert_eq!(store.records.borrow().len(), 1);
        assert_eq!(store.records.borrow()[0].sequence, u64::MAX);
        assert_eq!(store.records.borrow()[0].state, State::RolledBack);
    }

    #[test]
    fn records_written_to_disk_restore_the_values() {
        let path =
            std::env::temp_dir().join(format!("goodgood-remedy-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        let machine = Machine::new(&[]);
        apply_with(
            lookup,
            &plan(),
            &machine,
            &Directory::open(&path).unwrap(),
            0,
        );
        let store = Directory::open(&path).unwrap();
        run_rollback(&machine, &store, None).unwrap();
        drop(store);
        std::fs::remove_dir_all(&path).unwrap();
        assert_restored(&machine, "disk");
    }
}
