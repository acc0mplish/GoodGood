//! The process inspection dialog: the threads, handles, modules and memory
//! map of one process, read on demand while the dialog is open.
//!
//! A tab is read by the `inspect_process` command on a thread of its own, and
//! its reply is turned into typed rows, ordered and filtered off the UI thread
//! (`goodgood_core::inspect::model`), so that a process with thousands of
//! threads or handles never holds up a frame. The rows are kept as shared,
//! read-only data and the table draws only the ones in view (`uniform_list`).
//! Nothing is read once the dialog closes: the one timer that re-reads the
//! thread tab ends with it.
use super::*;
use goodgood_core::inspect::model::{
    Allocation, HandleColumn, HandleRow, MemoryColumn, ModuleColumn, ModuleRow, ThreadColumn,
    ThreadRow, ThreadState, WaitKind, access_hex, access_text, cpu_shares, file_name,
    order_allocations, order_handles, order_modules, order_threads, protect_text, wait_kind,
};
use goodgood_core::inspect::{Access, Body, InspectKind, InspectReply};
use std::ops::Range;

/// The dialog's width, and how far it keeps from the window's edges.
pub(super) const DIALOG_WIDTH: f32 = 1120.;
pub(super) const DIALOG_EDGE: f32 = 16.;
/// How often the thread tab is read again while it is shown.
const REFRESH: Duration = Duration::from_secs(2);
/// How long a reading may take before another is allowed to start.
const STALLED: Duration = Duration::from_secs(30);
const ROW_HEIGHT: f32 = 26.;
const HEADER_HEIGHT: f32 = 28.;
/// Space between cells, and a row's padding at both ends.
const CELL_GAP: f32 = 8.;
const ROW_PAD: f32 = 8.;
/// What the dialog's other parts take of its width: the border, the body's
/// padding and the scrollbar's gutter.
const CHROME_WIDTH: f32 = 2. + 48. + scrollbar::SIZE;
/// What the dialog's other parts take of its height, so that the list is
/// given the rest of the window.
const CHROME_HEIGHT: f32 = 340.;
const MIN_LIST_HEIGHT: f32 = 160.;
const MAX_LIST_HEIGHT: f32 = 520.;
/// How many handle types the summary names.
const TYPES_SHOWN: usize = 6;

const TABS: [InspectKind; 4] = [
    InspectKind::Threads,
    InspectKind::Handles,
    InspectKind::Modules,
    InspectKind::Memory,
];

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

fn columns(kind: InspectKind) -> &'static [Column] {
    match kind {
        InspectKind::Threads => &THREAD_COLUMNS,
        InspectKind::Handles => &HANDLE_COLUMNS,
        InspectKind::Modules => &MODULE_COLUMNS,
        InspectKind::Memory => &MEMORY_COLUMNS,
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

/// The room the cells of a list have in a window `viewport` px wide.
fn list_width(viewport: f32) -> f32 {
    let dialog = DIALOG_WIDTH.min(viewport - 2. * DIALOG_EDGE);
    (dialog - CHROME_WIDTH - 2. * ROW_PAD).max(0.)
}

fn list_height(viewport: f32) -> f32 {
    (viewport - CHROME_HEIGHT).clamp(MIN_LIST_HEIGHT, MAX_LIST_HEIGHT)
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

/// The text of the row at `at` in `column`.
fn cell(
    body: &Body,
    at: usize,
    column: &Column,
    shares: &HashMap<u32, f32>,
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
fn list_text(reply: &InspectReply, order: &[u32], shares: &HashMap<u32, f32>) -> String {
    let columns = columns(reply.kind);
    let mut text = columns
        .iter()
        .map(|column| label(column.label))
        .collect::<Vec<_>>()
        .join("\t");
    for &at in order {
        text.push('\n');
        text.push_str(
            &columns
                .iter()
                .map(|column| {
                    crate::frontend::tables::spreadsheet_cell(cell(
                        &reply.body,
                        at as usize,
                        column,
                        shares,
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
    reply: Option<Arc<InspectReply>>,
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
    loading: bool,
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

/// The open dialog's process and its four tabs.
pub(in crate::frontend) struct State {
    pid: u32,
    create_time: i64,
    /// Tells this opening from an earlier one: a reply or a timer of another
    /// is dropped.
    generation: u64,
    tab: InspectKind,
    query: String,
    tabs: [Tab; 4],
}

impl State {
    fn new(pid: u32, create_time: i64, generation: u64) -> Self {
        Self {
            pid,
            create_time,
            generation,
            tab: InspectKind::Threads,
            query: String::new(),
            tabs: [Tab::new(), Tab::new(), Tab::new(), Tab::new()],
        }
    }
}

/// What the dialog shows in place of the table.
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
    /// Makes the state of a dialog for the process in `args`. Called as the dialog
    /// opens, before it is shown.
    pub(super) fn inspect_prepare(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui.inspect_generation += 1;
        let mut state = State::new(
            number(args, "pid") as u32,
            number(args, "createTime") as i64,
            self.ui.inspect_generation,
        );
        // A test may open the dialog on a tab other than the first.
        if let Some(tab) = args["tab"].as_str().and_then(InspectKind::parse) {
            state.tab = tab;
        }
        self.ui.inspect = Some(state);
        self.form("inspectSearch", "", window, cx);
        if let Some(input) = self.forms.get("inspectSearch").cloned() {
            self.ui.input_subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let query = input.read(cx).value().to_string();
                        this.inspect_query(query, window, cx);
                    }
                },
            ));
        }
    }

    /// Reads the tab the dialog opens on and starts the timer that keeps the
    /// thread tab current. Called once the dialog is shown.
    pub(super) fn inspect_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((generation, tab)) = self
            .ui
            .inspect
            .as_ref()
            .map(|state| (state.generation, state.tab))
        else {
            return;
        };
        if let Some(input) = self.forms.get("inspectSearch") {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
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

    /// The timer: reads the thread tab again while it is shown. Ends (false)
    /// with the dialog.
    fn inspect_tick(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let shown = self.modal.as_ref().is_some_and(|m| m.kind == "inspect");
        let Some(state) = self
            .ui
            .inspect
            .as_ref()
            .filter(|state| state.generation == generation)
        else {
            return false;
        };
        if !shown {
            self.ui.inspect = None;
            return false;
        }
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
                let order = order_rows(&reply, &key.0, key.1, key.2, &shares);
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
            .spawn(async move { order_rows(&reply, &key.0, key.1, key.2, &shares) });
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

    fn inspect_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.ui.inspect.as_ref() else {
            return;
        };
        let tab = &state.tabs[tab_index(state.tab)];
        let Some(reply) = tab.reply.as_ref() else {
            return;
        };
        let text = list_text(reply, &tab.order, &tab.shares);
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
            "inspectTab" => {
                if let Some(kind) = value.as_str().and_then(InspectKind::parse) {
                    self.inspect_show(kind, window, cx);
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

    /// What the dialog's closing leaves behind: nothing. The timer notices that the
    /// state is gone and ends, and replies still on their way find no state.
    pub(super) fn inspect_closed(&mut self) {
        self.ui.inspect = None;
    }

    // ---------------------------------------------------------------- view

    pub(super) fn inspect_dialog(
        &mut self,
        dialog: Dialog,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let viewport = window.viewport_size();
        let (list_room, list_tall) = (
            list_width(f32::from(viewport.width)),
            list_height(f32::from(viewport.height)),
        );
        let Some(state) = self.ui.inspect.as_ref() else {
            return dialog
                .child(
                    self.dialog_body(id).child(
                        div()
                            .px(px(24.))
                            .py(px(22.))
                            .child(self.dialog_title(modal.title.clone(), cx)),
                    ),
                )
                .footer(self.measure(id, 1).child(self.inspect_footer(id, None, cx)));
        };
        let kind = state.tab;
        let tab = &state.tabs[tab_index(kind)];
        let reply = tab.reply.clone();
        let order = tab.order.clone();
        let shares = tab.shares.clone();
        let heads = columns(kind);
        let shown = layout(heads, list_room);
        let (sort, descending) = (tab.sort, tab.descending);
        let list = tab.list.clone();
        let query = state.query.clone();
        let content = match (&reply, &tab.failed) {
            (Some(reply), _) if reply.access != Access::Ok => Content::Refused(reply.access),
            (Some(_), _) => Content::Table,
            (None, Some(error)) => Content::Failed(error.clone()),
            (None, None) => Content::Loading,
        };
        let failed = tab.failed.clone().filter(|_| reply.is_some());

        // The tabs, then the search and the buttons: they wrap onto the next
        // line when the window is narrow.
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
        let search = self.forms.get("inspectSearch").map(|input| {
            self.text_field(
                input,
                widgets::input(input).cleanable(true),
                Field::Boxed,
                label("details.inspect.search").into(),
                true,
                window,
                cx,
            )
            .flex_1()
            .min_w(px(180.))
        });
        let refresh = self
            .btn(
                format!("modal-{id}-refresh"),
                label("details.inspect.refresh"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| this.inspect_read(kind, window, cx)));
        let copy = self
            .btn(
                format!("modal-{id}-copy"),
                label("details.inspect.copy"),
                Some("CopyIcon"),
                Tone::Plain,
            )
            .inert(order.is_empty())
            .on_click(cx.listener(|this, _, window, cx| this.inspect_copy(window, cx)));
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(tabs)
            .children(search)
            .child(refresh)
            .child(copy);

        let summary = reply
            .as_ref()
            .filter(|reply| reply.access == Access::Ok)
            .map(|reply| self.inspect_summary(reply, order.len(), !query.trim().is_empty()));
        let mut notes: Vec<AnyElement> = Vec::new();
        if let Some(reply) = reply.as_ref().filter(|r| r.access == Access::Ok) {
            if reply.partial {
                notes.push(self.inspect_note(label("details.inspect.partial")));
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
                .inspect_panel(list_tall, "InfoIcon", label("details.inspect.loading"))
                .child(
                    div()
                        .mt(px(10.))
                        .w(px(180.))
                        .child(self.progress_bar(None, cx)),
                )
                .into_any_element(),
            Content::Failed(error) => self
                .inspect_panel(
                    list_tall,
                    "InfoIcon",
                    tr!("details.inspect.failed", error = error),
                )
                .into_any_element(),
            Content::Refused(access) => self
                .inspect_panel(
                    list_tall,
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
                    reply,
                    order,
                    shares,
                    shown,
                    heads,
                    (sort, descending),
                    list,
                    list_tall,
                    cx,
                ),
                Some(reply) => self
                    .inspect_panel(
                        list_tall,
                        "InfoIcon",
                        label(if row_count(&reply) == 0 {
                            "details.inspect.empty"
                        } else {
                            "details.inspect.noMatch"
                        }),
                    )
                    .into_any_element(),
                None => div().into_any_element(),
            },
        };

        dialog
            .child(
                self.dialog_body(id).child(
                    div()
                        .pt(px(22.))
                        .pl(px(24.))
                        .pr(px(24. + scrollbar::SIZE))
                        .pb(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .line_height(relative(1.4))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_baseline()
                                .gap_x(px(10.))
                                .child(self.dialog_title(modal.title.clone(), cx))
                                .child(
                                    div()
                                        .text_color(p.faint)
                                        .child(tr!("details.inspect.pid", pid = state.pid)),
                                ),
                        )
                        .child(toolbar)
                        .children(summary)
                        .children(notes)
                        .child(body),
                ),
            )
            .footer(self.measure(id, 1).child(self.inspect_footer(
                id,
                reply.as_deref().map(|r| (r, kind)),
                cx,
            )))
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

    /// A message in the place of the table, as tall as the table would be so
    /// that the dialog keeps its size.
    fn inspect_panel(&self, height: f32, glyph: &str, text: String) -> Div {
        let p = self.palette;
        div()
            .h(px(height))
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

    /// The footer: when the list was read, and the close button.
    fn inspect_footer(
        &self,
        id: u64,
        read: Option<(&InspectReply, InspectKind)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let mut hint: Vec<String> = Vec::new();
        if let Some((reply, kind)) = read
            && reply.read_at > 0
        {
            hint.push(tr!(
                "details.inspect.readAt",
                time = pages::date_time(reply.read_at as f64)
            ));
            if kind == InspectKind::Threads && reply.access == Access::Ok {
                hint.push(label("details.inspect.liveHint"));
            }
        }
        self.dialog_footer()
            .line_height(relative(1.4))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::font(12.))
                    .text_color(p.faint)
                    .child(hint.join(" · ")),
            )
            .child(
                self.btn(
                    format!("modal-{id}-close"),
                    label("common.close"),
                    None,
                    Tone::Plain,
                )
                .min_w(px(96.))
                .track_focus(&self.primary_focus(id, cx))
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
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
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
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
        let rows = uniform_list("inspect-rows", count, {
            let list_shown = shown.clone();
            move |range: Range<usize>, _window, cx| {
                let mono = theme::mono_font(cx);
                range
                    .filter_map(|index| {
                        let position = *order.get(index)? as usize;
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
                                    let text =
                                        cell(&reply.body, position, head, &shares, is_rights(head));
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
            .h(px(height))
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
        Column, DIALOG_EDGE, DIALOG_WIDTH, MAX_LIST_HEIGHT, MIN_LIST_HEIGHT, TABS, THREAD_COLUMNS,
        Width, columns, layout, list_height, list_width, order_rows, tab_index,
    };
    use goodgood_core::inspect::{Access, Body, InspectKind, InspectReply};
    use std::collections::HashMap;

    fn widths(columns: &[Column], available: f32) -> Vec<(usize, f32)> {
        layout(columns, available)
    }

    /// The row's width: the cells and the gaps between them.
    fn total(shown: &[(usize, f32)]) -> f32 {
        let gaps = super::CELL_GAP * shown.len().saturating_sub(1) as f32;
        shown.iter().map(|(_, width)| width).sum::<f32>() + gaps
    }

    #[test]
    fn a_wide_window_shows_every_column_and_fills_the_row() {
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
    fn a_narrow_window_drops_columns_by_their_order_and_never_the_ones_that_stay() {
        // The smallest window is 640 px wide.
        let available = list_width(640.);
        for kind in TABS {
            let heads = columns(kind);
            let shown = widths(heads, available);
            // The thread, module and memory tables are the ones too wide for it.
            assert!(
                shown.len() < heads.len() || kind == InspectKind::Handles,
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
    fn the_thread_tab_shows_the_start_time_whole_at_the_dialogs_own_width() {
        // In a window wide enough for the dialog's own width, no column of
        // the thread tab goes, the dates are not cut and the heading that is
        // a sentence is whole.
        let room = list_width(DIALOG_WIDTH + 2. * DIALOG_EDGE);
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
    fn the_list_keeps_its_height_between_the_limits() {
        assert_eq!(list_height(0.), MIN_LIST_HEIGHT);
        assert_eq!(list_height(10_000.), MAX_LIST_HEIGHT);
        assert!(list_height(800.) > MIN_LIST_HEIGHT && list_height(800.) < MAX_LIST_HEIGHT);
        assert!(list_width(10_000.) <= DIALOG_WIDTH);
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
                },
            };
            for column in 0..columns(kind).len() + 1 {
                for descending in [false, true] {
                    assert!(
                        order_rows(&reply, "x", column, descending, &HashMap::new()).is_empty()
                    );
                }
            }
        }
        assert_eq!(tab_index(InspectKind::Threads), 0);
        assert_eq!(tab_index(InspectKind::Memory), 3);
    }
}
