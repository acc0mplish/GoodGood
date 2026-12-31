//! The pure parts of process inspection: what the kernel's codes mean, how
//! memory regions fold into allocations and modules, and how a list is
//! ordered, filtered and cut. Nothing here calls the operating system, so it
//! is all tested on made-up input.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::query;

// ---------------------------------------------------------------- threads

/// A thread's scheduler state (`KTHREAD_STATE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThreadState {
    Initialized,
    Ready,
    Running,
    Standby,
    Terminated,
    Waiting,
    Transition,
    Other,
}

/// The state for a `KTHREAD_STATE` value. The two waiting variants the kernel
/// keeps for gates and for swapped-out processes show as waiting.
pub fn thread_state(code: u32) -> ThreadState {
    match code {
        0 => ThreadState::Initialized,
        // Ready and DeferredReady.
        1 | 7 => ThreadState::Ready,
        2 => ThreadState::Running,
        3 => ThreadState::Standby,
        4 => ThreadState::Terminated,
        // Waiting, GateWaitObsolete and WaitingForProcessInSwap.
        5 | 8 | 9 => ThreadState::Waiting,
        6 => ThreadState::Transition,
        _ => ThreadState::Other,
    }
}

/// What a waiting thread waits for, in the groups the interface words
/// (`KWAIT_REASON` has some forty values, most of them one wait seen from the
/// kernel or from the dispatcher).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitKind {
    Executive,
    Memory,
    Sleep,
    Suspended,
    UserRequest,
    Queue,
    Lpc,
    Lock,
    Scheduler,
    AddressWait,
    Other,
}

impl WaitKind {
    /// The key the interface's wording is filed under.
    pub fn key(self) -> &'static str {
        match self {
            WaitKind::Executive => "executive",
            WaitKind::Memory => "memory",
            WaitKind::Sleep => "sleep",
            WaitKind::Suspended => "suspended",
            WaitKind::UserRequest => "userRequest",
            WaitKind::Queue => "queue",
            WaitKind::Lpc => "lpc",
            WaitKind::Lock => "lock",
            WaitKind::Scheduler => "scheduler",
            WaitKind::AddressWait => "addressWait",
            WaitKind::Other => "other",
        }
    }
}

/// The `KWAIT_REASON` names, indexed by value. Shown as they are, beside the
/// worded group, so that a name a debugger or a document uses can be found.
const WAIT_REASON_NAMES: [&str; 43] = [
    "Executive",
    "FreePage",
    "PageIn",
    "PoolAllocation",
    "DelayExecution",
    "Suspended",
    "UserRequest",
    "WrExecutive",
    "WrFreePage",
    "WrPageIn",
    "WrPoolAllocation",
    "WrDelayExecution",
    "WrSuspended",
    "WrUserRequest",
    "WrEventPair",
    "WrQueue",
    "WrLpcReceive",
    "WrLpcReply",
    "WrVirtualMemory",
    "WrPageOut",
    "WrRendezvous",
    "WrKeyedEvent",
    "WrTerminated",
    "WrProcessInSwap",
    "WrCpuRateControl",
    "WrCalloutStack",
    "WrKernel",
    "WrResource",
    "WrPushLock",
    "WrMutex",
    "WrQuantumEnd",
    "WrDispatchInt",
    "WrPreempted",
    "WrYieldExecution",
    "WrFastMutex",
    "WrGuardedMutex",
    "WrRundown",
    "WrAlertByThreadId",
    "WrDeferredPreempt",
    "WrPhysicalFault",
    "WrIoRing",
    "WrMdlCache",
    "WrRcu",
];

/// The `KWAIT_REASON` name for `reason`, or `None` for a value this build
/// does not know.
pub fn wait_reason_name(reason: u32) -> Option<&'static str> {
    WAIT_REASON_NAMES.get(reason as usize).copied()
}

/// The group a `KWAIT_REASON` value belongs to.
pub fn wait_kind(reason: u32) -> WaitKind {
    match reason {
        // Executive, WrExecutive, WrKernel.
        0 | 7 | 26 => WaitKind::Executive,
        // FreePage, PageIn, PoolAllocation, their Wr forms, WrVirtualMemory,
        // WrPageOut, WrProcessInSwap and WrPhysicalFault.
        1..=3 | 8..=10 | 18 | 19 | 23 | 39 => WaitKind::Memory,
        4 | 11 => WaitKind::Sleep,
        5 | 12 => WaitKind::Suspended,
        6 | 13 => WaitKind::UserRequest,
        // WrQueue (an I/O completion port or a pool's work queue) and WrIoRing.
        15 | 40 => WaitKind::Queue,
        16 | 17 => WaitKind::Lpc,
        // WrResource, WrPushLock, WrMutex, WrFastMutex, WrGuardedMutex, WrRundown.
        27..=29 | 34..=36 => WaitKind::Lock,
        // WrCpuRateControl, WrQuantumEnd, WrDispatchInt, WrPreempted,
        // WrYieldExecution, WrDeferredPreempt.
        24 | 30..=33 | 38 => WaitKind::Scheduler,
        37 => WaitKind::AddressWait,
        _ => WaitKind::Other,
    }
}

/// One thread of the inspected process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRow {
    pub tid: u32,
    pub state: ThreadState,
    /// The `KWAIT_REASON` value, for a waiting thread.
    pub wait_reason: Option<u32>,
    pub priority: i32,
    pub base_priority: i32,
    pub kernel_ms: u64,
    pub user_ms: u64,
    pub context_switches: u32,
    /// Unix ms; 0 when the system does not say.
    pub created_at: i64,
    /// Where the thread's function starts: the one the program gave when it
    /// could be read, and for the System process the kernel's own.
    pub start_address: Option<u64>,
    /// The file name of the image the address is in, and how far into it.
    pub start_module: Option<String>,
    pub start_offset: Option<u64>,
    /// The name the thread gave itself (`SetThreadDescription`).
    pub name: Option<String>,
}

impl ThreadRow {
    pub fn cpu_ms(&self) -> u64 {
        self.kernel_ms.saturating_add(self.user_ms)
    }
}

/// A thread's share of one core, in percent, over the time between two
/// readings of its CPU time. `None` when no time passed or the time went
/// backwards (another thread under a reused ID).
pub fn cpu_percent(before_ms: u64, after_ms: u64, elapsed_ms: u64) -> Option<f32> {
    if elapsed_ms == 0 || after_ms < before_ms {
        return None;
    }
    Some(((after_ms - before_ms) as f32 * 100. / elapsed_ms as f32).min(100.))
}

/// Each thread's share between two readings, by thread ID. A thread missing
/// from the earlier reading has none.
pub fn cpu_shares(before: &[ThreadRow], after: &[ThreadRow], elapsed_ms: u64) -> HashMap<u32, f32> {
    let earlier: HashMap<u32, u64> = before.iter().map(|t| (t.tid, t.cpu_ms())).collect();
    after
        .iter()
        .filter_map(|t| {
            let share = cpu_percent(*earlier.get(&t.tid)?, t.cpu_ms(), elapsed_ms)?;
            Some((t.tid, share))
        })
        .collect()
}

// ---------------------------------------------------------------- handles

/// How many handles of a type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeCount {
    pub type_name: String,
    pub count: u64,
}

/// One handle of the inspected process. Its object's name is not read: that
/// can block inside a driver, so it is left to a disposable helper process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandleRow {
    pub handle: u64,
    pub type_name: String,
    pub granted_access: u32,
    pub attributes: u32,
}

/// The type counts, most numerous first, then by name. A type the system
/// lists no name for shows as `#<index>`.
pub fn summarize_types(counts: &HashMap<u32, u64>, names: &HashMap<u32, String>) -> Vec<TypeCount> {
    let mut summary: Vec<TypeCount> = counts
        .iter()
        .map(|(index, count)| TypeCount {
            type_name: type_name(*index, names),
            count: *count,
        })
        .collect();
    summary.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| cmp_ignore_case(&a.type_name, &b.type_name))
    });
    summary
}

/// The name of object type `index`.
pub fn type_name(index: u32, names: &HashMap<u32, String>) -> String {
    names
        .get(&index)
        .cloned()
        .unwrap_or_else(|| format!("#{index}"))
}

const STANDARD_RIGHTS: [(u32, &str); 5] = [
    (0x0001_0000, "DELETE"),
    (0x0002_0000, "READ_CONTROL"),
    (0x0004_0000, "WRITE_DAC"),
    (0x0008_0000, "WRITE_OWNER"),
    (0x0010_0000, "SYNCHRONIZE"),
];
const GENERIC_RIGHTS: [(u32, &str); 4] = [
    (0x8000_0000, "GENERIC_READ"),
    (0x4000_0000, "GENERIC_WRITE"),
    (0x2000_0000, "GENERIC_EXECUTE"),
    (0x1000_0000, "GENERIC_ALL"),
];

/// A granted access mask as hexadecimal, the form tools show it in.
pub fn access_hex(mask: u32) -> String {
    format!("0x{mask:08X}")
}

/// A granted access mask spelled out: the standard and generic rights by the
/// names of `winnt.h`, then what is left, whose meaning depends on the type of
/// object, in hexadecimal.
pub fn access_text(mask: u32) -> String {
    let mut parts: Vec<String> = GENERIC_RIGHTS
        .iter()
        .chain(&STANDARD_RIGHTS)
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, name)| (*name).to_owned())
        .collect();
    if mask & 0xFFFF != 0 {
        parts.push(format!("0x{:04X}", mask & 0xFFFF));
    }
    if mask & 0x0100_0000 != 0 {
        parts.push("ACCESS_SYSTEM_SECURITY".into());
    }
    if mask & 0x0200_0000 != 0 {
        parts.push("MAXIMUM_ALLOWED".into());
    }
    if parts.is_empty() {
        "0".into()
    } else {
        parts.join(" | ")
    }
}

/// What the attribute bits of a handle say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleFlags {
    /// Child processes can inherit it (`OBJ_INHERIT`).
    pub inherit: bool,
    /// It cannot be closed (`OBJ_PROTECT_CLOSE`).
    pub protected: bool,
}

pub fn handle_flags(attributes: u32) -> HandleFlags {
    HandleFlags {
        inherit: attributes & 0x2 != 0,
        protected: attributes & 0x1 != 0,
    }
}

// ----------------------------------------------------------------- memory

/// What backs a memory region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryKind {
    /// The image of a program or library (`MEM_IMAGE`).
    Image,
    /// A view of a file or of shared memory (`MEM_MAPPED`).
    Mapped,
    /// Memory only this process has (`MEM_PRIVATE`).
    Private,
}

impl MemoryKind {
    pub fn key(self) -> &'static str {
        match self {
            MemoryKind::Image => "image",
            MemoryKind::Mapped => "mapped",
            MemoryKind::Private => "private",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionState {
    Commit,
    Reserve,
}

/// A run of pages of one allocation with the same state, protection and kind
/// (`MEMORY_BASIC_INFORMATION`), as the system reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub base: u64,
    pub allocation_base: u64,
    pub allocation_protect: u32,
    pub size: u64,
    pub state: RegionState,
    pub protect: u32,
    pub kind: MemoryKind,
}

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_PRIVATE: u32 = 0x2_0000;
const MEM_MAPPED: u32 = 0x4_0000;
const MEM_IMAGE: u32 = 0x100_0000;

/// A region from the raw fields. `None` for free address space and for a
/// state or type the system does not name: neither belongs to an allocation.
pub fn region_from_raw(
    base: u64,
    allocation_base: u64,
    allocation_protect: u32,
    size: u64,
    state: u32,
    protect: u32,
    kind: u32,
) -> Option<Region> {
    let state = match state {
        MEM_COMMIT => RegionState::Commit,
        MEM_RESERVE => RegionState::Reserve,
        _ => return None,
    };
    let kind = match kind {
        MEM_IMAGE => MemoryKind::Image,
        MEM_MAPPED => MemoryKind::Mapped,
        MEM_PRIVATE => MemoryKind::Private,
        _ => return None,
    };
    Some(Region {
        base,
        allocation_base: if allocation_base == 0 {
            base
        } else {
            allocation_base
        },
        allocation_protect,
        size,
        state,
        protect,
        kind,
    })
}

/// One allocation: what a single `VirtualAlloc` or view mapping made, as
/// the sum of its regions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allocation {
    pub base: u64,
    /// Committed plus reserved bytes.
    pub size: u64,
    pub committed: u64,
    pub reserved: u64,
    pub kind: MemoryKind,
    /// The page protection (`PAGE_*`) of its first committed region, or the
    /// protection it was reserved with when nothing is committed.
    pub protect: u32,
    /// Committed regions differ in protection.
    pub mixed: bool,
    pub regions: u32,
    /// The file behind an image or a mapped view.
    pub path: Option<String>,
}

/// Folds regions into allocations, ordered by address. Regions of one
/// allocation need not be next to each other in `regions`.
pub fn group_allocations(regions: &[Region]) -> Vec<Allocation> {
    let mut grouped: Vec<Allocation> = Vec::new();
    let mut by_base: HashMap<u64, usize> = HashMap::new();
    for region in regions {
        let at = *by_base.entry(region.allocation_base).or_insert_with(|| {
            grouped.push(Allocation {
                base: region.allocation_base,
                size: 0,
                committed: 0,
                reserved: 0,
                kind: region.kind,
                protect: region.allocation_protect,
                mixed: false,
                regions: 0,
                path: None,
            });
            grouped.len() - 1
        });
        let allocation = &mut grouped[at];
        allocation.size = allocation.size.saturating_add(region.size);
        allocation.regions += 1;
        match region.state {
            RegionState::Reserve => {
                allocation.reserved = allocation.reserved.saturating_add(region.size)
            }
            RegionState::Commit => {
                if allocation.committed == 0 {
                    allocation.protect = region.protect;
                } else if allocation.protect != region.protect {
                    allocation.mixed = true;
                }
                allocation.committed = allocation.committed.saturating_add(region.size);
            }
        }
    }
    grouped.sort_by_key(|allocation| allocation.base);
    grouped
}

/// Committed and reserved bytes of one kind of memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPart {
    pub committed: u64,
    pub reserved: u64,
    pub allocations: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTotals {
    pub image: MemoryPart,
    pub mapped: MemoryPart,
    pub private: MemoryPart,
}

pub fn memory_totals(allocations: &[Allocation]) -> MemoryTotals {
    let mut totals = MemoryTotals::default();
    for allocation in allocations {
        let part = match allocation.kind {
            MemoryKind::Image => &mut totals.image,
            MemoryKind::Mapped => &mut totals.mapped,
            MemoryKind::Private => &mut totals.private,
        };
        part.committed = part.committed.saturating_add(allocation.committed);
        part.reserved = part.reserved.saturating_add(allocation.reserved);
        part.allocations += 1;
    }
    totals
}

/// A page protection (`PAGE_*`) in the letters tools use: `R`ead, `W`rite,
/// e`X`ecute, `WC` for copy-on-write, `NA` for none, then `+G` (guard page),
/// `+NC` (not cached) and `+WCB` (write-combined) modifiers. 0 (nothing is
/// committed) is empty.
pub fn protect_text(protect: u32) -> String {
    let base = match protect & 0xFF {
        0x01 => "NA",
        0x02 => "R",
        0x04 => "RW",
        0x08 => "WC",
        0x10 => "X",
        0x20 => "RX",
        0x40 => "RWX",
        0x80 => "RWX+WC",
        _ => "",
    };
    let mut text = base.to_owned();
    if protect & 0x100 != 0 {
        text.push_str("+G");
    }
    if protect & 0x200 != 0 {
        text.push_str("+NC");
    }
    if protect & 0x400 != 0 {
        text.push_str("+WCB");
    }
    text
}

/// A module loaded in the process, which is an image mapped into it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleRow {
    pub base: u64,
    pub size: u64,
    pub path: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
}

/// The file name of a path, either kind of separator.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// The loaded modules: the image allocations, in address order, named by
/// `path_of(base)`. This is the module list without reading the process's
/// own memory (the loader's list lives there, and reading it takes
/// `PROCESS_VM_READ`). What it cannot tell is the order they were loaded in.
pub fn derive_modules(
    allocations: &[Allocation],
    mut path_of: impl FnMut(u64) -> Option<String>,
) -> Vec<ModuleRow> {
    allocations
        .iter()
        .filter(|allocation| allocation.kind == MemoryKind::Image)
        .map(|allocation| {
            let path = path_of(allocation.base);
            ModuleRow {
                base: allocation.base,
                size: allocation.size,
                name: path.as_deref().map(|path| file_name(path).to_owned()),
                path,
                description: None,
                version: None,
            }
        })
        .collect()
}

// --------------------------------------------------------------- environment

/// One environment variable of the inspected process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvRow {
    pub key: String,
    pub value: String,
}

/// What a masked environment value is shown as before it is revealed.
pub const ENV_MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// The markers in a variable name that make its value sensitive.
const SENSITIVE_MARKERS: [&str; 8] = [
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "AUTH",
    "PRIVATE",
];

/// Whether a variable's value is hidden until the user reveals it.
pub fn env_sensitive_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SENSITIVE_MARKERS
        .iter()
        .any(|marker| upper.contains(marker))
}

/// The value as the list shows it: masked while a sensitive value is not
/// revealed.
pub fn env_display_value(row: &EnvRow, revealed: &std::collections::HashSet<String>) -> String {
    if env_sensitive_key(&row.key) && !revealed.contains(&row.key) {
        ENV_MASK.to_owned()
    } else {
        row.value.clone()
    }
}

/// Parses a UTF-16 environment block (`KEY=VALUE\0...\0\0`). Returns the
/// entries read and whether the terminating empty entry was found; an entry
/// without `=` is skipped.
pub fn parse_environment_block(bytes: &[u8]) -> (Vec<EnvRow>, bool) {
    let mut rows = Vec::new();
    let mut start = 0usize;
    let mut terminated = false;
    let mut at = 0usize;
    while at + 2 <= bytes.len() {
        let unit = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        at += 2;
        if unit != 0 {
            continue;
        }
        let text = String::from_utf16_lossy(
            &bytes[start..at - 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<_>>(),
        );
        start = at;
        if text.is_empty() {
            terminated = true;
            break;
        }
        if let Some((key, value)) = text.split_once('=')
            && !key.is_empty()
        {
            rows.push(EnvRow {
                key: key.to_owned(),
                value: value.to_owned(),
            });
        }
    }
    (rows, terminated)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvColumn {
    Key,
    Value,
}

const ENV_KEYS: &[&str] = &["key", "value"];

/// The environment rows to show, ordered by the chosen column. A sensitive
/// value is not searched while it is masked.
pub fn order_env_rows(
    rows: &[EnvRow],
    query: &str,
    column: EnvColumn,
    descending: bool,
    revealed: &std::collections::HashSet<String>,
) -> Vec<u32> {
    let parsed = query::parse(query, ENV_KEYS);
    let needle = parsed.text.clone();
    let visible_value = |row: &EnvRow| -> Vec<String> {
        if env_sensitive_key(&row.key) && !revealed.contains(&row.key) {
            Vec::new()
        } else {
            vec![row.value.to_lowercase()]
        }
    };
    let shown = |row: &EnvRow| match column {
        EnvColumn::Key => row.key.to_ascii_lowercase(),
        EnvColumn::Value => env_display_value(row, revealed).to_ascii_lowercase(),
    };
    order(
        rows,
        |row| {
            parsed.passes(
                |key| match key {
                    "key" => vec![row.key.to_lowercase()],
                    "value" => visible_value(row),
                    _ => Vec::new(),
                },
                |_| Vec::new(),
            ) && (needle.is_empty()
                || holds(&row.key, &needle)
                || visible_value(row)
                    .iter()
                    .any(|value| value.contains(&needle)))
        },
        |a, b| cmp_ignore_case(&shown(a), &shown(b)),
        descending,
    )
}

// ----------------------------------------------------------- limits and order

/// A list cut short for being too long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Truncated {
    /// How many rows were left out.
    pub rows: u32,
}

/// The first `max` rows, and how many were left out.
pub fn limit_rows<T>(mut rows: Vec<T>, max: usize) -> (Vec<T>, Option<Truncated>) {
    if rows.len() <= max {
        return (rows, None);
    }
    let left_out = (rows.len() - max).min(u32::MAX as usize) as u32;
    rows.truncate(max);
    (rows, Some(Truncated { rows: left_out }))
}

/// The `max` largest allocations (committed plus reserved), in address order,
/// and how many were left out.
pub fn limit_allocations(
    mut allocations: Vec<Allocation>,
    max: usize,
) -> (Vec<Allocation>, Option<Truncated>) {
    if allocations.len() <= max {
        return (allocations, None);
    }
    let left_out = (allocations.len() - max).min(u32::MAX as usize) as u32;
    allocations.sort_by(|a, b| b.size.cmp(&a.size).then(a.base.cmp(&b.base)));
    allocations.truncate(max);
    allocations.sort_by_key(|allocation| allocation.base);
    (allocations, Some(Truncated { rows: left_out }))
}

/// Compares text without regard to case, without allocating.
pub fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// Whether `text` holds `needle_lower` (already lower-cased), without regard
/// to case. An empty needle holds in everything.
fn holds(text: &str, needle_lower: &str) -> bool {
    needle_lower.is_empty() || text.to_lowercase().contains(needle_lower)
}

fn optional_holds(text: &Option<String>, needle_lower: &str) -> bool {
    text.as_deref()
        .is_some_and(|text| holds(text, needle_lower))
}

/// The lowercase text of an optional value, for a field condition.
fn lower(text: &Option<String>) -> Vec<String> {
    text.iter().map(|text| text.to_lowercase()).collect()
}

/// The lowercase name of a thread state, as the search conditions spell it.
fn state_key(state: ThreadState) -> &'static str {
    match state {
        ThreadState::Initialized => "initialized",
        ThreadState::Ready => "ready",
        ThreadState::Running => "running",
        ThreadState::Standby => "standby",
        ThreadState::Terminated => "terminated",
        ThreadState::Waiting => "waiting",
        ThreadState::Transition => "transition",
        ThreadState::Other => "other",
    }
}

/// The condition keys each list's search understands.
const THREAD_KEYS: &[&str] = &["tid", "name", "state", "module", "switches", "priority"];
const HANDLE_KEYS: &[&str] = &["type", "handle"];
const MODULE_KEYS: &[&str] = &["name", "path", "desc", "version", "size"];
const MEMORY_KEYS: &[&str] = &["kind", "protect", "path", "size", "committed", "regions"];

/// The positions of the rows to show, in order: those that `keep` and then
/// sorted by `compare`, reversed when `descending`. Equal rows keep the order
/// they came in.
fn order<T>(
    rows: &[T],
    keep: impl Fn(&T) -> bool,
    compare: impl Fn(&T, &T) -> Ordering,
    descending: bool,
) -> Vec<u32> {
    let mut positions: Vec<u32> = (0..rows.len() as u32)
        .filter(|&at| keep(&rows[at as usize]))
        .collect();
    positions.sort_by(|&a, &b| {
        let ordering = compare(&rows[a as usize], &rows[b as usize]);
        if descending {
            ordering.reverse()
        } else {
            ordering
        }
    });
    positions
}

fn compare_optional<T: Ord>(a: &Option<T>, b: &Option<T>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

fn compare_optional_text(a: &Option<String>, b: &Option<String>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => cmp_ignore_case(a, b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreadColumn {
    Tid,
    Name,
    State,
    Priority,
    CpuTime,
    CpuShare,
    Switches,
    Started,
    Start,
}

/// The thread rows to show. `shares` is each thread's share of a core between
/// the last two readings, when there are two.
pub fn order_threads(
    rows: &[ThreadRow],
    query: &str,
    column: ThreadColumn,
    descending: bool,
    shares: &HashMap<u32, f32>,
) -> Vec<u32> {
    let parsed = query::parse(query, THREAD_KEYS);
    let needle = parsed.text.clone();
    order(
        rows,
        |row| {
            parsed.passes(
                |key| match key {
                    "name" => lower(&row.name),
                    "module" => lower(&row.start_module),
                    "state" => {
                        // The scheduler state, and for a waiting thread the kind of wait.
                        let mut found = vec![state_key(row.state).to_owned()];
                        found.extend(
                            row.wait_reason
                                .map(|reason| wait_kind(reason).key().to_lowercase()),
                        );
                        found
                    }
                    _ => Vec::new(),
                },
                |key| match key {
                    "tid" => vec![f64::from(row.tid)],
                    "switches" => vec![f64::from(row.context_switches)],
                    "priority" => vec![f64::from(row.priority)],
                    _ => Vec::new(),
                },
            ) && (needle.is_empty()
                || row.tid.to_string().contains(&needle)
                || optional_holds(&row.name, &needle)
                || optional_holds(&row.start_module, &needle)
                || row
                    .wait_reason
                    .and_then(wait_reason_name)
                    .is_some_and(|name| holds(name, &needle)))
        },
        |a, b| match column {
            ThreadColumn::Tid => a.tid.cmp(&b.tid),
            ThreadColumn::Name => compare_optional_text(&a.name, &b.name),
            ThreadColumn::State => {
                (a.state as u8, a.wait_reason).cmp(&(b.state as u8, b.wait_reason))
            }
            ThreadColumn::Priority => a.priority.cmp(&b.priority),
            ThreadColumn::CpuTime => a.cpu_ms().cmp(&b.cpu_ms()),
            ThreadColumn::CpuShare => {
                let share = |row: &ThreadRow| shares.get(&row.tid).copied().unwrap_or(-1.);
                share(a).total_cmp(&share(b))
            }
            ThreadColumn::Switches => a.context_switches.cmp(&b.context_switches),
            ThreadColumn::Started => a.created_at.cmp(&b.created_at),
            ThreadColumn::Start => compare_optional(&a.start_address, &b.start_address),
        },
        descending,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandleColumn {
    Handle,
    Type,
    Access,
}

pub fn order_handles(
    rows: &[HandleRow],
    query: &str,
    column: HandleColumn,
    descending: bool,
) -> Vec<u32> {
    let parsed = query::parse(query, HANDLE_KEYS);
    let needle = parsed.text.clone();
    order(
        rows,
        |row| {
            parsed.passes(
                |key| match key {
                    "type" => vec![row.type_name.to_lowercase()],
                    // Shown in hex: `1a0` and `0x1a0` both name it.
                    "handle" => vec![format!("{:x}", row.handle), format!("0x{:x}", row.handle)],
                    _ => Vec::new(),
                },
                |_| Vec::new(),
            ) && (needle.is_empty()
                || holds(&row.type_name, &needle)
                || format!("{:x}", row.handle).contains(needle.trim_start_matches("0x")))
        },
        |a, b| match column {
            HandleColumn::Handle => a.handle.cmp(&b.handle),
            HandleColumn::Type => {
                cmp_ignore_case(&a.type_name, &b.type_name).then(a.handle.cmp(&b.handle))
            }
            HandleColumn::Access => a.granted_access.cmp(&b.granted_access),
        },
        descending,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleColumn {
    Name,
    Base,
    Size,
    Description,
    Version,
    Path,
}

pub fn order_modules(
    rows: &[ModuleRow],
    query: &str,
    column: ModuleColumn,
    descending: bool,
) -> Vec<u32> {
    let parsed = query::parse(query, MODULE_KEYS);
    let needle = parsed.text.clone();
    order(
        rows,
        |row| {
            parsed.passes(
                |key| match key {
                    "name" => lower(&row.name),
                    "path" => lower(&row.path),
                    "desc" => lower(&row.description),
                    "version" => lower(&row.version),
                    _ => Vec::new(),
                },
                |key| match key {
                    "size" => vec![row.size as f64],
                    _ => Vec::new(),
                },
            ) && (needle.is_empty()
                || optional_holds(&row.name, &needle)
                || optional_holds(&row.path, &needle)
                || optional_holds(&row.description, &needle))
        },
        |a, b| match column {
            ModuleColumn::Name => compare_optional_text(&a.name, &b.name),
            ModuleColumn::Base => a.base.cmp(&b.base),
            ModuleColumn::Size => a.size.cmp(&b.size),
            ModuleColumn::Description => compare_optional_text(&a.description, &b.description),
            ModuleColumn::Version => compare_optional_text(&a.version, &b.version),
            ModuleColumn::Path => compare_optional_text(&a.path, &b.path),
        },
        descending,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryColumn {
    Base,
    Kind,
    Size,
    Committed,
    Protect,
    Regions,
    Path,
}

pub fn order_allocations(
    rows: &[Allocation],
    query: &str,
    column: MemoryColumn,
    descending: bool,
) -> Vec<u32> {
    let parsed = query::parse(query, MEMORY_KEYS);
    let needle = parsed.text.clone();
    order(
        rows,
        |row| {
            parsed.passes(
                |key| match key {
                    "kind" => vec![row.kind.key().to_owned()],
                    "protect" => vec![protect_text(row.protect).to_lowercase()],
                    "path" => lower(&row.path),
                    _ => Vec::new(),
                },
                |key| match key {
                    "size" => vec![row.size as f64],
                    "committed" => vec![row.committed as f64],
                    "regions" => vec![f64::from(row.regions)],
                    _ => Vec::new(),
                },
            ) && (needle.is_empty()
                || optional_holds(&row.path, &needle)
                || row.kind.key().contains(&needle)
                || protect_text(row.protect).to_lowercase().contains(&needle))
        },
        |a, b| match column {
            MemoryColumn::Base => a.base.cmp(&b.base),
            MemoryColumn::Kind => (a.kind as u8).cmp(&(b.kind as u8)),
            MemoryColumn::Size => a.size.cmp(&b.size),
            MemoryColumn::Committed => a.committed.cmp(&b.committed),
            MemoryColumn::Protect => protect_text(a.protect).cmp(&protect_text(b.protect)),
            MemoryColumn::Regions => a.regions.cmp(&b.regions),
            MemoryColumn::Path => compare_optional_text(&a.path, &b.path),
        },
        descending,
    )
}

// --------------------------------------------------------------- connections

/// One socket owned by the inspected process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRow {
    /// `tcp` | `udp`
    pub protocol: String,
    pub ipv6: bool,
    /// `listen` | `inbound` | `outbound` | `loopback` | `bound`
    pub direction: String,
    pub state: Option<String>,
    pub local_address: String,
    pub local_port: u16,
    pub remote_address: Option<String>,
    pub remote_port: Option<u16>,
    pub service: Option<String>,
    pub pid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionColumn {
    Protocol,
    Direction,
    State,
    LocalAddress,
    LocalPort,
    RemoteAddress,
    RemotePort,
    Service,
}

const CONNECTION_KEYS: &[&str] = &[
    "protocol",
    "direction",
    "state",
    "local",
    "remote",
    "port",
    "service",
];

fn connection_state_key(state: &Option<String>) -> String {
    state.clone().unwrap_or_default().to_lowercase()
}

/// The socket rows to show, ordered by the chosen column. Search matches
/// protocol, direction, state, addresses, ports and the service name.
pub fn order_connections(
    rows: &[ConnectionRow],
    query: &str,
    column: ConnectionColumn,
    descending: bool,
) -> Vec<u32> {
    let parsed = query::parse(query, CONNECTION_KEYS);
    let needle = parsed.text.clone();
    order(
        rows,
        |row| {
            let protocol = if row.ipv6 {
                format!("{}6", row.protocol)
            } else {
                row.protocol.clone()
            };
            let remote = row.remote_address.clone().unwrap_or_default();
            let remote_port = row
                .remote_port
                .map(|port| port.to_string())
                .unwrap_or_default();
            let service = row.service.clone().unwrap_or_default();
            let state = row.state.clone().unwrap_or_default();
            parsed.passes(
                |key| match key {
                    "protocol" => vec![row.protocol.to_lowercase(), protocol.clone()],
                    "direction" => vec![row.direction.to_lowercase()],
                    "state" => vec![state.to_lowercase()],
                    "local" => vec![row.local_address.to_lowercase()],
                    "remote" => vec![remote.to_lowercase()],
                    "service" => vec![service.to_lowercase()],
                    _ => Vec::new(),
                },
                |key| match key {
                    "port" => {
                        let mut ports = vec![f64::from(row.local_port)];
                        if let Some(port) = row.remote_port {
                            ports.push(f64::from(port));
                        }
                        ports
                    }
                    _ => Vec::new(),
                },
            ) && (needle.is_empty()
                || holds(&row.protocol, &needle)
                || holds(&protocol, &needle)
                || holds(&row.direction, &needle)
                || holds(&state, &needle)
                || holds(&row.local_address, &needle)
                || holds(&remote, &needle)
                || row.local_port.to_string().contains(&needle)
                || (!remote_port.is_empty() && remote_port.contains(&needle))
                || holds(&service, &needle))
        },
        |a, b| match column {
            ConnectionColumn::Protocol => {
                cmp_ignore_case(&a.protocol, &b.protocol).then(a.ipv6.cmp(&b.ipv6))
            }
            ConnectionColumn::Direction => cmp_ignore_case(&a.direction, &b.direction),
            ConnectionColumn::State => cmp_ignore_case(
                &connection_state_key(&a.state),
                &connection_state_key(&b.state),
            ),
            ConnectionColumn::LocalAddress => cmp_ignore_case(&a.local_address, &b.local_address)
                .then(
                    a.local_port
                        .cmp(&b.local_port)
                        .then_with(|| compare_optional_text(&a.remote_address, &b.remote_address)),
                ),
            ConnectionColumn::LocalPort => a.local_port.cmp(&b.local_port).then_with(|| {
                compare_optional_text(&a.remote_address, &b.remote_address)
                    .then(compare_optional(&a.remote_port, &b.remote_port))
            }),
            ConnectionColumn::RemoteAddress => {
                compare_optional_text(&a.remote_address, &b.remote_address)
                    .then(compare_optional(&a.remote_port, &b.remote_port))
            }
            ConnectionColumn::RemotePort => compare_optional(&a.remote_port, &b.remote_port),
            ConnectionColumn::Service => {
                compare_optional_text(&a.service, &b.service).then_with(|| {
                    cmp_ignore_case(&a.local_address, &b.local_address)
                        .then(a.local_port.cmp(&b.local_port))
                })
            }
        },
        descending,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Allocation, ConnectionColumn, ConnectionRow, ENV_MASK, EnvColumn, EnvRow, HandleColumn,
        HandleRow, MemoryColumn, MemoryKind, ModuleColumn, ModuleRow, Region, RegionState,
        ThreadColumn, ThreadRow, ThreadState, WaitKind, access_hex, access_text, cmp_ignore_case,
        cpu_percent, cpu_shares, derive_modules, env_display_value, env_sensitive_key, file_name,
        group_allocations, handle_flags, limit_allocations, limit_rows, memory_totals,
        order_allocations, order_connections, order_env_rows, order_handles, order_modules,
        order_threads, parse_environment_block, protect_text, region_from_raw, summarize_types,
        thread_state, type_name, wait_kind, wait_reason_name,
    };
    use std::collections::HashMap;

    fn thread(tid: u32, ms: u64) -> ThreadRow {
        ThreadRow {
            tid,
            state: ThreadState::Waiting,
            wait_reason: Some(6),
            priority: 8,
            base_priority: 8,
            kernel_ms: ms / 2,
            user_ms: ms - ms / 2,
            context_switches: 1,
            created_at: 0,
            start_address: None,
            start_module: None,
            start_offset: None,
            name: None,
        }
    }

    fn region(base: u64, allocation_base: u64, size: u64, state: RegionState) -> Region {
        Region {
            base,
            allocation_base,
            allocation_protect: 0x04,
            size,
            state,
            protect: if state == RegionState::Commit {
                0x04
            } else {
                0
            },
            kind: MemoryKind::Private,
        }
    }

    #[test]
    fn scheduler_states_map_to_their_words() {
        assert_eq!(thread_state(0), ThreadState::Initialized);
        assert_eq!(thread_state(1), ThreadState::Ready);
        assert_eq!(thread_state(7), ThreadState::Ready);
        assert_eq!(thread_state(2), ThreadState::Running);
        assert_eq!(thread_state(3), ThreadState::Standby);
        assert_eq!(thread_state(4), ThreadState::Terminated);
        for waiting in [5, 8, 9] {
            assert_eq!(thread_state(waiting), ThreadState::Waiting);
        }
        assert_eq!(thread_state(6), ThreadState::Transition);
        assert_eq!(thread_state(10), ThreadState::Other);
        assert_eq!(thread_state(u32::MAX), ThreadState::Other);
    }

    #[test]
    fn wait_reasons_group_and_keep_their_original_names() {
        assert_eq!(wait_kind(6), WaitKind::UserRequest);
        assert_eq!(wait_kind(13), WaitKind::UserRequest);
        assert_eq!(wait_kind(5), WaitKind::Suspended);
        assert_eq!(wait_kind(12), WaitKind::Suspended);
        assert_eq!(wait_kind(4), WaitKind::Sleep);
        assert_eq!(wait_kind(37), WaitKind::AddressWait);
        assert_eq!(wait_kind(15), WaitKind::Queue);
        assert_eq!(wait_kind(28), WaitKind::Lock);
        assert_eq!(wait_kind(30), WaitKind::Scheduler);
        assert_eq!(wait_kind(2), WaitKind::Memory);
        assert_eq!(wait_kind(0), WaitKind::Executive);
        assert_eq!(wait_kind(21), WaitKind::Other);
        assert_eq!(wait_kind(9999), WaitKind::Other);
        assert_eq!(wait_reason_name(6), Some("UserRequest"));
        assert_eq!(wait_reason_name(37), Some("WrAlertByThreadId"));
        assert_eq!(wait_reason_name(42), Some("WrRcu"));
        assert_eq!(wait_reason_name(43), None);
    }

    #[test]
    fn every_wait_reason_has_a_key() {
        for reason in 0..60 {
            assert!(!wait_kind(reason).key().is_empty());
        }
    }

    #[test]
    fn cpu_share_is_the_time_used_over_the_time_passed() {
        assert_eq!(cpu_percent(100, 150, 500), Some(10.));
        assert_eq!(cpu_percent(100, 100, 500), Some(0.));
        // CPU time ticks can run slightly ahead of a short wall interval.
        assert_eq!(cpu_percent(0, 700, 500), Some(100.));
        assert_eq!(cpu_percent(100, 50, 500), None);
        assert_eq!(cpu_percent(100, 150, 0), None);
    }

    #[test]
    fn shares_skip_threads_that_were_not_there_before() {
        let before = [thread(1, 100), thread(2, 100)];
        let after = [thread(1, 150), thread(3, 10)];
        let shares = cpu_shares(&before, &after, 500);
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[&1], 10.);
    }

    #[test]
    fn allocations_fold_regions_of_one_base() {
        let regions = [
            region(0x1000, 0x1000, 0x2000, RegionState::Commit),
            region(0x3000, 0x1000, 0x1000, RegionState::Reserve),
            region(0x10_0000, 0x10_0000, 0x1000, RegionState::Commit),
        ];
        let folded = group_allocations(&regions);
        assert_eq!(folded.len(), 2);
        let first = &folded[0];
        assert_eq!(first.base, 0x1000);
        assert_eq!(first.size, 0x3000);
        assert_eq!(first.committed, 0x2000);
        assert_eq!(first.reserved, 0x1000);
        assert_eq!(first.regions, 2);
        assert_eq!(first.protect, 0x04);
        assert!(!first.mixed);
        assert_eq!(folded[1].base, 0x10_0000);
    }

    #[test]
    fn regions_of_an_allocation_apart_from_each_other_still_fold() {
        let regions = [
            region(0x1000, 0x1000, 0x1000, RegionState::Commit),
            region(0x5000, 0x5000, 0x1000, RegionState::Commit),
            region(0x2000, 0x1000, 0x1000, RegionState::Commit),
        ];
        let folded = group_allocations(&regions);
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[0].base, 0x1000);
        assert_eq!(folded[0].regions, 2);
        assert_eq!(folded[1].base, 0x5000);
    }

    #[test]
    fn mixed_protection_is_flagged_and_reserve_only_keeps_the_reserve_protection() {
        let mut other = region(0x2000, 0x1000, 0x1000, RegionState::Commit);
        other.protect = 0x20;
        let regions = [region(0x1000, 0x1000, 0x1000, RegionState::Commit), other];
        let folded = group_allocations(&regions);
        assert!(folded[0].mixed);
        assert_eq!(folded[0].protect, 0x04);
        let reserved = group_allocations(&[region(0x9000, 0x9000, 0x4000, RegionState::Reserve)]);
        assert_eq!(reserved[0].committed, 0);
        assert_eq!(reserved[0].reserved, 0x4000);
        assert_eq!(reserved[0].protect, 0x04);
        assert!(!reserved[0].mixed);
    }

    #[test]
    fn free_and_unknown_regions_belong_to_no_allocation() {
        // MEM_FREE, then a state and a type the system does not name.
        assert!(region_from_raw(0, 0, 0, 0x1000, 0x1_0000, 0x01, 0).is_none());
        assert!(region_from_raw(0, 0, 0, 0x1000, 0x1000, 0x04, 7).is_none());
        let region = region_from_raw(0x4000, 0, 0x04, 0x1000, 0x1000, 0x04, 0x2_0000).unwrap();
        assert_eq!(region.allocation_base, 0x4000);
        assert_eq!(region.kind, MemoryKind::Private);
        assert_eq!(region.state, RegionState::Commit);
        let image = region_from_raw(0x4000, 0x4000, 0x80, 0x1000, 0x1000, 0x02, 0x100_0000);
        assert_eq!(image.unwrap().kind, MemoryKind::Image);
        let mapped = region_from_raw(0x4000, 0x4000, 0x02, 0x1000, 0x2000, 0, 0x4_0000);
        assert_eq!(mapped.unwrap().kind, MemoryKind::Mapped);
    }

    #[test]
    fn totals_add_each_kind_apart() {
        let mut image = region(0x1000, 0x1000, 0x1000, RegionState::Commit);
        image.kind = MemoryKind::Image;
        let mut mapped = region(0x9000, 0x9000, 0x2000, RegionState::Reserve);
        mapped.kind = MemoryKind::Mapped;
        let private = region(0x20000, 0x20000, 0x3000, RegionState::Commit);
        let totals = memory_totals(&group_allocations(&[image, mapped, private]));
        assert_eq!(totals.image.committed, 0x1000);
        assert_eq!(totals.image.allocations, 1);
        assert_eq!(totals.mapped.reserved, 0x2000);
        assert_eq!(totals.private.committed, 0x3000);
        assert_eq!(totals.private.reserved, 0);
    }

    #[test]
    fn modules_are_the_image_allocations_named_by_path() {
        let mut dll = region(0x7ff0_0000, 0x7ff0_0000, 0x1000, RegionState::Commit);
        dll.kind = MemoryKind::Image;
        let mut dll_data = region(0x7ff0_1000, 0x7ff0_0000, 0x2000, RegionState::Commit);
        dll_data.kind = MemoryKind::Image;
        let mut exe = region(0x1_4000_0000, 0x1_4000_0000, 0x5000, RegionState::Commit);
        exe.kind = MemoryKind::Image;
        let heap = region(0x500_0000, 0x500_0000, 0x1000, RegionState::Commit);
        let allocations = group_allocations(&[heap, dll, dll_data, exe]);
        let modules = derive_modules(&allocations, |base| match base {
            0x7ff0_0000 => Some(r"C:\Windows\System32\ntdll.dll".into()),
            0x1_4000_0000 => Some(r"D:\apps\tool.exe".into()),
            _ => None,
        });
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].base, 0x7ff0_0000);
        assert_eq!(modules[0].size, 0x3000);
        assert_eq!(modules[0].name.as_deref(), Some("ntdll.dll"));
        assert_eq!(modules[1].name.as_deref(), Some("tool.exe"));
        // An image whose file name could not be read is still a module.
        let nameless = derive_modules(&allocations, |_| None);
        assert_eq!(nameless.len(), 2);
        assert!(nameless[0].name.is_none() && nameless[0].path.is_none());
    }

    #[test]
    fn file_names_split_at_either_separator() {
        assert_eq!(file_name(r"C:\a\b.dll"), "b.dll");
        assert_eq!(file_name("/a/b.dll"), "b.dll");
        assert_eq!(file_name("b.dll"), "b.dll");
        assert_eq!(file_name(""), "");
    }

    #[test]
    fn page_protection_reads_as_letters() {
        assert_eq!(protect_text(0x01), "NA");
        assert_eq!(protect_text(0x02), "R");
        assert_eq!(protect_text(0x04), "RW");
        assert_eq!(protect_text(0x08), "WC");
        assert_eq!(protect_text(0x10), "X");
        assert_eq!(protect_text(0x20), "RX");
        assert_eq!(protect_text(0x40), "RWX");
        assert_eq!(protect_text(0x80), "RWX+WC");
        assert_eq!(protect_text(0x104), "RW+G");
        assert_eq!(protect_text(0x204), "RW+NC");
        assert_eq!(protect_text(0x404), "RW+WCB");
        assert_eq!(protect_text(0x700 | 0x20), "RX+G+NC+WCB");
        assert_eq!(protect_text(0), "");
    }

    #[test]
    fn access_masks_spell_out_the_standard_rights() {
        assert_eq!(access_hex(0x001F_0003), "0x001F0003");
        assert_eq!(access_hex(0), "0x00000000");
        assert_eq!(
            access_text(0x001F_0003),
            "DELETE | READ_CONTROL | WRITE_DAC | WRITE_OWNER | SYNCHRONIZE | 0x0003"
        );
        assert_eq!(access_text(0x0010_0000), "SYNCHRONIZE");
        assert_eq!(access_text(0x8000_0000), "GENERIC_READ");
        assert_eq!(access_text(0x0200_0000), "MAXIMUM_ALLOWED");
        assert_eq!(access_text(0x0100_0001), "0x0001 | ACCESS_SYSTEM_SECURITY");
        assert_eq!(access_text(0), "0");
    }

    #[test]
    fn handle_attributes_name_inheritance_and_close_protection() {
        let none = handle_flags(0);
        assert!(!none.inherit && !none.protected);
        assert!(handle_flags(0x2).inherit);
        assert!(handle_flags(0x1).protected);
        let both = handle_flags(0x3);
        assert!(both.inherit && both.protected);
    }

    #[test]
    fn type_counts_sort_by_count_then_name_and_name_the_unknown() {
        let counts = HashMap::from([(7u32, 5u64), (3, 12), (40, 5), (99, 1)]);
        let names = HashMap::from([
            (7u32, "Key".to_owned()),
            (3, "File".to_owned()),
            (40, "Event".to_owned()),
        ]);
        let summary = summarize_types(&counts, &names);
        let order: Vec<&str> = summary.iter().map(|t| t.type_name.as_str()).collect();
        assert_eq!(order, ["File", "Event", "Key", "#99"]);
        assert_eq!(type_name(3, &names), "File");
        assert_eq!(type_name(1, &names), "#1");
    }

    #[test]
    fn rows_are_cut_to_the_limit_and_the_rest_counted() {
        let (kept, truncated) = limit_rows((0..5).collect(), 5);
        assert_eq!(kept.len(), 5);
        assert!(truncated.is_none());
        let (kept, truncated) = limit_rows((0..8).collect(), 5);
        assert_eq!(kept, [0, 1, 2, 3, 4]);
        assert_eq!(truncated.unwrap().rows, 3);
        let (kept, truncated) = limit_rows(Vec::<u8>::new(), 0);
        assert!(kept.is_empty() && truncated.is_none());
    }

    #[test]
    fn allocations_over_the_limit_keep_the_largest_in_address_order() {
        let sizes = [
            (0x1000u64, 0x10u64),
            (0x2000, 0x300),
            (0x3000, 0x20),
            (0x4000, 0x200),
        ];
        let allocations: Vec<Allocation> = sizes
            .iter()
            .map(|&(base, size)| Allocation {
                base,
                size,
                committed: size,
                reserved: 0,
                kind: MemoryKind::Private,
                protect: 0x04,
                mixed: false,
                regions: 1,
                path: None,
            })
            .collect();
        let (kept, truncated) = limit_allocations(allocations, 2);
        assert_eq!(
            kept.iter().map(|a| a.base).collect::<Vec<_>>(),
            [0x2000, 0x4000]
        );
        assert_eq!(truncated.unwrap().rows, 2);
    }

    #[test]
    fn text_compares_without_case() {
        use std::cmp::Ordering;
        assert_eq!(cmp_ignore_case("ntdll.dll", "NTDLL.DLL"), Ordering::Equal);
        assert_eq!(cmp_ignore_case("a.dll", "B.dll"), Ordering::Less);
        assert_eq!(cmp_ignore_case("Zeta", "alpha"), Ordering::Greater);
    }

    #[test]
    fn threads_order_by_the_chosen_column_and_ties_keep_their_places() {
        let mut named = thread(30, 500);
        named.name = Some("Worker".into());
        let rows = [thread(10, 100), named, thread(20, 100), thread(40, 900)];
        let none = HashMap::new();
        let by = |column, descending| order_threads(&rows, "", column, descending, &none);
        assert_eq!(by(ThreadColumn::Tid, false), [0, 2, 1, 3]);
        assert_eq!(by(ThreadColumn::Tid, true), [3, 1, 2, 0]);
        // Rows 0 and 2 use equal CPU time: ascending keeps 0 before 2.
        assert_eq!(by(ThreadColumn::CpuTime, false), [0, 2, 1, 3]);
        assert_eq!(by(ThreadColumn::CpuTime, true), [3, 1, 0, 2]);
        // A thread without a name sorts before one with a name.
        assert_eq!(by(ThreadColumn::Name, false)[3], 1);
    }

    #[test]
    fn thread_share_orders_by_the_measured_share_and_puts_the_unmeasured_last_when_descending() {
        let rows = [thread(1, 0), thread(2, 0), thread(3, 0)];
        let shares = HashMap::from([(1u32, 5.0f32), (2, 40.0)]);
        let order = order_threads(&rows, "", ThreadColumn::CpuShare, true, &shares);
        assert_eq!(order, [1, 0, 2]);
    }

    #[test]
    fn thread_filter_matches_id_name_module_and_wait_reason() {
        let mut named = thread(11, 0);
        named.name = Some("CrBrowserMain".into());
        let mut located = thread(22, 0);
        located.start_module = Some("chrome.dll".into());
        located.wait_reason = Some(37);
        let rows = [named, located, thread(333, 0)];
        let none = HashMap::new();
        let find = |query: &str| order_threads(&rows, query, ThreadColumn::Tid, false, &none);
        assert_eq!(find("browser"), [0]);
        assert_eq!(find("  CHROME "), [1]);
        assert_eq!(find("333"), [2]);
        assert_eq!(find("alertby"), [1]);
        assert_eq!(find("userrequest"), [0, 2]);
        assert_eq!(find(""), [0, 1, 2]);
        assert!(find("nothing like it").is_empty());
    }

    #[test]
    fn handles_filter_by_type_or_value_and_order_by_column() {
        let handle = |handle: u64, name: &str, access: u32| HandleRow {
            handle,
            type_name: name.into(),
            granted_access: access,
            attributes: 0,
        };
        let rows = [
            handle(0x44, "Key", 0x20019),
            handle(0x8, "Event", 0x1F0003),
            handle(0x1a0, "File", 0x120089),
        ];
        assert_eq!(
            order_handles(&rows, "", HandleColumn::Handle, false),
            [1, 0, 2]
        );
        assert_eq!(
            order_handles(&rows, "", HandleColumn::Type, false),
            [1, 2, 0]
        );
        assert_eq!(
            order_handles(&rows, "", HandleColumn::Access, true),
            [1, 2, 0]
        );
        assert_eq!(
            order_handles(&rows, "EVENT", HandleColumn::Handle, false),
            [1]
        );
        assert_eq!(
            order_handles(&rows, "0x1a0", HandleColumn::Handle, false),
            [2]
        );
        assert_eq!(order_handles(&rows, "44", HandleColumn::Handle, false), [0]);
    }

    #[test]
    fn modules_order_and_filter_by_name_path_and_description() {
        let module = |base: u64, size: u64, path: &str, description: &str| ModuleRow {
            base,
            size,
            path: Some(path.into()),
            name: Some(file_name(path).to_owned()),
            description: Some(description.into()),
            version: None,
        };
        let rows = [
            module(0x300, 10, r"C:\w\kernel32.dll", "Windows NT BASE API"),
            module(0x100, 30, r"C:\w\Ntdll.dll", "NT Layer DLL"),
            module(0x200, 20, r"D:\app\zeta.dll", "Zeta"),
        ];
        assert_eq!(
            order_modules(&rows, "", ModuleColumn::Name, false),
            [0, 1, 2]
        );
        assert_eq!(
            order_modules(&rows, "", ModuleColumn::Base, false),
            [1, 2, 0]
        );
        assert_eq!(
            order_modules(&rows, "", ModuleColumn::Size, true),
            [1, 2, 0]
        );
        assert_eq!(
            order_modules(&rows, "d:\\app", ModuleColumn::Name, false),
            [2]
        );
        assert_eq!(
            order_modules(&rows, "nt", ModuleColumn::Name, false),
            [0, 1]
        );
        assert_eq!(
            order_modules(&rows, "layer", ModuleColumn::Path, false),
            [1]
        );
    }

    #[test]
    fn allocations_order_and_filter() {
        let allocation = |base: u64, kind: MemoryKind, size: u64, path: Option<&str>| Allocation {
            base,
            size,
            committed: size / 2,
            reserved: size - size / 2,
            kind,
            protect: 0x04,
            mixed: false,
            regions: 1,
            path: path.map(str::to_owned),
        };
        let rows = [
            allocation(0x3000, MemoryKind::Private, 100, None),
            allocation(0x1000, MemoryKind::Image, 300, Some(r"C:\w\a.dll")),
            allocation(0x2000, MemoryKind::Mapped, 200, Some(r"C:\w\data.bin")),
        ];
        assert_eq!(
            order_allocations(&rows, "", MemoryColumn::Base, false),
            [1, 2, 0]
        );
        assert_eq!(
            order_allocations(&rows, "", MemoryColumn::Size, true),
            [1, 2, 0]
        );
        assert_eq!(
            order_allocations(&rows, "", MemoryColumn::Kind, false),
            [1, 2, 0]
        );
        assert_eq!(
            order_allocations(&rows, "data", MemoryColumn::Base, false),
            [2]
        );
        assert_eq!(
            order_allocations(&rows, "private", MemoryColumn::Base, false),
            [0]
        );
    }

    #[test]
    fn inspect_lists_take_field_conditions_and_keep_plain_search() {
        // Threads.
        let mut main = thread(11, 0);
        main.name = Some("CrBrowserMain".into());
        main.context_switches = 500;
        main.state = ThreadState::Running;
        main.wait_reason = None;
        let mut worker = thread(22, 0);
        worker.start_module = Some("chrome.dll".into());
        worker.context_switches = 5;
        let rows = [main, worker, thread(333, 0)];
        let none = HashMap::new();
        let threads = |query: &str| order_threads(&rows, query, ThreadColumn::Tid, false, &none);
        assert_eq!(threads("state:running"), [0]);
        assert_eq!(threads("state:waiting"), [1, 2]);
        assert_eq!(threads("switches>100"), [0]);
        assert_eq!(threads("tid>=22 -module:chrome"), [2]);
        assert_eq!(threads("module:chrome,nothing"), [1]);
        assert_eq!(threads("name:browser switches>1"), [0]);
        assert_eq!(threads("state:userrequest"), [1, 2]);
        assert!(threads("state:terminated").is_empty());
        // Plain search is unchanged, also for a word that merely has a colon.
        assert_eq!(threads("333"), [2]);
        assert!(threads("state:").is_empty());

        // Handles.
        let handle = |handle: u64, name: &str| HandleRow {
            handle,
            type_name: name.into(),
            granted_access: 0,
            attributes: 0,
        };
        let handles = [
            handle(0x44, "Key"),
            handle(0x8, "Event"),
            handle(0x1a0, "File"),
        ];
        let found = |query: &str| order_handles(&handles, query, HandleColumn::Handle, false);
        assert_eq!(found("type:file"), [2]);
        assert_eq!(found("-type:file"), [1, 0]);
        assert_eq!(found("handle:44"), [0]);
        assert_eq!(found("handle=0x1a0"), [2]);
        assert_eq!(found("type:file 1a0"), [2]);
        assert_eq!(found("type:key,event handle:8"), [1]);

        // Modules.
        let module = |name: &str, size: u64, path: &str| ModuleRow {
            base: 0,
            size,
            path: Some(path.into()),
            name: Some(name.into()),
            description: Some("Runtime".into()),
            version: Some("1.2.3".into()),
        };
        let modules = [
            module("a.dll", 4096, "C:\\Windows\\a.dll"),
            module("b.dll", 3 << 20, "C:\\Apps\\b.dll"),
        ];
        let found = |query: &str| order_modules(&modules, query, ModuleColumn::Name, false);
        assert_eq!(found("size>1m"), [1]);
        assert_eq!(found("path:windows"), [0]);
        assert_eq!(found("desc:runtime version:1.2 -name:a"), [1]);
        assert_eq!(found("a.dll"), [0]);

        // Memory.
        let allocation = |kind: MemoryKind, size: u64, protect: u32| Allocation {
            base: 0,
            size,
            committed: size / 2,
            reserved: size - size / 2,
            kind,
            protect,
            mixed: false,
            regions: 1,
            path: None,
        };
        let allocations = [
            allocation(MemoryKind::Image, 8192, 0x20),
            allocation(MemoryKind::Private, 5 << 20, 0x04),
        ];
        let found = |query: &str| order_allocations(&allocations, query, MemoryColumn::Base, false);
        assert_eq!(found("kind:private"), [1]);
        assert_eq!(found("size>1m committed<10m"), [1]);
        assert_eq!(found("-kind:private"), [0]);
        assert_eq!(found("regions=1"), [0, 1]);
    }

    fn environment_block(entries: &[(&str, &str)], terminated: bool) -> Vec<u8> {
        let mut text: Vec<u16> = Vec::new();
        for (key, value) in entries {
            text.extend(format!("{key}={value}").encode_utf16());
            text.push(0);
        }
        if terminated {
            text.push(0);
        }
        text.into_iter().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn environment_blocks_parse_keys_values_and_report_a_missing_terminator() {
        let bytes = environment_block(
            &[
                ("Path", r"C:\Windows"),
                ("EMPTY", ""),
                ("WITH=EQUALS", "a=b"),
            ],
            true,
        );
        let (rows, terminated) = parse_environment_block(&bytes);
        assert!(terminated);
        assert_eq!(
            rows,
            [
                EnvRow {
                    key: "Path".into(),
                    value: r"C:\Windows".into()
                },
                EnvRow {
                    key: "EMPTY".into(),
                    value: String::new()
                },
                EnvRow {
                    key: "WITH".into(),
                    value: "EQUALS=a=b".into()
                },
            ]
        );
        let partial = environment_block(&[("A", "1")], false);
        let (rows, terminated) = parse_environment_block(&partial);
        assert!(!terminated);
        assert_eq!(rows.len(), 1);
        // An entry without an equals sign is skipped, an odd tail is ignored.
        let mut malformed: Vec<u8> = "NOEQ\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        malformed.push(1);
        let (rows, terminated) = parse_environment_block(&malformed);
        assert!(terminated && rows.is_empty());
    }

    #[test]
    fn sensitive_keys_are_masked_until_revealed() {
        for key in [
            "API_KEY",
            "GITHUB_TOKEN",
            "CLIENT_SECRET",
            "DB_PASSWORD",
            "DB_PASSWD",
            "CREDENTIALS",
            "SSH_AUTH_SOCK",
            "PRIVATE_DIR",
            "my_api_token",
        ] {
            assert!(env_sensitive_key(key), "{key}");
        }
        for key in ["PATH", "TEMP", "USERNAME", "WINDIR", "PUBLIC"] {
            assert!(!env_sensitive_key(key), "{key}");
        }
        let secret = EnvRow {
            key: "API_KEY".into(),
            value: "s3cr3t".into(),
        };
        let mut revealed = std::collections::HashSet::new();
        assert_eq!(env_display_value(&secret, &revealed), ENV_MASK);
        revealed.insert("API_KEY".into());
        assert_eq!(env_display_value(&secret, &revealed), "s3cr3t");
        let plain = EnvRow {
            key: "PATH".into(),
            value: r"C:\Windows".into(),
        };
        assert_eq!(
            env_display_value(&plain, &std::collections::HashSet::new()),
            r"C:\Windows"
        );
    }

    #[test]
    fn environment_search_skips_masked_values_and_follows_reveal() {
        let rows = [
            EnvRow {
                key: "API_KEY".into(),
                value: "alpha-secret".into(),
            },
            EnvRow {
                key: "PATH".into(),
                value: r"C:\Windows".into(),
            },
            EnvRow {
                key: "DISPLAY_HINT".into(),
                value: "visible".into(),
            },
        ];
        let hidden = std::collections::HashSet::new();
        let find =
            |query: &str, column: EnvColumn, revealed: &std::collections::HashSet<String>| {
                order_env_rows(&rows, query, column, false, revealed)
            };
        // The hidden value is not matched, and neither is its key as a value condition.
        assert!(find("alpha", EnvColumn::Key, &hidden).is_empty());
        assert!(find("value:alpha", EnvColumn::Key, &hidden).is_empty());
        assert_eq!(find("key:api_key", EnvColumn::Key, &hidden), [0]);
        // The key itself remains searchable.
        assert_eq!(find("api", EnvColumn::Key, &hidden), [0]);
        let mut revealed = std::collections::HashSet::new();
        revealed.insert("API_KEY".into());
        assert_eq!(find("alpha", EnvColumn::Key, &revealed), [0]);
        assert_eq!(find("value:alpha", EnvColumn::Key, &revealed), [0]);
        // Non-sensitive values match while hidden.
        assert_eq!(find("windows", EnvColumn::Key, &hidden), [1]);
        assert_eq!(find("visible", EnvColumn::Value, &hidden), [2]);
        // Sorting by key or shown value; masked rows sort by their mask.
        assert_eq!(find("", EnvColumn::Key, &hidden), [0, 2, 1]);
        assert_eq!(
            order_env_rows(&rows, "", EnvColumn::Key, true, &hidden),
            [1, 2, 0]
        );
        let by_value = order_env_rows(&rows, "", EnvColumn::Value, false, &hidden);
        assert_eq!(by_value, [1, 2, 0]);
        let by_value = order_env_rows(&rows, "", EnvColumn::Value, false, &revealed);
        assert_eq!(by_value, [0, 1, 2]);
    }

    #[test]
    fn socket_rows_order_by_endpoint_and_filter_by_protocol_port_and_service() {
        let rows = [
            ConnectionRow {
                protocol: "udp".into(),
                ipv6: false,
                direction: "bound".into(),
                state: None,
                local_address: "0.0.0.0".into(),
                local_port: 53,
                remote_address: None,
                remote_port: None,
                service: Some("DNS".into()),
                pid: 10,
            },
            ConnectionRow {
                protocol: "tcp".into(),
                ipv6: false,
                direction: "listen".into(),
                state: Some("listen".into()),
                local_address: "127.0.0.1".into(),
                local_port: 8080,
                remote_address: None,
                remote_port: None,
                service: Some("HTTP-alt".into()),
                pid: 10,
            },
            ConnectionRow {
                protocol: "tcp".into(),
                ipv6: true,
                direction: "outbound".into(),
                state: Some("established".into()),
                local_address: "::1".into(),
                local_port: 50000,
                remote_address: Some("::1".into()),
                remote_port: Some(443),
                service: Some("HTTPS".into()),
                pid: 10,
            },
        ];
        assert_eq!(
            order_connections(&rows, "", ConnectionColumn::LocalPort, false),
            [0, 1, 2]
        );
        // Ports compare numerically, not as text.
        assert_eq!(
            order_connections(&rows, "", ConnectionColumn::LocalPort, true),
            [2, 1, 0]
        );
        assert_eq!(
            order_connections(&rows, "protocol:udp", ConnectionColumn::LocalPort, false),
            [0]
        );
        assert_eq!(
            order_connections(&rows, "port:443", ConnectionColumn::LocalPort, false),
            [2]
        );
        assert_eq!(
            order_connections(&rows, "https", ConnectionColumn::LocalPort, false),
            [2]
        );
        assert_eq!(
            order_connections(&rows, "listen", ConnectionColumn::LocalPort, false),
            [1]
        );
        assert_eq!(
            order_connections(&rows, "::1", ConnectionColumn::LocalPort, false),
            [2]
        );
        assert_eq!(
            order_connections(&rows, "tcp", ConnectionColumn::Protocol, false),
            [1, 2]
        );
    }
}
