//! The docked process inspection panel: the threads, handles, modules,
//! memory map and environment of the selected process, read on demand while
//! the panel is open.
//!
//! A tab is read by the `inspect_process` command on a thread of its own, and
//! its reply is turned into typed rows, ordered and filtered off the UI thread
//! (`goodgood_core::inspect::model`), so that a process with thousands of
//! threads or handles never holds up a frame. The rows are kept as shared,
//! read-only data and the table draws only the ones in view (`uniform_list`).
//! Nothing is read once the panel closes or the process page is left: the one
//! timer that re-reads the thread tab ends with it.
use super::*;
use goodgood_core::inspect::model::{
    Allocation, ConnectionColumn, ConnectionRow, EnvColumn, EnvRow, HandleColumn, HandleRow,
    MemoryColumn, ModuleColumn, ModuleRow, ThreadColumn, ThreadRow, ThreadState, WaitKind,
    access_hex, access_text, cpu_shares, env_display_value, env_sensitive_key, file_name,
    order_allocations, order_connections, order_env_rows, order_handles, order_modules,
    order_threads, protect_text, wait_kind,
};
use goodgood_core::inspect::{Access, Body, InspectKind, InspectReply};
use std::ops::Range;

/// How often the thread tab is read again while it is shown.
const REFRESH: Duration = Duration::from_secs(2);
/// How long a reading may take before another is allowed to start.
const STALLED: Duration = Duration::from_secs(30);
const ROW_HEIGHT: f32 = 26.;
const HEADER_HEIGHT: f32 = 28.;
/// Space between cells, and a row's padding at both ends.
const CELL_GAP: f32 = 8.;
const ROW_PAD: f32 = 8.;
/// The panel's default height, and its limits within the window.
pub(in crate::frontend) const INSPECT_DEFAULT_HEIGHT: f32 = 360.;
pub(in crate::frontend) const INSPECT_MIN_HEIGHT: f32 = 220.;
const INSPECT_MAX_SHARE: f32 = 0.7;
/// Height change per arrow key on the splitter.
const HEIGHT_STEP: f32 = 16.;
/// What the panel's padding and the table's scrollbar take of its width.
const CHROME_WIDTH: f32 = 24. + 2. + scrollbar::SIZE;
/// How many handle types the summary names.
const TYPES_SHOWN: usize = 6;

const TABS: [InspectKind; 6] = [
    InspectKind::Threads,
    InspectKind::Handles,
    InspectKind::Modules,
    InspectKind::Memory,
    InspectKind::Environment,
    InspectKind::Connections,
];

/// A panel height within its limits for a window `viewport_height` px tall.
pub(in crate::frontend) fn clamp_inspect_height(height: f32, viewport_height: f32) -> f32 {
    let max = (viewport_height * INSPECT_MAX_SHARE).max(INSPECT_MIN_HEIGHT);
    if height.is_finite() {
        height.round().clamp(INSPECT_MIN_HEIGHT, max)
    } else {
        INSPECT_DEFAULT_HEIGHT
    }
}

fn tab_index(kind: InspectKind) -> usize {
    TABS.iter().position(|tab| *tab == kind).unwrap_or(0)
}

// ------------------------------------------------------------------ columns

/// How wide a column is.
#[derive(Clone, Copy)]
enum Width {
    /// Its preferred width; it gives way down to `min` when the room is short.
    Fixed(f32),
    /// A share of what the fixed columns leave, by weight.
    Flex(f32),
}

/// What a column sorts its tab's rows by.
#[derive(Clone, Copy)]
enum Sort {
    Thread(ThreadColumn),
    Handle(HandleColumn),
    Module(ModuleColumn),
    Memory(MemoryColumn),
    Env(EnvColumn),
    /// The environment tab's row actions, which sort like its key column.
    EnvActions,
    Connection(ConnectionColumn),
}

#[derive(Clone, Copy)]
struct Column {
    /// The locale key of its heading.
    label: &'static str,
    width: Width,
    min: f32,
    /// Numbers read from the right.
    right: bool,
    /// Addresses and the like use the monospaced family.
    mono: bool,
    /// 0 never leaves; of the others, the highest goes first when the room
    /// is short.
    drop: u8,
    sort: Sort,
}

const fn column(
    label: &'static str,
    width: Width,
    min: f32,
    right: bool,
    mono: bool,
    drop: u8,
    sort: Sort,
) -> Column {
    Column {
        label,
        width,
        min,
        right,
        mono,
        drop,
        sort,
    }
}

static THREAD_COLUMNS: [Column; 9] = [
    column(
        "details.inspect.column.tid",
        Width::Fixed(72.),
        56.,
        true,
        false,
        0,
        Sort::Thread(ThreadColumn::Tid),
    ),
    column(
        "details.inspect.column.name",
        Width::Flex(1.),
        90.,
        false,
        false,
        0,
        Sort::Thread(ThreadColumn::Name),
    ),
    column(
        "details.inspect.column.state",
        Width::Fixed(160.),
        100.,
        false,
        false,
        0,
        Sort::Thread(ThreadColumn::State),
    ),
    column(
        "details.inspect.column.priority",
        Width::Fixed(64.),
        44.,
        true,
        false,
        3,
        Sort::Thread(ThreadColumn::Priority),
    ),
    column(
        "details.inspect.column.cpuTime",
        Width::Fixed(88.),
        70.,
        true,
        false,
        0,
        Sort::Thread(ThreadColumn::CpuTime),
    ),
    column(
        "details.inspect.column.share",
        Width::Fixed(64.),
        48.,
        true,
        false,
        0,
        Sort::Thread(ThreadColumn::CpuShare),
    ),
    column(
        "details.inspect.column.switches",
        // Its heading is a sentence, and right-aligned numbers read best under
        // a heading that is whole.
        Width::Fixed(140.),
        125.,
        true,
        false,
        4,
        Sort::Thread(ThreadColumn::Switches),
    ),
    column(
        "details.inspect.column.started",
        // A date and a time in the regional format, not to be cut.
        Width::Fixed(185.),
        185.,
        false,
        false,
        5,
        Sort::Thread(ThreadColumn::Started),
    ),
    column(
        "details.inspect.column.start",
        Width::Flex(2.),
        120.,
        false,
        true,
        2,
        Sort::Thread(ThreadColumn::Start),
    ),
];

static HANDLE_COLUMNS: [Column; 4] = [
    column(
        "details.inspect.column.handle",
        Width::Fixed(100.),
        80.,
        false,
        true,
        0,
        Sort::Handle(HandleColumn::Handle),
    ),
    column(
        "details.inspect.column.type",
        Width::Flex(1.),
        100.,
        false,
        false,
        0,
        Sort::Handle(HandleColumn::Type),
    ),
    column(
        "details.inspect.column.access",
        Width::Fixed(110.),
        100.,
        false,
        true,
        0,
        Sort::Handle(HandleColumn::Access),
    ),
    column(
        "details.inspect.column.rights",
        Width::Flex(2.),
        140.,
        false,
        false,
        1,
        Sort::Handle(HandleColumn::Access),
    ),
];

static MODULE_COLUMNS: [Column; 6] = [
    column(
        "details.inspect.column.name",
        Width::Flex(1.),
        120.,
        false,
        false,
        0,
        Sort::Module(ModuleColumn::Name),
    ),
    column(
        "details.inspect.column.base",
        Width::Fixed(150.),
        130.,
        false,
        true,
        4,
        Sort::Module(ModuleColumn::Base),
    ),
    column(
        "details.inspect.column.size",
        Width::Fixed(80.),
        70.,
        true,
        false,
        0,
        Sort::Module(ModuleColumn::Size),
    ),
    column(
        "details.inspect.column.description",
        Width::Flex(1.),
        120.,
        false,
        false,
        3,
        Sort::Module(ModuleColumn::Description),
    ),
    column(
        "details.inspect.column.version",
        Width::Fixed(120.),
        90.,
        false,
        false,
        2,
        Sort::Module(ModuleColumn::Version),
    ),
    column(
        "details.inspect.column.path",
        Width::Flex(2.),
        160.,
        false,
        false,
        1,
        Sort::Module(ModuleColumn::Path),
    ),
];

static MEMORY_COLUMNS: [Column; 7] = [
    column(
        "details.inspect.column.base",
        Width::Fixed(150.),
        130.,
        false,
        true,
        0,
        Sort::Memory(MemoryColumn::Base),
    ),
    column(
        "details.inspect.column.type",
        Width::Fixed(96.),
        70.,
        false,
        false,
        0,
        Sort::Memory(MemoryColumn::Kind),
    ),
    column(
        "details.inspect.column.size",
        Width::Fixed(90.),
        70.,
        true,
        false,
        0,
        Sort::Memory(MemoryColumn::Size),
    ),
    column(
        "details.inspect.column.committed",
        Width::Fixed(90.),
        70.,
        true,
        false,
        4,
        Sort::Memory(MemoryColumn::Committed),
    ),
    column(
        "details.inspect.column.protect",
        Width::Fixed(90.),
        70.,
        false,
        true,
        3,
        Sort::Memory(MemoryColumn::Protect),
    ),
    column(
        "details.inspect.column.regions",
        Width::Fixed(70.),
        56.,
        true,
        false,
        5,
        Sort::Memory(MemoryColumn::Regions),
    ),
    column(
        "details.inspect.column.path",
        Width::Flex(1.),
        140.,
        false,
        false,
        2,
        Sort::Memory(MemoryColumn::Path),
    ),
];

static ENV_COLUMNS: [Column; 3] = [
    column(
        "details.inspect.column.key",
        Width::Flex(1.),
        110.,
        false,
        true,
        1,
        Sort::Env(EnvColumn::Key),
    ),
    column(
        "details.inspect.column.value",
        Width::Flex(2.),
        150.,
        false,
        true,
        2,
        Sort::Env(EnvColumn::Value),
    ),
    column(
        "details.inspect.column.actions",
        Width::Fixed(150.),
        132.,
        false,
        false,
        0,
        Sort::EnvActions,
    ),
];

static CONNECTION_COLUMNS: [Column; 8] = [
    column(
        "connections.column.protocol",
        Width::Fixed(84.),
        64.,
        false,
        false,
        2,
        Sort::Connection(ConnectionColumn::Protocol),
    ),
    column(
        "connections.column.direction",
        Width::Fixed(92.),
        70.,
        false,
        false,
        4,
        Sort::Connection(ConnectionColumn::Direction),
    ),
    column(
        "details.inspect.column.state",
        Width::Fixed(110.),
        80.,
        false,
        false,
        3,
        Sort::Connection(ConnectionColumn::State),
    ),
    column(
        "connections.column.localAddress",
        Width::Flex(1.),
        110.,
        false,
        true,
        0,
        Sort::Connection(ConnectionColumn::LocalAddress),
    ),
    column(
        "connections.column.localPort",
        Width::Fixed(72.),
        56.,
        true,
        false,
        0,
        Sort::Connection(ConnectionColumn::LocalPort),
    ),
    column(
        "connections.column.remoteAddress",
        Width::Flex(1.),
        110.,
        false,
        true,
        5,
        Sort::Connection(ConnectionColumn::RemoteAddress),
    ),
    column(
        "connections.column.remotePort",
        Width::Fixed(72.),
        56.,
        true,
        false,
        6,
        Sort::Connection(ConnectionColumn::RemotePort),
    ),
    column(
        "connections.column.service",
        Width::Fixed(96.),
        70.,
        false,
        false,
        7,
        Sort::Connection(ConnectionColumn::Service),
    ),
];

fn columns(kind: InspectKind) -> &'static [Column] {
    match kind {
        InspectKind::Threads => &THREAD_COLUMNS,
        InspectKind::Handles => &HANDLE_COLUMNS,
        InspectKind::Modules => &MODULE_COLUMNS,
        InspectKind::Memory => &MEMORY_COLUMNS,
        InspectKind::Environment => &ENV_COLUMNS,
        InspectKind::Connections => &CONNECTION_COLUMNS,
    }
}

/// The columns that fit in `available` px, with their widths: when the room
/// is short, the columns that can go (`Column::drop`) go one at a time, the
/// highest first, until the rest fit at their least widths; what is left over
/// goes to the fixed columns up to their preferred widths and then, by weight,
/// to the flexible ones. The columns that cannot go keep their least widths
/// even when they do not fit: their cells cut their text short.
fn layout(columns: &[Column], available: f32) -> Vec<(usize, f32)> {
    let gaps = |count: usize| CELL_GAP * count.saturating_sub(1) as f32;
    let need =
        |shown: &[usize]| shown.iter().map(|&at| columns[at].min).sum::<f32>() + gaps(shown.len());
    let mut shown: Vec<usize> = (0..columns.len()).collect();
    while need(&shown) > available {
        let Some(position) = shown
            .iter()
            .enumerate()
            .filter(|&(_, &at)| columns[at].drop > 0)
            .max_by_key(|&(position, &at)| (columns[at].drop, position))
            .map(|(position, _)| position)
        else {
            break;
        };
        shown.remove(position);
    }
    let mut widths: Vec<f32> = shown.iter().map(|&at| columns[at].min).collect();
    let mut spare = (available - gaps(shown.len()) - widths.iter().sum::<f32>()).max(0.);
    for (position, &at) in shown.iter().enumerate() {
        if let Width::Fixed(preferred) = columns[at].width {
            let grow = (preferred - widths[position]).clamp(0., spare);
            widths[position] += grow;
            spare -= grow;
        }
    }
    let weight: f32 = shown
        .iter()
        .filter_map(|&at| match columns[at].width {
            Width::Flex(weight) => Some(weight),
            Width::Fixed(_) => None,
        })
        .sum();
    if weight > 0. {
        for (position, &at) in shown.iter().enumerate() {
            if let Width::Flex(share) = columns[at].width {
                widths[position] += spare * share / weight;
            }
        }
    }
    shown.into_iter().zip(widths).collect()
}

/// The room the cells of a list have in a panel `width` px wide.
fn list_width(width: f32) -> f32 {
    (width - CHROME_WIDTH - 2. * ROW_PAD).max(0.)
}

// -------------------------------------------------------------------- cells

fn missing() -> String {
    label("format.missing")
}

fn hex(value: u64) -> String {
    format!("0x{value:X}")
}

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

/// A thread's state, and for a waiting one what it waits for.
fn state_text(row: &ThreadRow) -> String {
    let state = label(&format!("details.inspect.state.{}", state_key(row.state)));
    match (row.state, row.wait_reason) {
        (ThreadState::Waiting, Some(reason)) => {
            let kind: WaitKind = wait_kind(reason);
            format!(
                "{state} ({})",
                label(&format!("details.inspect.wait.{}", kind.key()))
            )
        }
        _ => state,
    }
}

/// Where a thread starts: the image and the offset into it when the address
/// is in one, the address itself otherwise.
fn start_text(row: &ThreadRow) -> String {
    match (&row.start_module, row.start_offset, row.start_address) {
        (Some(module), Some(offset), _) => format!("{module}+{}", hex(offset)),
        (Some(module), None, _) => module.clone(),
        (None, _, Some(address)) => format!("0x{address:016X}"),
        _ => missing(),
    }
}

fn thread_cell(row: &ThreadRow, column: ThreadColumn, shares: &HashMap<u32, f32>) -> String {
    match column {
        ThreadColumn::Tid => row.tid.to_string(),
        ThreadColumn::Name => row.name.clone().unwrap_or_else(missing),
        ThreadColumn::State => state_text(row),
        ThreadColumn::Priority => row.priority.to_string(),
        ThreadColumn::CpuTime => pages::cpu_time(row.cpu_ms() as f64),
        ThreadColumn::CpuShare => shares.get(&row.tid).map_or_else(missing, |share| {
            format!("{}%", theme::cpu(f64::from(*share)))
        }),
        ThreadColumn::Switches => theme::count(f64::from(row.context_switches)),
        ThreadColumn::Started => {
            if row.created_at > 0 {
                pages::date_time(row.created_at as f64)
            } else {
                missing()
            }
        }
        ThreadColumn::Start => start_text(row),
    }
}

fn handle_cell(row: &HandleRow, column: HandleColumn) -> String {
    match column {
        HandleColumn::Handle => hex(row.handle),
        HandleColumn::Type => row.type_name.clone(),
        // The access column shows the mask and the rights column spells it out; both
        // sort by the mask.
        HandleColumn::Access => access_hex(row.granted_access),
    }
}

fn module_cell(row: &ModuleRow, column: ModuleColumn) -> String {
    let text = |value: &Option<String>| value.clone().filter(|v| !v.is_empty());
    match column {
        ModuleColumn::Name => text(&row.name)
            .or_else(|| row.path.as_deref().map(|path| file_name(path).to_owned()))
            .unwrap_or_else(missing),
        ModuleColumn::Base => format!("0x{:016X}", row.base),
        ModuleColumn::Size => theme::bytes(row.size as f64, false),
        ModuleColumn::Description => text(&row.description).unwrap_or_else(missing),
        ModuleColumn::Version => text(&row.version).unwrap_or_else(missing),
        ModuleColumn::Path => text(&row.path).unwrap_or_else(missing),
    }
}

fn allocation_cell(row: &Allocation, column: MemoryColumn) -> String {
    match column {
        MemoryColumn::Base => format!("0x{:016X}", row.base),
        MemoryColumn::Kind => label(&format!("details.inspect.kind.{}", row.kind.key())),
        MemoryColumn::Size => theme::bytes(row.size as f64, false),
        MemoryColumn::Committed => theme::bytes(row.committed as f64, false),
        MemoryColumn::Protect => {
            let text = protect_text(row.protect);
            match (text.is_empty(), row.mixed) {
                (true, _) => missing(),
                (false, true) => format!("{text}*"),
                (false, false) => text,
            }
        }
        MemoryColumn::Regions => row.regions.to_string(),
        MemoryColumn::Path => row
            .path
            .clone()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(missing),
    }
}

fn env_cell(row: &EnvRow, column: EnvColumn, revealed: &HashSet<String>) -> String {
    match column {
        EnvColumn::Key => row.key.clone(),
        EnvColumn::Value => env_display_value(row, revealed),
    }
}

fn connection_cell(row: &ConnectionRow, column: ConnectionColumn) -> String {
    match column {
        ConnectionColumn::Protocol => {
            let key = if row.ipv6 {
                format!("connections.protocolFilter.{}6", row.protocol)
            } else {
                format!("connections.protocolFilter.{}", row.protocol)
            };
            label(&key)
        }
        ConnectionColumn::Direction => label(&format!("connections.direction.{}", row.direction)),
        ConnectionColumn::State => row
            .state
            .as_deref()
            .map(|state| label(&format!("connections.state.{state}")))
            .unwrap_or_else(missing),
        ConnectionColumn::LocalAddress => row.local_address.clone(),
        ConnectionColumn::LocalPort => row.local_port.to_string(),
        ConnectionColumn::RemoteAddress => row
            .remote_address
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(missing),
        ConnectionColumn::RemotePort => row
            .remote_port
            .map(|port| port.to_string())
            .unwrap_or_else(missing),
        ConnectionColumn::Service => row
            .service
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(missing),
    }
}

/// The text of the row at `at` in `column`.
fn cell(
    body: &Body,
    at: usize,
    column: &Column,
    shares: &HashMap<u32, f32>,
    revealed: &HashSet<String>,
    rights: bool,
) -> String {
    match (body, column.sort) {
        (Body::Threads { rows }, Sort::Thread(sort)) => {
            rows.get(at).map(|row| thread_cell(row, sort, shares))
        }
        (Body::Handles { rows, .. }, Sort::Handle(sort)) => rows.get(at).map(|row| {
            if rights {
                access_text(row.granted_access)
            } else {
                handle_cell(row, sort)
            }
        }),
        (Body::Modules { rows }, Sort::Module(sort)) => {
            rows.get(at).map(|row| module_cell(row, sort))
        }
        (Body::Memory { allocations, .. }, Sort::Memory(sort)) => {
            allocations.get(at).map(|row| allocation_cell(row, sort))
        }
        (Body::Environment { rows }, Sort::Env(sort)) => {
            rows.get(at).map(|row| env_cell(row, sort, revealed))
        }
        (Body::Environment { .. }, Sort::EnvActions) => Some(String::new()),
        (Body::Connections { rows, .. }, Sort::Connection(sort)) => {
            rows.get(at).map(|row| connection_cell(row, sort))
        }
        _ => None,
    }
    .unwrap_or_default()
}

/// Whether `column` is the one that spells a handle's access out.
fn is_rights(column: &Column) -> bool {
    column.label == "details.inspect.column.rights"
}

/// How many rows the reply holds.
fn row_count(reply: &InspectReply) -> usize {
    match &reply.body {
        Body::Threads { rows } => rows.len(),
        Body::Handles { rows, .. } => rows.len(),
        Body::Modules { rows } => rows.len(),
        Body::Memory { allocations, .. } => allocations.len(),
        Body::Environment { rows } => rows.len(),
        Body::Connections { rows, .. } => rows.len(),
        Body::None => 0,
    }
}

/// The positions of the rows to show: the ones that match `query`, ordered by
/// the column at `column`.
fn order_rows(
    reply: &InspectReply,
    query: &str,
    column: usize,
    descending: bool,
    shares: &HashMap<u32, f32>,
    revealed: &HashSet<String>,
) -> Vec<u32> {
    let Some(column) = columns(reply.kind).get(column) else {
        return Vec::new();
    };
    match (&reply.body, column.sort) {
        (Body::Threads { rows }, Sort::Thread(sort)) => {
            order_threads(rows, query, sort, descending, shares)
        }
        (Body::Handles { rows, .. }, Sort::Handle(sort)) => {
            order_handles(rows, query, sort, descending)
        }
        (Body::Modules { rows }, Sort::Module(sort)) => {
            order_modules(rows, query, sort, descending)
        }
        (Body::Memory { allocations, .. }, Sort::Memory(sort)) => {
            order_allocations(allocations, query, sort, descending)
        }
        (Body::Environment { rows }, Sort::Env(sort)) => {
            order_env_rows(rows, query, sort, descending, revealed)
        }
        (Body::Environment { rows }, Sort::EnvActions) => {
            order_env_rows(rows, query, EnvColumn::Key, descending, revealed)
        }
        (Body::Connections { rows, .. }, Sort::Connection(sort)) => {
            order_connections(rows, query, sort, descending)
        }
        _ => Vec::new(),
    }
}

/// Each thread's share of a core between two readings of one process.
fn thread_shares(
    before: Option<&InspectReply>,
    after: &InspectReply,
    kept: &HashMap<u32, f32>,
) -> HashMap<u32, f32> {
    let (Some(before), Body::Threads { rows: after_rows }) = (before, &after.body) else {
        return HashMap::new();
    };
    let Body::Threads { rows: before_rows } = &before.body else {
        return HashMap::new();
    };
    let elapsed = after.read_at.saturating_sub(before.read_at);
    if elapsed <= 0 {
        return kept.clone();
    }
    cpu_shares(before_rows, after_rows, elapsed as u64)
}

/// The list as text, one line a row with the columns' headings first, tab
/// separated: what pastes into a spreadsheet.
fn list_text(
    reply: &InspectReply,
    order: &[u32],
    shares: &HashMap<u32, f32>,
    revealed: &HashSet<String>,
) -> String {
    let columns = columns(reply.kind);
    let mut text = columns
        .iter()
        .filter(|column| !matches!(column.sort, Sort::EnvActions))
        .map(|column| label(column.label))
        .collect::<Vec<_>>()
        .join("\t");
    for &at in order {
        text.push('\n');
        text.push_str(
            &columns
                .iter()
                .filter(|column| !matches!(column.sort, Sort::EnvActions))
                .map(|column| {
                    crate::frontend::tables::spreadsheet_cell(cell(
                        &reply.body,
                        at as usize,
                        column,
                        shares,
                        revealed,
                        is_rights(column),
                    ))
                })
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    text
}

// -------------------------------------------------------------------- state

/// A reply as the background task leaves it: the typed reply, each thread's
/// share and the rows to show in order.
type Read = (InspectReply, HashMap<u32, f32>, Vec<u32>);

/// What one tab keeps of its last reading.
pub(in crate::frontend) struct Tab {
    pub(in crate::frontend) reply: Option<Arc<InspectReply>>,
    /// The positions in the reply's rows to show, in order.
    order: Arc<Vec<u32>>,
    shares: Arc<HashMap<u32, f32>>,
    /// The column the rows are ordered by, and which way.
    sort: usize,
    descending: bool,
    /// What `order` was made for (query, column, direction).
    order_key: (String, usize, bool),
    /// A newer ordering has been asked for or installed since a task started.
    order_seq: u64,
    /// A reading is under way, and since when: one that never answers (its
    /// thread died) is given up after `STALLED`.
    pub(in crate::frontend) loading: bool,
    asked: Option<Instant>,
    failed: Option<String>,
    list: UniformListScrollHandle,
}

impl Tab {
    fn new() -> Self {
        Self {
            reply: None,
            order: Arc::new(Vec::new()),
            shares: Arc::new(HashMap::new()),
            sort: 0,
            descending: false,
            order_key: (String::new(), 0, false),
            order_seq: 0,
            loading: false,
            asked: None,
            failed: None,
            list: UniformListScrollHandle::new(),
        }
    }
}

/// The open panel's process and its five tabs.
pub(in crate::frontend) struct State {
    pub(in crate::frontend) pid: u32,
    pub(in crate::frontend) create_time: i64,
    /// The name shown in the panel's heading.
    pub(in crate::frontend) name: String,
    /// Tells this opening from an earlier one: a reply or a timer of another
    /// is dropped.
    generation: u64,
    pub(in crate::frontend) tab: InspectKind,
    query: String,
    pub(in crate::frontend) tabs: [Tab; 6],
    /// Sensitive environment variables the user revealed for this process.
    pub(in crate::frontend) revealed: HashSet<String>,
    /// The panel's search box, which lives as long as the panel does.
    input: Entity<InputState>,
    _subscription: Option<Subscription>,
}

impl State {
    fn new(
        pid: u32,
        create_time: i64,
        name: String,
        generation: u64,
        input: Entity<InputState>,
        subscription: Option<Subscription>,
    ) -> Self {
        Self {
            pid,
            create_time,
            name,
            generation,
            tab: InspectKind::Threads,
            query: String::new(),
            tabs: std::array::from_fn(|_| Tab::new()),
            revealed: HashSet::new(),
            input,
            _subscription: subscription,
        }
    }

    /// Points the open panel at another process instance, keeping the chosen
    /// tab and search; readings of the old process are dropped.
    fn reset_to(&mut self, pid: u32, create_time: i64, name: String, generation: u64) {
        self.pid = pid;
        self.create_time = create_time;
        self.name = name;
        self.generation = generation;
        self.tabs = std::array::from_fn(|_| Tab::new());
        self.revealed.clear();
    }
}

/// What the panel shows in place of the table.
enum Content {
    /// Nothing read yet.
    Loading,
    Failed(String),
    /// The system refused or the process is gone: ordinary states, shown as
    /// information.
    Refused(Access),
    Table,
}

impl Desktop {
    /// Opens the docked inspection panel for the process in `args` and reads
    /// its first tab. The panel is not modal: the list stays usable and a
    /// newly selected process replaces the inspected one.
    pub(in crate::frontend) fn inspect_open(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pid = number(args, "pid") as u32;
        let create_time = number(args, "createTime") as i64;
        if create_time <= 0 {
            return;
        }
        if self.page != "processes" {
            self.act(Action::Page("processes".into()), window, cx);
        }
        let name = {
            let given = text(args, "name").to_owned();
            if !given.is_empty() {
                given
            } else {
                values(&self.snapshot["processes"])
                    .iter()
                    .find(|process| {
                        process["pid"].as_u64() == Some(u64::from(pid))
                            && process["createTime"].as_i64() == Some(create_time)
                    })
                    .map(model::title)
                    .unwrap_or_default()
            }
        };
        if let Some(state) = self.ui.inspect.as_ref()
            && state.pid == pid
            && state.create_time == create_time
        {
            cx.notify();
            return;
        }
        self.ui.inspect_generation += 1;
        let generation = self.ui.inspect_generation;
        if let Some(state) = self.ui.inspect.as_mut() {
            state.reset_to(pid, create_time, name, generation);
        } else {
            let input = cx.new(|cx| InputState::new(window, cx));
            let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = input.read(cx).value().to_string();
                    this.inspect_query(query, window, cx);
                }
            });
            self.ui.inspect = Some(State::new(
                pid,
                create_time,
                name,
                generation,
                input,
                Some(subscription),
            ));
        }
        // A test may open the panel on a tab other than the first.
        if let Some(tab) = args["tab"].as_str().and_then(InspectKind::parse)
            && let Some(state) = self.ui.inspect.as_mut()
        {
            state.tab = tab;
        }
        self.inspect_start(window, cx);
        cx.notify();
    }

    /// Reads the tab the panel opens on and starts the timer that keeps the
    /// thread tab current while the panel is shown on the process page.
    fn inspect_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((generation, tab)) = self
            .ui
            .inspect
            .as_ref()
            .map(|state| (state.generation, state.tab))
        else {
            return;
        };
        self.inspect_read(tab, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                smol::Timer::after(REFRESH).await;
                let keep = this.update_in(cx, |this, window, cx| {
                    this.inspect_tick(generation, window, cx)
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The timer: reads the thread tab again while the panel is shown. Ends
    /// (false) when the panel closes, the process page is left, or the panel
    /// was pointed at another process.
    fn inspect_tick(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != "processes" {
            if self
                .ui
                .inspect
                .as_ref()
                .is_some_and(|state| state.generation == generation)
            {
                self.ui.inspect = None;
            }
            return false;
        }
        let Some(state) = self
            .ui
            .inspect
            .as_ref()
            .filter(|state| state.generation == generation)
        else {
            return false;
        };
        let tab = &state.tabs[tab_index(InspectKind::Threads)];
        let gone = tab
            .reply
            .as_ref()
            .is_some_and(|reply| reply.access != Access::Ok);
        let visible = self
            .host
            .get_window("main")
            .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false));
        if state.tab == InspectKind::Threads && !gone && visible {
            self.inspect_read(InspectKind::Threads, window, cx);
        }
        true
    }

    /// Asks for a tab to be read, unless it is being read.
    fn inspect_read(&mut self, kind: InspectKind, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.options.fixture.is_none();
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        let args = json!({
            "pid": state.pid,
            "createTime": state.create_time,
            "kind": kind.key(),
            "generation": state.generation,
        });
        let tab = &mut state.tabs[tab_index(kind)];
        if tab.loading && tab.asked.is_some_and(|asked| asked.elapsed() < STALLED) {
            return;
        }
        // A fixture answers no request, so nothing would end the reading.
        tab.loading = live;
        tab.asked = Some(Instant::now());
        self.request("inspect_process", args, None, window, cx);
    }

    /// A reply of `inspect_process`, turned into rows and ordered off the UI
    /// thread.
    pub(in crate::frontend) fn inspect_arrived(
        &mut self,
        args: &Value,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = args["kind"].as_str().and_then(InspectKind::parse) else {
            return;
        };
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        if args["generation"].as_u64() != Some(state.generation)
            || number(args, "pid") as u32 != state.pid
            || number(args, "createTime") as i64 != state.create_time
        {
            return;
        }
        let generation = state.generation;
        let query = state.query.clone();
        let revealed = state.revealed.clone();
        let tab = &mut state.tabs[tab_index(kind)];
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                tab.loading = false;
                tab.failed = Some(
                    error["message"]
                        .as_str()
                        .or_else(|| error.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                );
                cx.notify();
                return;
            }
        };
        let key = (query, tab.sort, tab.descending);
        let before = tab.reply.clone();
        let kept = tab.shares.clone();
        let task = cx.background_executor().spawn({
            let key = key.clone();
            async move {
                let reply: InspectReply =
                    serde_json::from_value(value).map_err(|error| error.to_string())?;
                let shares = thread_shares(before.as_deref(), &reply, &kept);
                let order = order_rows(&reply, &key.0, key.1, key.2, &shares, &revealed);
                Ok::<_, String>((reply, shares, order))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.inspect_installed(generation, kind, key, result, cx)
            });
        })
        .detach();
    }

    fn inspect_installed(
        &mut self,
        generation: u64,
        kind: InspectKind,
        key: (String, usize, bool),
        result: Result<Read, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .ui
            .inspect
            .as_mut()
            .filter(|state| state.generation == generation)
        else {
            return;
        };
        let query = state.query.clone();
        let tab = &mut state.tabs[tab_index(kind)];
        tab.loading = false;
        match result {
            Err(error) => tab.failed = Some(error),
            Ok((reply, shares, order)) => {
                tab.failed = None;
                tab.reply = Some(Arc::new(reply));
                tab.shares = Arc::new(shares);
                tab.order = Arc::new(order);
                tab.order_seq += 1;
                tab.order_key = key.clone();
                // The query or the order changed while it was read.
                if key != (query, tab.sort, tab.descending) {
                    self.inspect_reorder(kind, false, cx);
                }
            }
        }
        cx.notify();
    }

    /// Orders the rows of a tab again, off the UI thread, and scrolls to the top
    /// when `to_top` (the user asked for the new order).
    fn inspect_reorder(&mut self, kind: InspectKind, to_top: bool, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        let generation = state.generation;
        let query = state.query.clone();
        let revealed = state.revealed.clone();
        let tab = &mut state.tabs[tab_index(kind)];
        let Some(reply) = tab.reply.clone() else {
            return;
        };
        let key = (query, tab.sort, tab.descending);
        tab.order_seq += 1;
        tab.order_key = key.clone();
        let seq = tab.order_seq;
        let shares = tab.shares.clone();
        let task = cx
            .background_executor()
            .spawn(async move { order_rows(&reply, &key.0, key.1, key.2, &shares, &revealed) });
        cx.spawn(async move |this, cx| {
            let order = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this
                    .ui
                    .inspect
                    .as_mut()
                    .filter(|state| state.generation == generation)
                else {
                    return;
                };
                let tab = &mut state.tabs[tab_index(kind)];
                if tab.order_seq != seq {
                    return;
                }
                tab.order = Arc::new(order);
                if to_top && !tab.order.is_empty() {
                    tab.list.scroll_to_item(0, ScrollStrategy::Top);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn inspect_query(&mut self, query: String, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        if state.query == query {
            return;
        }
        state.query = query;
        let kind = state.tab;
        self.inspect_reorder(kind, true, cx);
    }

    /// A press on a column heading: ordered by it, and the other way round
    /// when it already was. Numbers start with the largest.
    fn inspect_sort(&mut self, column: usize, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        let kind = state.tab;
        let Some(heading) = columns(kind).get(column) else {
            return;
        };
        let tab = &mut state.tabs[tab_index(kind)];
        if tab.sort == column {
            tab.descending = !tab.descending;
        } else {
            tab.sort = column;
            tab.descending = heading.right;
        }
        self.inspect_reorder(kind, true, cx);
        cx.notify();
    }

    fn inspect_show(&mut self, kind: InspectKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        state.tab = kind;
        let stale = {
            let tab = &state.tabs[tab_index(kind)];
            tab.reply.is_some() && tab.order_key != (state.query.clone(), tab.sort, tab.descending)
        };
        if stale {
            self.inspect_reorder(kind, true, cx);
        }
        self.inspect_read(kind, window, cx);
        cx.notify();
    }

    /// Shows or hides a sensitive environment value of the inspected process.
    fn inspect_toggle_reveal(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_mut() else {
            return;
        };
        if !state.revealed.remove(&key) {
            state.revealed.insert(key);
        }
        let kind = InspectKind::Environment;
        self.inspect_reorder(kind, false, cx);
        cx.notify();
    }

    fn inspect_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_ref() else {
            return;
        };
        let tab = &state.tabs[tab_index(state.tab)];
        let Some(reply) = tab.reply.as_ref() else {
            return;
        };
        let text = list_text(reply, &tab.order, &tab.shares, &state.revealed);
        self.act(Action::Copy(text, "details.inspect.copied"), window, cx);
    }

    /// The controls that go through `Action::Preference`.
    pub(in crate::frontend) fn inspect_preference(
        &mut self,
        key: &str,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            "inspectOpen" => self.inspect_open(value, window, cx),
            "inspectClose" => self.inspect_close(cx),
            "inspectTab" => {
                if let Some(kind) = value.as_str().and_then(InspectKind::parse) {
                    self.inspect_show(kind, window, cx);
                }
            }
            "inspectConnections" => {
                if let Some(state) = self.ui.inspect.as_ref() {
                    let pid = state.pid;
                    self.act(Action::NetworkView("connections".into()), window, cx);
                    self.act(
                        Action::Show("network".into(), format!("pid:{pid}")),
                        window,
                        cx,
                    );
                }
            }
            "inspectSort" => {
                if let Some(column) = value.as_u64() {
                    self.inspect_sort(column as usize, cx);
                }
            }
            _ => {}
        }
    }

    /// Follows a newly selected process: the panel reads the selected process
    /// instance, keeping the chosen tab and search.
    pub(in crate::frontend) fn inspect_follow_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != "processes" {
            return;
        }
        let Some(state) = self.ui.inspect.as_ref() else {
            return;
        };
        let Some(key) = self.selected.get("processes").cloned() else {
            return;
        };
        let Some(picked) = self.details_pick(&key) else {
            return;
        };
        let Some(process) = picked.process else {
            return;
        };
        let some_pid = process["pid"].as_u64().map(|pid| pid as u32);
        let some_create = process["createTime"].as_i64();
        let (Some(pid), Some(create_time)) = (some_pid, some_create) else {
            return;
        };
        if create_time <= 0 || (pid == state.pid && create_time == state.create_time) {
            return;
        }
        let name = model::title(process);
        self.ui.inspect_generation += 1;
        let generation = self.ui.inspect_generation;
        if let Some(state) = self.ui.inspect.as_mut() {
            state.reset_to(pid, create_time, name, generation);
        }
        self.inspect_start(window, cx);
        cx.notify();
    }

    /// Closes the panel. The timer notices that the state is gone and ends;
    /// replies still on their way find no state.
    pub(in crate::frontend) fn inspect_close(&mut self, cx: &mut Context<Self>) {
        self.ui.inspect = None;
        cx.notify();
    }

    /// Closes the panel when the process page is left, so no background read
    /// continues on another page.
    pub(in crate::frontend) fn inspect_leave_page(&mut self) {
        self.ui.inspect = None;
    }

    // ---------------------------------------------------------------- view

    /// The width of the card where the list and the docked panel sit: the
    /// main area less the card's side margins.
    fn inspect_left_width(&self, window: &Window) -> f32 {
        let viewport = f32::from(window.viewport_size().width);
        let navigation = if self.nav_top {
            0.
        } else {
            self.side_nav_width()
        };
        (viewport - navigation - 24.).max(0.)
    }

    /// The docked inspection panel below the process list, with its splitter;
    /// none while it is closed.
    pub(in crate::frontend) fn inspect_panel_ui(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.page != "processes" || self.ui.inspect.is_none() {
            return None;
        }
        let p = self.palette;
        let viewport = window.viewport_size();
        let height = clamp_inspect_height(self.inspect_height, f32::from(viewport.height));
        let list_room = list_width(self.inspect_left_width(window));
        let (
            kind,
            pid,
            name,
            tab_reply,
            order,
            shares,
            shown_cols,
            sort_desc,
            list,
            query,
            revealed,
            input,
            tabs_state,
        ) = {
            let state = self.ui.inspect.as_ref()?;
            let kind = state.tab;
            let tab = &state.tabs[tab_index(kind)];
            (
                kind,
                state.pid,
                state.name.clone(),
                tab.reply.clone(),
                tab.order.clone(),
                tab.shares.clone(),
                layout(columns(kind), list_room),
                (tab.sort, tab.descending),
                tab.list.clone(),
                state.query.clone(),
                state.revealed.clone(),
                state.input.clone(),
                (tab.failed.clone(), false),
            )
        };
        let reply = tab_reply;
        let (failed, _) = tabs_state;
        let heads = columns(kind);
        let content = match (&reply, &failed) {
            (Some(reply), _) if reply.access != Access::Ok => Content::Refused(reply.access),
            (Some(_), _) => Content::Table,
            (None, Some(error)) => Content::Failed(error.clone()),
            (None, None) => Content::Loading,
        };
        let failed = failed.filter(|_| reply.is_some());

        let tabs = self.segments(
            "inspect-tabs",
            TABS.iter()
                .map(|tab| {
                    (
                        label(&format!("details.inspect.tab.{}", tab.key())),
                        None,
                        Action::Preference("inspectTab".into(), json!(tab.key())),
                        *tab == kind,
                    )
                })
                .collect(),
            cx,
        );
        let search = {
            let field = self.text_field(
                &input,
                widgets::input(&input).cleanable(true),
                Field::Boxed,
                label("details.inspect.search").into(),
                true,
                window,
                cx,
            );
            field.flex_1().min_w(px(160.))
        };
        let refresh = self
            .btn(
                "inspect-refresh",
                label("details.inspect.refresh"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| this.inspect_read(kind, window, cx)));
        let copy = self
            .btn(
                "inspect-copy",
                label("details.inspect.copy"),
                Some("CopyIcon"),
                Tone::Plain,
            )
            .inert(order.is_empty())
            .on_click(cx.listener(|this, _, window, cx| this.inspect_copy(window, cx)));
        let connections = (kind == InspectKind::Connections).then(|| {
            self.btn(
                "inspect-connections-open",
                label("details.inspect.connections.open"),
                Some("NetworkIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.preference("inspectConnections", json!(null), window, cx)
            }))
        });
        let close = self
            .btn(
                "inspect-close",
                label("common.close"),
                Some("DismissIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, _, cx| this.inspect_close(cx)));
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(tabs)
            .child(search)
            .child(refresh)
            .child(copy)
            .when_some(connections, |d, button| d.child(button));

        let summary = reply
            .as_ref()
            .filter(|reply| reply.access == Access::Ok)
            .map(|reply| self.inspect_summary(reply, order.len(), !query.trim().is_empty()));
        let mut notes: Vec<AnyElement> = Vec::new();
        if let Some(reply) = reply.as_ref().filter(|r| r.access == Access::Ok) {
            if reply.partial {
                notes.push(self.inspect_note(label("details.inspect.partial")));
            }
            if matches!(
                &reply.body,
                Body::Connections {
                    complete: false,
                    ..
                }
            ) {
                notes.push(self.inspect_note(label("details.inspect.connections.partial")));
            }
            if let Some(cut) = reply.truncated {
                notes.push(self.inspect_note(tr!(
                    "details.inspect.omitted",
                    count = crate::regional::digits(&cut.rows.to_string())
                )));
            }
        }
        if let Some(error) = failed {
            notes.push(self.inspect_note(tr!("details.inspect.failed", error = error)));
        }

        let body = match content {
            Content::Loading => self
                .inspect_panel("InfoIcon", label("details.inspect.loading"))
                .child(
                    div()
                        .mt(px(10.))
                        .w(px(180.))
                        .child(self.progress_bar(None, cx)),
                )
                .into_any_element(),
            Content::Failed(error) => self
                .inspect_panel("InfoIcon", tr!("details.inspect.failed", error = error))
                .into_any_element(),
            Content::Refused(access) => self
                .inspect_panel(
                    match access {
                        Access::Exited | Access::Unsupported => "InfoIcon",
                        _ => "LockIcon",
                    },
                    label(match access {
                        Access::Denied => "details.inspect.access.denied",
                        Access::Protected => "details.inspect.access.protected",
                        Access::Exited => "details.inspect.access.exited",
                        _ => "details.inspect.access.unsupported",
                    }),
                )
                .into_any_element(),
            Content::Table => match reply.clone() {
                Some(reply) if !order.is_empty() => self.inspect_table(
                    reply, order, shares, shown_cols, heads, sort_desc, list, revealed, cx,
                ),
                Some(reply) => {
                    let message = if row_count(&reply) == 0 {
                        match &reply.body {
                            Body::Connections {
                                complete: false, ..
                            } => label("details.inspect.connections.unavailable"),
                            Body::Connections { .. } => label("details.inspect.connections.empty"),
                            _ => label("details.inspect.empty"),
                        }
                    } else {
                        label("details.inspect.noMatch")
                    };
                    self.inspect_panel("InfoIcon", message).into_any_element()
                }
                None => div().into_any_element(),
            },
        };
        let read_at = reply.as_deref().and_then(|reply| {
            (reply.read_at > 0).then(|| {
                let mut hint = tr!(
                    "details.inspect.readAt",
                    time = pages::date_time(reply.read_at as f64)
                );
                if kind == InspectKind::Threads && reply.access == Access::Ok {
                    hint.push_str(" · ");
                    hint.push_str(&label("details.inspect.liveHint"));
                }
                hint
            })
        });
        let panel = div()
            .flex_shrink_0()
            .h(px(height))
            .flex()
            .flex_col()
            .child(self.inspect_splitter(height, f32::from(viewport.height), window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .line_height(relative(1.4))
                    .border_t_1()
                    .border_color(p.stroke)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(10.))
                            .child(
                                div()
                                    .text_size(theme::font(14.))
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .child(tr!("details.inspect.title", name = name)),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .text_color(p.faint)
                                    .child(tr!("details.inspect.pid", pid = pid)),
                            )
                            .child(div().flex_1())
                            .child(close),
                    )
                    .child(toolbar)
                    .children(summary)
                    .children(notes)
                    .child(body)
                    .when_some(read_at, |d, hint| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(theme::font(11.))
                                .text_color(p.faint)
                                .child(hint),
                        )
                    }),
            )
            .into_any_element();
        Some(panel)
    }

    /// The handle above the panel: drag it, use the arrow keys, Home or End,
    /// or double-click to go back to the default height.
    fn inspect_splitter(
        &self,
        height: f32,
        viewport_height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let focus = window
            .use_keyed_state("inspect-splitter-focus", cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let dragging = self
            .drag
            .as_ref()
            .is_some_and(|(kind, _, _)| kind == "inspect");
        let shown = dragging || focus.is_focused(window);
        let grip = div()
            .absolute()
            .left(relative(0.5))
            .ml(px(-20.))
            .top(px(2.))
            .w(px(40.))
            .h(px(2.))
            .rounded(px(1.))
            .bg(if dragging { p.accent } else { p.stroke_strong })
            .when(!shown, |grip| {
                grip.opacity(0.45)
                    .group_hover("inspect-splitter", |style| style.opacity(1.))
            });
        div()
            .id("inspect-splitter")
            .group("inspect-splitter")
            .relative()
            .flex_shrink_0()
            .h(px(6.))
            .cursor_row_resize()
            .track_focus(&focus)
            .role(Role::Splitter)
            .aria_label(label("details.inspect.resize"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        this.drag = None;
                        this.inspect_height = clamp_inspect_height(
                            INSPECT_DEFAULT_HEIGHT,
                            f32::from(window.viewport_size().height),
                        );
                        this.prefs.set("inspectHeight", this.inspect_height);
                    } else {
                        this.drag = Some(("inspect".into(), event.position, height));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let max = (viewport_height * INSPECT_MAX_SHARE).max(INSPECT_MIN_HEIGHT);
                let height = match event.keystroke.key.as_str() {
                    "up" => this.inspect_height + HEIGHT_STEP,
                    "down" => this.inspect_height - HEIGHT_STEP,
                    "home" => INSPECT_MIN_HEIGHT,
                    "end" => max,
                    _ => return,
                };
                this.inspect_height =
                    clamp_inspect_height(height, f32::from(window.viewport_size().height));
                this.prefs.set("inspectHeight", this.inspect_height);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(grip)
            .into_any_element()
    }

    /// The text above the table: how many rows, and what they are made of.
    fn inspect_summary(&self, reply: &InspectReply, shown: usize, filtered: bool) -> AnyElement {
        let p = self.palette;
        let total = match &reply.body {
            Body::Handles { total, .. } => *total,
            _ => row_count(reply) as u64,
        };
        let digits = |value: u64| crate::regional::digits(&value.to_string());
        let mut parts: Vec<String> = Vec::new();
        parts.push(if filtered {
            tr!(
                "details.inspect.summary.shown",
                shown = digits(shown as u64),
                total = digits(row_count(reply) as u64)
            )
        } else {
            tr!("details.inspect.summary.total", count = digits(total))
        });
        match &reply.body {
            Body::Handles { by_type, .. } if !by_type.is_empty() => {
                let list = by_type
                    .iter()
                    .take(TYPES_SHOWN)
                    .map(|entry| format!("{} {}", entry.type_name, digits(entry.count)))
                    .collect::<Vec<_>>()
                    .join(", ");
                parts.push(tr!("details.inspect.summary.types", list = list));
            }
            Body::Memory { totals, .. } => {
                for (kind, part) in [
                    ("image", totals.image),
                    ("mapped", totals.mapped),
                    ("private", totals.private),
                ] {
                    parts.push(tr!(
                        "details.inspect.summary.part",
                        kind = label(&format!("details.inspect.kind.{kind}")),
                        size = theme::bytes(part.committed as f64, false)
                    ));
                }
            }
            _ => {}
        }
        div()
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .child(parts.join(" · "))
            .into_any_element()
    }

    /// A boxed remark about what the table leaves out.
    fn inspect_note(&self, text: String) -> AnyElement {
        let p = self.palette;
        div()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .child(text)
            .into_any_element()
    }

    /// A message in the place of the table, filling the panel's row area.
    fn inspect_panel(&self, glyph: &str, text: String) -> Div {
        let p = self.palette;
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(24.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .child(icon(glyph, p.muted).size(px(20.)).flex_shrink_0())
            .child(
                div()
                    .max_w(px(520.))
                    .text_center()
                    .text_color(p.muted)
                    .child(text),
            )
    }

    /// The table: its headings and the rows in view.
    #[allow(clippy::too_many_arguments)]
    fn inspect_table(
        &self,
        reply: Arc<InspectReply>,
        order: Arc<Vec<u32>>,
        shares: Arc<HashMap<u32, f32>>,
        shown: Vec<(usize, f32)>,
        heads: &'static [Column],
        (sort, descending): (usize, bool),
        list: UniformListScrollHandle,
        revealed: HashSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let owner = cx.entity().downgrade();
        let header = div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(CELL_GAP))
            .px(px(ROW_PAD))
            .border_b_1()
            .border_color(p.stroke)
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .children(shown.iter().map(|&(at, width)| {
                let head = &heads[at];
                div()
                    .id(("inspect-heading", at))
                    .w(px(width))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .when(head.right, |cell| cell.justify_end())
                    .hover(move |style| style.text_color(p.ink))
                    .on_click(cx.listener(move |this, _, _, cx| this.inspect_sort(at, cx)))
                    .child(div().truncate().child(label(head.label)))
                    .when(sort == at, |cell| {
                        cell.child(
                            icon(
                                if descending {
                                    "SortDescendingIcon"
                                } else {
                                    "SortAscendingIcon"
                                },
                                p.muted,
                            )
                            .size(px(12.))
                            .flex_shrink_0(),
                        )
                    })
            }));
        let count = order.len();
        let base = list.0.borrow().base_handle.clone();
        let row_owner = owner.clone();
        let rows = uniform_list("inspect-rows", count, {
            let list_shown = shown.clone();
            let revealed = revealed.clone();
            move |range: Range<usize>, _window, cx| {
                let mono = theme::mono_font(cx);
                range
                    .filter_map(|index| {
                        let position = *order.get(index)? as usize;
                        let row_actions = matches!(&reply.body, Body::Environment { .. });
                        Some(
                            div()
                                .id(("inspect-row", index))
                                .h(px(ROW_HEIGHT))
                                .flex()
                                .items_center()
                                .gap(px(CELL_GAP))
                                .px(px(ROW_PAD))
                                .text_size(theme::font(12.))
                                .text_color(p.ink)
                                .hover(move |style| style.bg(p.hover))
                                .children(list_shown.iter().map(|&(at, width)| {
                                    let head = &heads[at];
                                    if row_actions && matches!(head.sort, Sort::EnvActions) {
                                        let Body::Environment { rows } = &reply.body else {
                                            return div().into_any_element();
                                        };
                                        let Some(row) = rows.get(position) else {
                                            return div().into_any_element();
                                        };
                                        let key = row.key.clone();
                                        let sensitive = env_sensitive_key(&key);
                                        let is_revealed = revealed.contains(&key);
                                        let key_owner = row_owner.clone();
                                        let value_owner = row_owner.clone();
                                        let toggle_owner = row_owner.clone();
                                        let key_copy = key.clone();
                                        let shown_value = env_display_value(row, &revealed);
                                        let mut actions = div()
                                            .w(px(width))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.));
                                        if sensitive {
                                            actions = actions.child(
                                                div()
                                                    .id(("inspect-env-reveal", position))
                                                    .flex_shrink_0()
                                                    .px(px(6.))
                                                    .h(px(20.))
                                                    .flex()
                                                    .items_center()
                                                    .rounded(px(3.))
                                                    .border_1()
                                                    .border_color(p.stroke)
                                                    .cursor_pointer()
                                                    .hover(move |style| style.bg(p.hover))
                                                    .child(label(if is_revealed {
                                                        "details.inspect.env.hide"
                                                    } else {
                                                        "details.inspect.env.show"
                                                    }))
                                                    .on_click(move |_, window, cx| {
                                                        let owner = toggle_owner.clone();
                                                        let key = key.clone();
                                                        window.defer(cx, move |_, cx| {
                                                            let _ = owner.update(cx, |this, cx| {
                                                                this.inspect_toggle_reveal(
                                                                    key.clone(),
                                                                    cx,
                                                                )
                                                            });
                                                        });
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    ),
                                            );
                                        }
                                        for (id, glyph, tip, value, what, target) in [
                                            (
                                                "inspect-env-copy-key",
                                                "CopyIcon",
                                                label("details.inspect.env.copyKey"),
                                                key_copy,
                                                "details.inspect.env.copiedKey",
                                                key_owner,
                                            ),
                                            (
                                                "inspect-env-copy-value",
                                                "CopyIcon",
                                                label("details.inspect.env.copyValue"),
                                                shown_value,
                                                "details.inspect.env.copiedValue",
                                                value_owner,
                                            ),
                                        ] {
                                            let tip = tip.clone();
                                            actions = actions.child(
                                                div()
                                                    .id((id, position))
                                                    .size(px(22.))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .rounded(px(3.))
                                                    .cursor_pointer()
                                                    .hover(move |style| style.bg(p.hover))
                                                    .aria_label(tip.clone())
                                                    .tooltip(move |window, cx| {
                                                        widgets::tooltip(tip.clone(), window, cx)
                                                    })
                                                    .child(icon(glyph, p.muted).size(px(12.)))
                                                    .on_click(move |_, window, cx| {
                                                        let owner = target.clone();
                                                        let value = value.clone();
                                                        window.defer(cx, move |window, cx| {
                                                            let _ = owner.update(cx, |this, cx| {
                                                                this.act(
                                                                    Action::Copy(
                                                                        value.clone(),
                                                                        what,
                                                                    ),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        });
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    ),
                                            );
                                        }
                                        return actions.into_any_element();
                                    }
                                    let text = cell(
                                        &reply.body,
                                        position,
                                        head,
                                        &shares,
                                        &revealed,
                                        is_rights(head),
                                    );
                                    div()
                                        .w(px(width))
                                        .flex_shrink_0()
                                        .min_w_0()
                                        .truncate()
                                        .when(head.right, |cell| {
                                            cell.text_right().font_features(theme::tabular())
                                        })
                                        .when(head.mono, |cell| cell.font_family(mono.clone()))
                                        .child(text)
                                        .into_any_element()
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        })
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&list);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(rows)
                    .child(scrollbar::scrollbar("inspect-scrollbar", &base, p.dark)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Column, INSPECT_DEFAULT_HEIGHT, INSPECT_MIN_HEIGHT, TABS, THREAD_COLUMNS, Width,
        clamp_inspect_height, columns, connection_cell, layout, list_width, order_rows, tab_index,
    };
    use goodgood_core::inspect::model::{
        ConnectionColumn, ConnectionRow, ENV_MASK, EnvColumn, EnvRow, order_env_rows,
    };
    use goodgood_core::inspect::{Access, Body, InspectKind, InspectReply};
    use std::collections::{HashMap, HashSet};

    fn widths(columns: &[Column], available: f32) -> Vec<(usize, f32)> {
        layout(columns, available)
    }

    /// The row's width: the cells and the gaps between them.
    fn total(shown: &[(usize, f32)]) -> f32 {
        let gaps = super::CELL_GAP * shown.len().saturating_sub(1) as f32;
        shown.iter().map(|(_, width)| width).sum::<f32>() + gaps
    }

    #[test]
    fn a_wide_panel_shows_every_column_and_fills_the_row() {
        for kind in TABS {
            let heads = columns(kind);
            let available = list_width(1400.);
            let shown = widths(heads, available);
            assert_eq!(shown.len(), heads.len(), "{kind:?}");
            assert!((total(&shown) - available).abs() < 0.01, "{kind:?}");
            for (at, width) in &shown {
                assert!(*width >= heads[*at].min - 0.001);
            }
        }
    }

    #[test]
    fn a_narrow_panel_drops_columns_by_their_order_and_never_the_ones_that_stay() {
        // The card's left side in the smallest window is about 616 px wide.
        let available = list_width(616.);
        for kind in TABS {
            let heads = columns(kind);
            let shown = widths(heads, available);
            // The thread, module and memory tables are the ones too wide for it.
            assert!(
                shown.len() < heads.len()
                    || kind == InspectKind::Handles
                    || kind == InspectKind::Environment,
                "{kind:?} fits everything"
            );
            for (at, head) in heads.iter().enumerate() {
                if head.drop == 0 {
                    assert!(
                        shown.iter().any(|(kept, _)| *kept == at),
                        "{kind:?} lost {at}"
                    );
                }
            }
            assert!(total(&shown) <= available + 0.01, "{kind:?}");
            // What went is what goes first: nothing dropped has a lower order than
            // anything kept.
            let kept_highest = shown
                .iter()
                .map(|(at, _)| heads[*at].drop)
                .max()
                .unwrap_or(0);
            let dropped_lowest = (0..heads.len())
                .filter(|at| !shown.iter().any(|(kept, _)| kept == at))
                .map(|at| heads[at].drop)
                .min()
                .unwrap_or(u8::MAX);
            assert!(dropped_lowest >= kept_highest, "{kind:?}");
        }
    }

    #[test]
    fn the_columns_that_cannot_go_keep_their_least_width_when_nothing_fits() {
        let shown = widths(&THREAD_COLUMNS, 50.);
        assert!(shown.iter().all(|(at, _)| THREAD_COLUMNS[*at].drop == 0));
        for (at, width) in shown {
            assert!((width - THREAD_COLUMNS[at].min).abs() < 0.001);
        }
        assert!(
            widths(&THREAD_COLUMNS, 0.)
                .iter()
                .all(|(_, width)| *width > 0.)
        );
    }

    #[test]
    fn fixed_columns_grow_to_their_width_before_the_flexible_ones_share_the_rest() {
        let shown = widths(&THREAD_COLUMNS, 2000.);
        for (at, width) in &shown {
            if let Width::Fixed(preferred) = THREAD_COLUMNS[*at].width {
                assert!((width - preferred).abs() < 0.001);
            }
        }
        // Weights 1 and 2: the second takes twice the first's share of the rest.
        let name = shown.iter().find(|(at, _)| *at == 1).unwrap().1;
        let start = shown.iter().find(|(at, _)| *at == 8).unwrap().1;
        assert!(((start - 120.) / (name - 90.) - 2.).abs() < 0.001);
    }

    #[test]
    fn the_thread_tab_shows_the_start_time_whole_at_the_panel_own_width() {
        let room = list_width(1120.);
        let shown = widths(&THREAD_COLUMNS, room);
        assert_eq!(shown.len(), THREAD_COLUMNS.len());
        let by = |at: usize| {
            shown
                .iter()
                .find(|(kept, _)| *kept == at)
                .map(|(_, width)| *width)
                .unwrap()
        };
        assert!(by(7) >= 185., "{}", by(7));
        assert!(by(6) >= 130., "{}", by(6));
    }

    #[test]
    fn the_panel_height_stays_within_its_limits_at_any_window_size() {
        assert_eq!(clamp_inspect_height(0., 800.), INSPECT_MIN_HEIGHT);
        assert_eq!(clamp_inspect_height(10_000., 1200.), 840.);
        assert_eq!(clamp_inspect_height(f32::NAN, 800.), INSPECT_DEFAULT_HEIGHT);
        assert!(clamp_inspect_height(360., 800.) >= INSPECT_MIN_HEIGHT);
        // A very short window never gives the panel less than its least height.
        assert_eq!(clamp_inspect_height(500., 200.), INSPECT_MIN_HEIGHT);
        assert_eq!(list_width(0.), 0.);
    }

    #[test]
    fn every_column_orders_its_tab_without_failing() {
        for kind in TABS {
            let reply = InspectReply {
                pid: 1,
                create_time: 1,
                kind,
                access: Access::Ok,
                partial: false,
                truncated: None,
                elapsed_ms: 0,
                read_at: 0,
                body: match kind {
                    InspectKind::Threads => Body::Threads { rows: Vec::new() },
                    InspectKind::Handles => Body::Handles {
                        total: 0,
                        by_type: Vec::new(),
                        rows: Vec::new(),
                    },
                    InspectKind::Modules => Body::Modules { rows: Vec::new() },
                    InspectKind::Memory => Body::Memory {
                        totals: Default::default(),
                        allocations: Vec::new(),
                    },
                    InspectKind::Environment => Body::Environment { rows: Vec::new() },
                    InspectKind::Connections => Body::Connections {
                        rows: Vec::new(),
                        complete: true,
                    },
                },
            };
            for column in 0..columns(kind).len() + 1 {
                for descending in [false, true] {
                    assert!(
                        order_rows(
                            &reply,
                            "x",
                            column,
                            descending,
                            &HashMap::new(),
                            &HashSet::new()
                        )
                        .is_empty()
                    );
                }
            }
        }
        assert_eq!(tab_index(InspectKind::Threads), 0);
        assert_eq!(tab_index(InspectKind::Memory), 3);
        assert_eq!(tab_index(InspectKind::Environment), 4);
        assert_eq!(tab_index(InspectKind::Connections), 5);
    }

    #[test]
    fn the_environment_tab_shows_masked_values_and_orders_them() {
        let rows = vec![
            EnvRow {
                key: "API_KEY".into(),
                value: "secret-value".into(),
            },
            EnvRow {
                key: "PATH".into(),
                value: r"C:\Windows".into(),
            },
        ];
        let reply = InspectReply {
            pid: 1,
            create_time: 1,
            kind: InspectKind::Environment,
            access: Access::Ok,
            partial: false,
            truncated: None,
            elapsed_ms: 0,
            read_at: 0,
            body: Body::Environment { rows: rows.clone() },
        };
        let hidden = HashSet::new();
        // Ordered by key: API_KEY before PATH.
        assert_eq!(
            order_rows(&reply, "", 0, false, &HashMap::new(), &hidden),
            [0, 1]
        );
        let text = super::list_text(&reply, &[0, 1], &HashMap::new(), &hidden);
        assert!(text.contains(ENV_MASK));
        assert!(!text.contains("secret-value"));
        let mut revealed = HashSet::new();
        revealed.insert("API_KEY".into());
        let text = super::list_text(&reply, &[0, 1], &HashMap::new(), &revealed);
        assert!(text.contains("secret-value"));
        assert_eq!(
            order_env_rows(&rows, "secret", EnvColumn::Key, false, &hidden),
            Vec::<u32>::new()
        );
        assert_eq!(
            order_env_rows(&rows, "secret", EnvColumn::Key, false, &revealed),
            vec![0]
        );
    }

    #[test]
    fn the_connections_tab_shows_endpoints_and_filters_by_port_and_address() {
        let rows = vec![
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
                pid: 7,
            },
            ConnectionRow {
                protocol: "udp".into(),
                ipv6: true,
                direction: "bound".into(),
                state: None,
                local_address: "::".into(),
                local_port: 53,
                remote_address: None,
                remote_port: None,
                service: Some("DNS".into()),
                pid: 7,
            },
        ];
        let reply = InspectReply {
            pid: 7,
            create_time: 1,
            kind: InspectKind::Connections,
            access: Access::Ok,
            partial: false,
            truncated: None,
            elapsed_ms: 0,
            read_at: 0,
            body: Body::Connections {
                rows: rows.clone(),
                complete: true,
            },
        };
        let empty = HashSet::new();
        let local = columns(InspectKind::Connections)
            .iter()
            .position(|column| {
                matches!(
                    column.sort,
                    super::Sort::Connection(ConnectionColumn::LocalAddress)
                )
            })
            .unwrap();
        let port = columns(InspectKind::Connections)
            .iter()
            .position(|column| {
                matches!(
                    column.sort,
                    super::Sort::Connection(ConnectionColumn::LocalPort)
                )
            })
            .unwrap();
        assert_eq!(
            order_rows(&reply, "8080", local, false, &HashMap::new(), &empty),
            [0]
        );
        assert_eq!(
            order_rows(&reply, "port:53", local, false, &HashMap::new(), &empty),
            [1]
        );
        assert_eq!(
            order_rows(&reply, "127.0.0.1", local, false, &HashMap::new(), &empty),
            [0]
        );
        assert_eq!(
            order_rows(&reply, "", port, false, &HashMap::new(), &empty),
            [1, 0]
        );
        assert_eq!(
            connection_cell(&rows[0], ConnectionColumn::LocalAddress),
            "127.0.0.1"
        );
        assert_eq!(
            connection_cell(&rows[0], ConnectionColumn::LocalPort),
            "8080"
        );
        assert_eq!(connection_cell(&rows[1], ConnectionColumn::Service), "DNS");
        assert!(!connection_cell(&rows[0], ConnectionColumn::Protocol).is_empty());
        let text = super::list_text(&reply, &[0], &HashMap::new(), &empty);
        assert!(text.contains("127.0.0.1"));
        assert!(text.contains("8080"));
    }
}
