//! Native views share the existing sampling and application services.
mod activity;
mod alerts;
mod appearance;
mod assets;
mod audio;
mod audit;
mod awake;
mod backend;
mod charts;
mod collation;
mod columns;
mod conditions;
mod connection_actions;
mod connection_history;
mod containers;
mod devices;
mod diagnostic_summary;
mod dialogs;
mod editors;
mod editors_ui;
mod flip;
mod gpu_usage;
mod hundred;
mod icon_motion;
mod image_flags;
mod inline;
mod layout;
mod lists;
mod logs;
mod menus;
mod model;
mod monitors;
mod motion;
mod pages;
mod palette;
mod pick_window;
mod pins;
mod plain;
mod portable;
mod ports;
mod prefs;
use goodgood_core::query;
mod process_icons;
mod program_picker;
mod recorder;
mod regions;
mod release_notes;
mod scrollbar;
mod search_help;
mod shift;
mod signatures;
mod snapshot;
mod star;
mod tables;
mod test_control;
mod theme;
mod thresholds;
mod tips;
mod traffic_scope;
mod tray;
mod type_search;
mod users;
mod visibility;
mod wave;
mod welcome;
mod widgets;
use crate::{AppState, Options, native_runtime::Host};
use goodgood_core::tr;
use gpui_kit::base::Button;
use gpui_kit::component::{
    ThemeMode, TitleBar,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use model::{Row, boolean, number, text, values};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use theme::{Palette, icon, label};
/// Minutes hidden before the window gives its memory back; 0 for never.
const RELEASE_HIDDEN_MINUTES: [u64; 4] = [0, 1, 10, 30];
const DEFAULT_RELEASE_HIDDEN_MINUTES: u64 = 10;
const PAGES: [(&str, &str); 13] = [
    ("processes", "ProcessesIcon"),
    ("performance", "PulseIcon"),
    ("services", "ServicesIcon"),
    ("startup", "PowerIcon"),
    ("network", "GlobeIcon"),
    ("devices", "KernelIcon"),
    ("containers", "ContainerIcon"),
    ("audit", "ShieldCheckIcon"),
    ("logs", "NotesIcon"),
    ("history", "HistoryIcon"),
    ("components", "ComponentsIcon"),
    ("settings", "SettingsIcon"),
    ("about", "InfoIcon"),
];
/// The pages Ctrl+1 to Ctrl+9 open, in that order. They are listed on their
/// own, not taken from `PAGES`, so that a page added to the navigation
/// (the optional pages, which have no shortcut) never moves one of them.
const SHORTCUT_PAGES: [&str; 9] = [
    "processes",
    "performance",
    "services",
    "startup",
    "network",
    "history",
    "components",
    "settings",
    "about",
];
/// The preference that shows the Containers page; off until turned on.
const CONTAINERS_PREFERENCE: &str = "containers.page";
/// The pages that can be turned off; the default shows none of them.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct OptionalPages {
    containers: bool,
    audit: bool,
    logs: bool,
    devices: bool,
}
impl OptionalPages {
    /// Whether `page` can be listed and opened.
    fn shows(self, page: &str) -> bool {
        match page {
            "containers" => self.containers,
            "audit" => self.audit,
            "logs" => self.logs,
            "devices" => self.devices,
            _ => true,
        }
    }
}
/// The pages a start can open on (the `startPage` preference): all but
/// Components, Settings, About and the optional pages.
fn start_pages() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    PAGES.iter().filter(|(page, _)| {
        !matches!(*page, "components" | "settings" | "about")
            && OptionalPages::default().shows(page)
    })
}
/// The page to open: an optional page is not one while it is turned off (a
/// saved page, or one given on the command line, may name it).
fn reachable_page(page: String, optional: OptionalPages) -> String {
    if optional.shows(&page) {
        page
    } else {
        PAGES[0].0.into()
    }
}
/// The pages the navigation lists: all, with the optional ones only when they
/// are turned on.
fn navigation_pages(optional: OptionalPages) -> Vec<(&'static str, &'static str)> {
    PAGES
        .iter()
        .copied()
        .filter(|(page, _)| optional.shows(page))
        .collect()
}
/// The page a start opens on: the saved `startPage` when it names one of
/// `start_pages`, the process page otherwise.
fn start_page(saved: &Value) -> &'static str {
    saved
        .as_str()
        .and_then(|saved| start_pages().find(|(page, _)| *page == saved))
        .map_or(PAGES[0].0, |(page, _)| page)
}
/// Only a subsequent return from the tray can override the current page.
/// The first show keeps startup's choice, including an update's saved page.
fn tray_page(mode: &str, saved: &Value, restored: &Value) -> Option<&'static str> {
    (mode == "default"
        && text(restored, "from") == "tray"
        && restored["firstShow"].as_bool() == Some(false))
    .then(|| start_page(saved))
}
#[derive(Clone)]
enum Action {
    Sort(String),
    Page(String),
    /// Open a page with this search text: `Show(page, query)`.
    Show(String, String),
    View(String),
    Select(String),
    /// Select a process row with Ctrl (toggle) or Shift (range).
    MultiSelect(String, bool, bool),
    /// Clears the batch selection of the process list.
    ClearMulti,
    MultiAll,
    Fold(String),
    TreeExpand(String, bool),
    TreeExpandAll(bool),
    /// The details pane's next mode, or the one given.
    Details(Option<DetailsMode>),
    Pause,
    Interval(u64),
    Device(String),
    CpuMode(String),
    Invoke(String, Value),
    Dialog(String, Value),
    /// Starts the window aimer on the process page.
    PickWindow,
    Popup(Vec<MenuItem>),
    Preference(String, Value),
    /// Switches the connections page between sockets and captured traffic.
    NetworkView(String),
    /// Switches the connections list between flat and grouped by app.
    NetworkGrouped(bool),
    /// The connections page tabs, clear-closed and bulk close controls.
    Connections(String),
    /// Switches the containers list between flat and grouped by Compose project.
    ContainerGrouped(bool),
    /// The security audit page's controls.
    Audit(audit::AuditAction),
    /// The devices page's controls.
    Devices(devices::DevicesAction),
    /// The logs page's controls.
    #[allow(dead_code)] // The page view issues this action.
    Logs(logs::LogsAction),
    /// Captured traffic controls: start or stop, clear, CA, selection, copy.
    Traffic(String, Value),
    /// Text to copy and the locale key naming it in the confirmation.
    Copy(String, &'static str),
    CloseOverlay,
    Confirm,
}
/// When the process page shows its details pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetailsMode {
    /// Always, with this computer's parts while no row is selected.
    Open,
    /// While a row is selected: it slides in on a click and out once the
    /// selection is cleared.
    Auto,
    Closed,
}
impl DetailsMode {
    /// The saved choice; earlier versions saved whether the pane was open.
    fn parse(value: &Value) -> Self {
        match value {
            Value::Bool(false) => Self::Closed,
            Value::String(mode) if mode == "auto" => Self::Auto,
            Value::String(mode) if mode == "closed" => Self::Closed,
            _ => Self::Open,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Auto => "auto",
            Self::Closed => "closed",
        }
    }
    /// The button's next choice: always, when selected, never.
    fn next(self) -> Self {
        match self {
            Self::Open => Self::Auto,
            Self::Auto => Self::Closed,
            Self::Closed => Self::Open,
        }
    }
}
#[derive(Clone)]
struct MenuItem {
    label: String,
    action: Action,
    disabled: bool,
    checked: bool,
    icon: Option<&'static str>,
    danger: bool,
    hint: Option<&'static str>,
    /// A quiet figure at the end of the row, such as "4/13".
    detail: Option<String>,
    /// A check that toggles in place: the menu stays open for the next one.
    stay: bool,
    separator: bool,
    children: Vec<MenuItem>,
}
impl MenuItem {
    fn new(label: impl Into<String>, action: Action) -> Self {
        Self {
            label: label.into(),
            action,
            disabled: false,
            checked: false,
            icon: None,
            danger: false,
            hint: None,
            detail: None,
            stay: false,
            separator: false,
            children: Vec::new(),
        }
    }
    fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}
struct Pending {
    command: String,
    cache: Option<String>,
    args: Value,
}
type TablePair = (
    Entity<gpui_kit::component::table::TableState<tables::NativeTable>>,
    Entity<tables::TableFrame>,
);
#[derive(Default)]
struct WorkCounters {
    serialize_us: u64,
    timeline_us: u64,
    rows_us: u64,
    rows_max_us: u64,
    row_builds: u64,
    background_group_us: u64,
    background_list_us: u64,
}
struct Desktop {
    table: Option<Entity<gpui_kit::component::table::TableState<tables::NativeTable>>>,
    table_frame: Option<Entity<tables::TableFrame>>,
    tables: HashMap<String, TablePair>,
    sorts: HashMap<String, (String, bool)>,
    queries: HashMap<String, String>,
    host: Host,
    options: Options,
    fixture_icons: Vec<Option<Arc<[u8]>>>,
    sequence: u64,
    palette: Palette,
    snapshot: Value,
    timeline: model::Timeline,
    sensor_layout: model::SensorLayout,
    sensor_ranges: model::SensorRanges,
    chart_clock: Rc<RefCell<motion::Clock>>,
    chart_entries: RefCell<HashMap<String, charts::ChartEntry>>,
    chart_layer: Option<Entity<charts::ChartLayer>>,
    /// The dim behind dialogs and its layer (over the chart layer).
    scrim: Rc<dialogs::ScrimState>,
    scrim_view: Option<Entity<dialogs::Scrim>>,
    /// Its part behind the caption buttons, in the title row.
    caption_scrim: Option<Entity<dialogs::Scrim>>,
    active_charts: Rc<RefCell<HashSet<String>>>,
    chart_placements: charts::Placements,
    /// How far the entering page is drawn from its place (the chart layer follows).
    page_shift: Rc<Cell<Point<Pixels>>>,
    /// The details pane's drawn motion, for its charts (`details_pane`).
    pane_motion: Rc<RefCell<charts::PaneMotion>>,
    /// Device content and its separately painted plots share this entrance.
    chart_slide: Option<charts::DeviceSlide>,
    /// Whether the charts being built draw their captions inside the frame
    /// (a short performance card).
    chart_captions_inside: Cell<bool>,
    /// The live transforms the charts being built are drawn inside, outermost
    /// first: a view or card in motion moves its charts with it (`shift::live`).
    chart_lives: RefCell<Vec<charts::Live>>,
    /// Animations of live transforms, stepped by the chart layer in every frame.
    live_motions: Rc<shift::LiveMotions>,
    /// The viewport height less the performance card's content height, as
    /// last laid out: the card's height in a viewport of any height.
    perf_card_chrome: Rc<Cell<Option<Pixels>>>,
    chart_tick_queued: bool,
    /// Where the about page left room for the hundred dots (`hundred`).
    hundred_place: Rc<RefCell<hundred::Place>>,
    /// A fixture fed made-up samples (the `sample` test control): its chart
    /// clock runs as in a live session instead of standing still.
    fixture_samples: bool,
    chart_frame: u64,
    grid_bounds: RefCell<HashMap<String, Bounds<Pixels>>>,
    core_grid_size: Rc<Cell<Size<Pixels>>>,
    /// The columns the logical processors' grid was last arranged in.
    core_columns: Cell<usize>,
    settings_scroll: ScrollHandle,
    components_scroll: ScrollHandle,
    about_scroll: ScrollHandle,
    device_scroll: ScrollHandle,
    settings_target: Option<usize>,
    page: String,
    page_epoch: u64,
    /// Where the last page change came from: -1, 0 (start-up) or 1.
    page_direction: f32,
    /// Start of the page's directional slide.
    page_switched: Instant,
    /// The entrance starts with the first frame drawn after a page change.
    page_enter_pending: bool,
    /// Set while a frame of the entering page only measures layout and is
    /// not presented (`hold_entrance`).
    page_unseen: Rc<Cell<bool>>,
    render_count: u64,
    regions: regions::Regions,
    work: WorkCounters,
    frame_trace: Option<gpui_kit::gpui::profiler::FrameTimingCollector>,
    view_trace: Option<gpui_kit::gpui::profiler::journal::ForegroundJournalCollector>,
    snapshot_pending: bool,
    rows_epoch: u64,
    /// New and just-exited processes for the short row tints (`activity`).
    activity: activity::Tracker,
    header_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Hover hints on table cells, and the view that draws them (`tips`).
    tips: tips::Tips,
    tip_layer: Entity<tips::TipLayer>,
    /// The title row's brand, its search box and the row itself.
    toolbar_regions: Rc<RefCell<[Bounds<Pixels>; 3]>>,
    /// The page bar (the tab row on top, the page header beside the side
    /// navigation): its end controls, the bar, and its drag stretch.
    bar_regions: Rc<RefCell<[Bounds<Pixels>; 3]>>,
    /// Set while the page bar looks for a level that fits (another page,
    /// language or text size): frames drawn at a level that does not fit are
    /// measured only, never presented (`track_bar`).
    bar_settling: Rc<Cell<bool>>,
    navigation_regions: Rc<RefCell<[Bounds<Pixels>; PAGES.len() + 1]>>,
    query: String,
    search: Entity<InputState>,
    search_help_focus: bool,
    search_help_closed: bool,
    search_help_selected: Option<usize>,
    /// A composition typed on the process list into the search box (`type_search`).
    composing: Option<type_search::ComposedSearch>,
    focus: FocusHandle,
    subscriptions: Vec<Subscription>,
    prefs: prefs::Prefs,
    /// Interface scale (percent), base font size (px) and interface family,
    /// see `appearance`.
    ui_scale: u32,
    font_size: u32,
    font_family: appearance::FontFamily,
    view: String,
    sort: String,
    descending: bool,
    expanded: HashSet<String>,
    /// Process details whose thread list the user opened (collapsed by default).
    threads_open: RefCell<HashSet<String>>,
    tree_expanded: HashSet<String>,
    /// Tree rows the user folded explicitly, overriding the depth setting.
    tree_folded: HashSet<String>,
    sections: HashSet<String>,
    /// The folded user groups of the process list (`collapsedUsers`).
    user_folds: HashSet<String>,
    rows: Arc<Vec<Row>>,
    /// The process list as the automatic column widths measure it
    /// (`tables::WidthRows`).
    width_rows: Option<tables::WidthRows>,
    /// A build of `width_rows` is under way off the UI thread.
    width_pending: bool,
    /// Full process page height, independent of whether the overview band
    /// exists; `None` until the page area was first laid out.
    process_page_height: Rc<Cell<Option<Pixels>>>,
    list: ListState,
    selected: HashMap<String, String>,
    /// Process rows selected together for batch actions (by row key).
    process_multi: HashSet<String>,
    /// The row a Shift range selection grows from.
    select_anchor: Option<String>,
    data: HashMap<String, Value>,
    /// The connection list as last read, shared with row builds off the UI thread.
    connections: Option<Arc<Value>>,
    /// Reads of the connection list that changed it.
    connections_read: u64,
    /// The owners of the connections in the current snapshot, and how often
    /// they changed.
    owners: Arc<lists::Owners>,
    owners_read: u64,
    /// The sample and list read the owners were last taken from.
    owners_sequence: Option<(u64, u64)>,
    /// The network page's rows as last built, shown or not.
    connection_rows: Option<lists::ConnectionRows>,
    connection_build: u64,
    /// The connections page shows sockets, captured traffic or the API debug tab.
    network_view: String,
    /// The section selected inside the API debug tab (`apiDebugSection`).
    debug_section: String,
    /// The connections list is grouped by owning program instead of flat.
    network_grouped: bool,
    /// Whether the connections page shows active or recently closed rows.
    connection_tab: String,
    /// Recently closed connections derived from the socket snapshots.
    connection_history: connection_history::History,
    /// Owning-program groups folded in the grouped connections view.
    network_collapsed: HashSet<String>,
    /// The containers list is grouped by Compose project instead of flat.
    containers_grouped: bool,
    /// Compose project groups folded in the grouped containers view.
    containers_collapsed: HashSet<String>,
    /// Connection keys seen in the previous read, to spot newly opened ones.
    connection_keys: Option<HashSet<String>>,
    /// Connections first seen recently, until the highlight fades.
    recent_connections: HashMap<String, Instant>,
    /// A timer clearing the recent-connection highlights is running.
    recent_clear_pending: bool,
    /// The capture proxy's state as last read.
    traffic_status: Value,
    /// Captured exchanges, newest first, as last read.
    traffic_rows: Arc<Vec<Value>>,
    /// The history revision `traffic_rows` was read at.
    traffic_revision: u64,
    traffic_selected: Option<u64>,
    /// The flow an AI read audit entry asked to show, with its capture time
    /// when the audit recorded one, so a reused id can be told apart.
    traffic_focus: Option<(u64, Option<u64>)>,
    traffic_detail: Option<Value>,
    traffic_detail_id: Option<u64>,
    traffic_detail_loading: bool,
    /// The first request chosen for a side-by-side comparison.
    traffic_compare: Option<u64>,
    /// The comparison shown in the details area while set.
    traffic_diff: Option<Value>,
    /// A replay or HAR import is in flight.
    traffic_replaying: bool,
    /// A start, stop, clear or CA install is in flight.
    traffic_busy: bool,
    traffic_error: Option<String>,
    /// The connect guidance above the traffic list is shown.
    traffic_guide: bool,
    /// Width of the exchange details pane (`trafficDetailWidth`).
    traffic_detail_width: f32,
    /// The detail tab shown for the selected exchange.
    traffic_tab: String,
    /// JSON bodies are shown indented.
    traffic_pretty: bool,
    /// Empty for every method, otherwise the selected method filter.
    traffic_method: String,
    /// Empty for every flow kind, otherwise `api`, `sse`, `ws`, `error`,
    /// `matched`, `static`, `document` or `other`.
    traffic_kind: String,
    /// Empty for every status class, otherwise `2xx`, `3xx`, `4xx`, `5xx` or `err`.
    traffic_status_class: String,
    /// WebSocket frame list direction filter: empty, `sent` or `received`.
    traffic_ws_direction: String,
    /// Oldest absolute frame ordinal kept visible in the frame list.
    traffic_ws_anchor: Option<u64>,
    /// The capture settings editor under the traffic strip is open.
    traffic_capture_open: bool,
    /// Pending clear-on-start choice in the capture settings editor.
    traffic_clear_on_start_draft: bool,
    /// Latest traffic diagnosis document: findings, host health and coverage.
    traffic_diagnosis: Value,
    /// The diagnosis panel is expanded.
    traffic_diagnosis_open: bool,
    /// Findings from known services are expanded inside the diagnosis panel.
    traffic_known_open: bool,
    /// The latest baseline comparison report.
    traffic_baseline: Option<Value>,
    /// The user rules editor is open.
    traffic_rules_open: bool,
    /// Errors for rules the diagnosis skipped.
    traffic_rules_errors: Vec<Value>,
    /// A message from saving rules.
    traffic_rules_error: Option<String>,
    /// The baseline limits editor is open.
    traffic_limits_open: bool,
    /// The capture scope and TLS bypass editor is open.
    traffic_scope_open: bool,
    /// The scope mode chosen in the editor (`all` or `targeted`).
    traffic_scope_mode: String,
    /// API debugging controls: breakpoints, rewrite rules and request compose.
    traffic_debug: pages::traffic::TrafficDebugUi,
    /// Requests are grouped by domain with a waterfall bar when true.
    traffic_grouped: bool,
    /// Domain groups hidden from the tree.
    traffic_collapsed: HashSet<String>,
    traffic_scroll: UniformListScrollHandle,
    traffic_detail_scroll: ScrollHandle,
    traffic_request_scroll: ScrollHandle,
    traffic_response_scroll: ScrollHandle,
    /// What the build in progress, if any, is built from.
    connection_building: Option<lists::ConnectionInputs>,
    /// A desktop render (and connection rows) waiting for the end of a
    /// list page's entrance (`after_entrance`).
    entrance_queued: bool,
    pending: HashMap<u64, Pending>,
    next_request: u64,
    nav_top: bool,
    nav_expanded: bool,
    /// The side navigation's expanded width (`navWidth`), set by dragging its edge.
    nav_width: f32,
    details_mode: DetailsMode,
    details_width: f32,
    /// The docked inspection panel's height (`inspectHeight`).
    inspect_height: f32,
    /// The processes playing audio, polled while the process page is shown.
    audio: audio::AudioState,
    /// The details pane's on-demand file hash: which process key is being
    /// hashed, and the results by process key (memory only).
    file_hash_busy: Option<String>,
    file_hash: HashMap<String, Value>,
    perf_sidebar_width: f32,
    device: String,
    cpu_mode: String,
    cpu_page: String,
    disk_page: String,
    /// The disk whose details page is open (PhysicalDrive number and
    /// `page_epoch`) and when it was opened: each opening reads once.
    disk_details_open: Option<(u64, u64, Instant)>,
    interval: u64,
    paused: bool,
    control_paused: bool,
    pointer_in_table: bool,
    held_order: bool,
    horizontal: f32,
    drag: Option<(String, Point<Pixels>, f32)>,
    popup: Option<menus::Popup>,
    /// The menu that just closed, fading out (`menus::Popup`).
    popup_leaving: Option<(menus::Popup, Instant)>,
    /// The control whose menu a press on it closed, and when (`menu_just_shut`).
    menu_shut: Option<(String, Instant)>,
    modal: Option<dialogs::Modal>,
    ui: widgets::UiState,
    last_poll: Instant,
    last_privilege: Instant,
    /// Since when the window has been hidden or minimized, and whether its
    /// memory was given back since (`memory.releaseHidden`).
    hidden_since: Option<(Instant, bool)>,
    last_select: Option<(String, Instant)>,
    /// The lists' column filters in force, by preference (`tables::ColumnFilter`).
    filters: HashMap<&'static str, String>,
    forms: HashMap<String, Entity<InputState>>,
    first_frame: bool,
    /// When the first snapshot was drawn; the other lists are read soon after.
    first_frame_at: Option<Instant>,
    prefetched: bool,
    welcome_checked: bool,
    history_range: String,
    history_metric: String,
    history_cursor: Option<i64>,
    /// A zoomed time window `(from, to)` in Unix ms, and the range window it
    /// was zoomed out of (so zooming out stops at the range).
    history_zoom: Option<(i64, i64)>,
    history_zoom_base: Option<(i64, i64)>,
    /// A brush selection being dragged on the history plot: raw start and
    /// current times.
    history_brush: Option<(f64, f64)>,
    /// A chosen history interval whose statistics and threshold exceedances
    /// are shown until cleared.
    history_selection: Option<(i64, i64)>,
    /// The history plot's bounds, as last laid out.
    history_plot_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// An export's save dialogs or writing are in progress.
    history_exporting: bool,
    history_hover: Option<i64>,
    settings_section: String,
    /// The security audit page's view, filters and errors (`audit`).
    audit: audit::AuditState,
    /// The devices page's grouped list, filters and read state (`devices`).
    devices: devices::DeviceState,
    /// The logs page's view, filters and errors (`logs`).
    logs: logs::LogsState,
    /// The tray's open flyouts (`tray`).
    tray: tray::Flyouts,
    /// The command palette's selected result (`palette`).
    palette_selected: usize,
    /// The system state snapshot baseline and comparison (`snapshot`).
    snapshots: snapshot::Snapshots,
    /// The manual keep-awake timer (`awake`).
    awake: awake::Awake,
    /// Sustained resource threshold alerts and their session history (`alerts`).
    alerts: alerts::State,
    /// The desktop monitor's window (`monitors`).
    monitors: monitors::Monitors,
    /// Whether background signature checks were last enabled.
    signature_checks_on: bool,
    /// Whether snapshots were last asked for listening ports.
    listening_ports_on: bool,
    /// The window aimer is running and its result has not arrived.
    picker_pending: bool,
}
impl Desktop {
    /// Whether the update dot shows in the navigation and settings rail: an
    /// update is pending and its version was not skipped.
    pub(in crate::frontend) fn update_dot_visible(&self) -> bool {
        self.data.get("updates").is_some_and(|status| {
            crate::updater::update_dot(
                text(status, "state"),
                status["version"].as_str(),
                &self.prefs.get::<String>("updateDismissed", String::new()),
            )
        })
    }

    fn process_image(&self, id: u32) -> Option<Arc<Image>> {
        self.ui.icons.borrow_mut().get(id)
    }

    fn icon_png(&self, id: u32) -> Option<Arc<[u8]>> {
        if self.options.fixture.is_some() {
            return self.fixture_icons.get(id as usize)?.clone();
        }
        self.host.state::<AppState>().meta.icon_png(id)
    }

    fn new(
        host: Host,
        options: Options,
        mut prefs: prefs::Prefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        theme::set_disk_unit(&prefs.get::<String>("diskUnit", "auto".into()));
        // The rights may be another account's, whose settings do not show it.
        match options.next {
            Some(crate::admin::Continue::Check | crate::admin::Continue::Capture) => {
                prefs.set(audit::AUDIT_PREFERENCE, true);
            }
            Some(crate::admin::Continue::Logs(_)) => prefs.set(logs::LOGS_PREFERENCE, true),
            None => {}
        }
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::shell::set_update_dismissed(
            &host,
            &prefs.get::<String>("updateDismissed", String::new()),
        );
        let settings =
            crate::dispatch::invoke(&host, "get_settings", json!({})).unwrap_or(Value::Null);
        let info = crate::dispatch::invoke(&host, "app_info", json!({})).unwrap_or(Value::Null);
        let palette = Palette::current(cx);
        let saved_sort: Value = prefs.get("sort", json!({"key":"cpu","desc":true}));
        let tips = tips::Tips::default();
        let tip_layer = cx.new(|cx| tips::TipLayer::new(tips.clone(), cx));
        let mut this = Self {
            host: host.clone(),
            options: options.clone(),
            sequence: 0,
            fixture_icons: Vec::new(),
            palette,
            snapshot: Value::Null,
            timeline: model::Timeline::new(),
            sensor_layout: model::SensorLayout::default(),
            sensor_ranges: model::SensorRanges::default(),
            chart_clock: Rc::new(RefCell::new(motion::Clock::new(motion::Mode::Off))),
            chart_entries: RefCell::new(HashMap::new()),
            chart_layer: None,
            scrim: Rc::new(dialogs::ScrimState::default()),
            scrim_view: None,
            caption_scrim: None,
            active_charts: Rc::new(RefCell::new(HashSet::new())),
            chart_placements: Rc::new(RefCell::new(HashMap::new())),
            page_shift: Rc::new(Cell::new(Point::default())),
            pane_motion: Rc::default(),
            chart_slide: None,
            chart_captions_inside: Cell::new(false),
            chart_lives: RefCell::new(Vec::new()),
            live_motions: Rc::default(),
            perf_card_chrome: Rc::new(Cell::new(None)),
            chart_tick_queued: false,
            hundred_place: Rc::default(),
            fixture_samples: false,
            chart_frame: 0,
            grid_bounds: RefCell::new(HashMap::new()),
            core_grid_size: Rc::new(Cell::new(size(px(0.), px(0.)))),
            core_columns: Cell::new(0),
            settings_scroll: ScrollHandle::new(),
            components_scroll: ScrollHandle::new(),
            about_scroll: ScrollHandle::new(),
            device_scroll: ScrollHandle::new(),
            settings_target: None,
            // A start opens the chosen page, wherever the last run ended; an
            // update's relaunch returns to the page it left (`page`, kept
            // as pages change). Later tray restores follow `trayPage`.
            page: reachable_page(
                match options.next {
                    Some(crate::admin::Continue::Check | crate::admin::Continue::Capture) => {
                        "audit".into()
                    }
                    Some(crate::admin::Continue::Logs(_)) => "logs".into(),
                    None if !options.page.is_empty() => options.page.clone(),
                    None if boolean(&info, "updated") => prefs.get("page", PAGES[0].0.into()),
                    None => start_page(&prefs.get("startPage", Value::Null)).into(),
                },
                OptionalPages {
                    containers: prefs.get(CONTAINERS_PREFERENCE, false),
                    audit: prefs.get(audit::AUDIT_PREFERENCE, true),
                    logs: prefs.get(logs::LOGS_PREFERENCE, true),
                    devices: prefs.get(devices::DEVICES_PREFERENCE, true),
                },
            ),
            page_epoch: 0,
            page_direction: 0.,
            page_switched: Instant::now(),
            page_enter_pending: false,
            page_unseen: Rc::new(Cell::new(false)),
            render_count: 0,
            regions: regions::Regions::default(),
            work: WorkCounters::default(),
            frame_trace: None,
            view_trace: None,
            snapshot_pending: false,
            rows_epoch: 0,
            activity: activity::Tracker::default(),
            header_bounds: Rc::new(RefCell::new(HashMap::new())),
            tips,
            tip_layer,
            toolbar_regions: Rc::new(RefCell::new([Bounds::default(); 3])),
            bar_regions: Rc::new(RefCell::new([Bounds::default(); 3])),
            bar_settling: Rc::new(Cell::new(true)),
            navigation_regions: Rc::new(RefCell::new([Bounds::default(); PAGES.len() + 1])),
            query: String::new(),
            search: search.clone(),
            search_help_focus: false,
            search_help_closed: false,
            search_help_selected: None,
            composing: None,
            focus: cx.focus_handle(),
            subscriptions: Vec::new(),
            view: prefs.get("view", "apps".into()),
            sort: saved_sort["key"].as_str().unwrap_or("cpu").into(),
            descending: saved_sort["desc"].as_bool().unwrap_or(true),
            expanded: HashSet::new(),
            threads_open: RefCell::new(HashSet::new()),
            tree_expanded: HashSet::new(),
            tree_folded: HashSet::new(),
            sections: prefs
                .get::<Vec<String>>("collapsedSections", vec![])
                .into_iter()
                .collect(),
            user_folds: prefs
                .get::<Vec<String>>(model::USER_FOLDS, vec![])
                .into_iter()
                .collect(),
            rows: Arc::new(vec![]),
            width_rows: None,
            width_pending: false,
            process_page_height: Rc::new(Cell::new(None)),
            table: None,
            table_frame: None,
            tables: HashMap::new(),
            sorts: HashMap::new(),
            queries: HashMap::new(),
            list: ListState::new(0, ListAlignment::Top, px(360.)),
            selected: HashMap::new(),
            process_multi: HashSet::new(),
            select_anchor: None,
            data: HashMap::from([("settings".into(), settings), ("info".into(), info)]),
            connections: None,
            connections_read: 0,
            owners: Arc::default(),
            owners_read: 0,
            owners_sequence: None,
            connection_rows: None,
            connection_build: 0,
            connection_building: None,
            network_view: pages::debug::normalize_network_view(
                &prefs.get::<String>("networkView", "connections".into()),
            )
            .into(),
            debug_section: pages::debug::normalize_debug_section(
                &prefs.get::<String>("apiDebugSection", "environment".into()),
            )
            .into(),
            network_grouped: prefs.get("networkGrouped", false),
            connection_tab: "active".into(),
            connection_history: connection_history::History::default(),
            network_collapsed: HashSet::new(),
            containers_grouped: prefs.get("containers.grouped", false),
            containers_collapsed: HashSet::new(),
            connection_keys: None,
            recent_connections: HashMap::new(),
            recent_clear_pending: false,
            traffic_status: Value::Null,
            traffic_rows: Arc::new(Vec::new()),
            traffic_revision: 0,
            traffic_selected: None,
            traffic_focus: None,
            traffic_detail: None,
            traffic_detail_id: None,
            traffic_detail_loading: false,
            traffic_compare: None,
            traffic_diff: None,
            traffic_replaying: false,
            traffic_busy: false,
            traffic_error: None,
            traffic_guide: prefs.get("trafficGuide", true),
            traffic_detail_width: prefs.get("trafficDetailWidth", 400.0),
            traffic_tab: "request".into(),
            traffic_pretty: true,
            traffic_method: String::new(),
            traffic_kind: String::new(),
            traffic_status_class: String::new(),
            traffic_ws_direction: String::new(),
            traffic_ws_anchor: None,
            traffic_capture_open: false,
            traffic_clear_on_start_draft: false,
            traffic_diagnosis: Value::Null,
            traffic_diagnosis_open: prefs.get("trafficDiagnosis", true),
            traffic_known_open: false,
            traffic_baseline: None,
            traffic_rules_open: false,
            traffic_rules_errors: Vec::new(),
            traffic_rules_error: None,
            traffic_limits_open: false,
            traffic_scope_open: false,
            traffic_scope_mode: "all".into(),
            traffic_debug: Default::default(),
            traffic_grouped: prefs.get("trafficGrouped", true),
            traffic_collapsed: HashSet::new(),
            traffic_scroll: UniformListScrollHandle::new(),
            traffic_detail_scroll: ScrollHandle::new(),
            traffic_request_scroll: ScrollHandle::new(),
            traffic_response_scroll: ScrollHandle::new(),
            entrance_queued: false,
            pending: HashMap::new(),
            next_request: 0,
            nav_top: prefs.get::<String>("navPosition", "top".into()) == "top",
            nav_expanded: prefs.get("navExpanded", false),
            nav_width: Desktop::clamp_nav_width(prefs.get("navWidth", layout::NAV_WIDTH)),
            details_mode: DetailsMode::parse(&prefs.get("detailsPanel", Value::Bool(true))),
            details_width: prefs
                .get("detailsWidth", f32::from(theme::dimension("detailsWidth")))
                .clamp(Self::DETAILS_MIN_WIDTH, Self::DETAILS_MAX_WIDTH),
            inspect_height: prefs.get("inspectHeight", dialogs::inspect::INSPECT_DEFAULT_HEIGHT),
            audio: audio::AudioState::default(),
            file_hash_busy: None,
            file_hash: HashMap::new(),
            perf_sidebar_width: prefs.get(
                "perfSideWidth",
                f32::from(theme::dimension("deviceRailWidth")),
            ),
            device: prefs.get("perfDevice", "cpu".into()),
            cpu_mode: prefs.get("cpuMode", "overall".into()),
            cpu_page: prefs.get("cpuPage", "overview".into()),
            disk_page: prefs.get("diskPage", "overview".into()),
            disk_details_open: None,
            interval: prefs.get("interval", 1000),
            paused: false,
            control_paused: false,
            pointer_in_table: false,
            held_order: false,
            horizontal: 0.,
            drag: None,
            popup: None,
            popup_leaving: None,
            menu_shut: None,
            modal: None,
            ui: widgets::UiState::default(),
            last_poll: Instant::now() - Duration::from_secs(10),
            last_privilege: Instant::now() - Duration::from_secs(60),
            hidden_since: None,
            last_select: None,
            filters: tables::saved_filters(&prefs),
            forms: HashMap::new(),
            first_frame: false,
            first_frame_at: None,
            prefetched: false,
            welcome_checked: false,
            history_range: "1h".into(),
            history_metric: "cpu".into(),
            history_cursor: None,
            history_zoom: None,
            history_zoom_base: None,
            history_brush: None,
            history_selection: None,
            history_plot_bounds: Rc::new(Cell::new(Bounds::default())),
            history_exporting: false,
            history_hover: None,
            settings_section: "language".into(),
            audit: audit::AuditState::default(),
            devices: devices::DeviceState::default(),
            logs: logs::LogsState::default(),
            tray: tray::Flyouts::default(),
            palette_selected: 0,
            snapshots: snapshot::Snapshots::default(),
            awake: awake::Awake::default(),
            alerts: alerts::State::default(),
            monitors: monitors::Monitors::default(),
            signature_checks_on: false,
            listening_ports_on: false,
            picker_pending: false,
            ui_scale: appearance::SCALE.load(&prefs),
            font_size: appearance::FONT_SIZE.load(&prefs),
            font_family: appearance::FontFamily::load(&prefs),
            prefs,
        };
        // A list page opens in its saved order, before the first rows are built.
        if this.page != "processes" {
            (this.sort, this.descending) = tables::saved_sort(&this.page, &this.prefs);
        }
        let saved_presets = this.prefs.get::<Value>("logPresets", Value::Null);
        this.logs.presets = logs::model::parse_presets(&saved_presets);
        this.subscriptions.push(
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.query = this.search.read(cx).value().to_string();
                    this.process_multi.clear();
                    // The overview has no list to search: the items view does.
                    if this.page == "audit" {
                        let query = this.query.clone();
                        this.audit.search_changed(&query);
                    }
                    if this.page == "logs" {
                        this.logs.conditions.query = this.query.clone();
                        this.logs.help_closed = false;
                        this.logs.help_selected = None;
                        if this.logs.text_open && this.logs.text.path.is_some() {
                            this.text_matches_start(cx);
                        }
                        this.logs_recompute(cx);
                    }
                    this.rebuild_rows(false, cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.focus.focus(window, cx);
                }
                _ => {}
            }),
        );
        // Marked text changes notify without an event.
        this.subscriptions
            .push(cx.observe_in(&search, window, |this, _, window, cx| {
                this.composition_settled(window, cx)
            }));
        this.watch_menu_window(window, cx);
        let saved_port = this.prefs.get::<Value>("trafficPort", Value::Null);
        let port = goodgood_app::traffic::port_from_value(&saved_port)
            .unwrap_or(goodgood_app::traffic::DEFAULT_PORT);
        let port_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(port.to_string(), window, cx);
            state
        });
        this.forms.insert("trafficPort".into(), port_input);
        if let Some(path) = &options.fixture {
            match std::fs::read(path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                Some(fixture) => {
                    use base64::{Engine as _, engine::general_purpose::STANDARD};
                    this.fixture_icons = values(&fixture["icons"])
                        .iter()
                        .map(|value| Some(STANDARD.decode(value.as_str()?).ok()?.into()))
                        .collect();
                    if let Some(data) = fixture.as_object() {
                        for (key, value) in data {
                            this.data.insert(key.clone(), value.clone());
                        }
                    }
                    this.take_connections();
                    for snapshot in values(&fixture["snapshots"]) {
                        this.accept_snapshot(snapshot.clone(), window, cx);
                    }
                    if let Some(snapshot) = fixture.get("snapshot") {
                        this.accept_snapshot(snapshot.clone(), window, cx);
                    }
                    if let Some(audio) = this.data.remove("audioSessions") {
                        this.audio_arrived(Ok(audio), cx);
                    }
                }
                None => log::warn!("fixture unavailable"),
            }
        }
        this.request(
            "set_interval",
            json!({"ms":this.interval}),
            None,
            window,
            cx,
        );
        // Whether an administrator start fell back to standard permissions.
        this.request(
            "administrator_status",
            json!({}),
            Some("administrator"),
            window,
            cx,
        );
        if let Some(outcomes) = this.prefs.outcomes() {
            cx.spawn_in(window, async move |this, cx| {
                while let Ok(saved) = outcomes.recv().await {
                    if this
                        .update_in(cx, |this, window, cx| {
                            this.preferences_written(saved, window, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let receiver = host.notifications();
        cx.spawn_in(window, async move |this, cx| {
            while receiver.recv().await.is_ok() {
                if this
                    .update_in(cx, |this, window, cx| this.notifications(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(250)).await;
                if this
                    .update_in(cx, |this, window, cx| {
                        if this.host.exit_code().is_some() {
                            cx.quit();
                            return;
                        }
                        this.tick_ui(window, cx);
                        let visible = this.host.get_window("main").is_some_and(|w| {
                            w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false)
                        });
                        if visible {
                            this.hidden_since = None;
                            if this.last_poll.elapsed() >= this.poll_interval() {
                                this.last_poll = Instant::now();
                                this.poll_page(window, cx);
                            }
                            this.prefetch(window, cx);
                            // The privilege badge follows the service: it may start after GoodGood.
                            if this.last_privilege.elapsed() >= Duration::from_secs(30)
                                && !boolean(&this.data["info"], "elevated")
                            {
                                this.last_privilege = Instant::now();
                                this.request(
                                    "privileged_service_status",
                                    json!({}),
                                    Some("privilege"),
                                    window,
                                    cx,
                                );
                            }
                        } else {
                            this.release_hidden_memory(window, cx);
                        }
                        this.devices_tick(visible, window, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        if options.test || options.control_stdin {
            let host = host.clone();
            let test = options.test;
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    if let Ok(value) = serde_json::from_str::<Value>(&line) {
                        if value["exit"].as_bool() == Some(true) {
                            host.exit(0);
                        } else if test {
                            let _ = host.emit("test-control", value);
                        }
                    }
                }
            });
        }
        this.sync_signature_checks();
        this.sync_ai_action_switches();
        this.poll_page(window, cx);
        if this.page == "devices" {
            this.devices_open(window, cx);
        }
        if let Some(path) = options.find_lockers.clone() {
            this.open_dialog("filelock", json!({"paths":[path]}), window, cx);
        }
        this.apply_motion(cx);
        this
    }
}
pub fn run(host: Host, options: Options) -> anyhow::Result<()> {
    let open_error: Arc<std::sync::Mutex<Option<anyhow::Error>>> =
        Arc::new(std::sync::Mutex::new(None));
    let run_open_error = open_error.clone();
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // GPUI Base takes the layout direction from the system's preferred
            // language: on an Arabic or Hebrew system the components laid out
            // with logical sides (table rows, menus) would mirror while the rest
            // stays left to right. GoodGood follows its own language setting, and
            // all of its languages read left to right.
            gpui_kit::base::LayoutDirection::Ltr.set_global(cx);
            theme::install_surface(cx);
            let manifest = goodgood_app::config::manifest();
            let minimum = size(
                px(manifest["window"]["minWidth"]
                    .as_f64()
                    .expect("minimum width") as f32),
                px(manifest["window"]["minHeight"]
                    .as_f64()
                    .expect("minimum height") as f32),
            );
            // Keep the minimum within the work area on small or high-DPI displays.
            let minimum = cx.primary_display().map_or(minimum, |display| {
                minimum.min(&display.visible_bounds().size)
            });
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    size(px(options.width), px(options.height)),
                    cx,
                )),
                focus: !options.hidden && !options.test,
                show: !options.hidden,
                app_id: Some(options.identifier.clone()),
                window_min_size: Some(minimum),
                inactive_frame_interval: None,
                window_background: if crate::platform::supports_backdrop() {
                    WindowBackgroundAppearance::MicaBackdrop
                } else {
                    WindowBackgroundAppearance::Opaque
                },
                ..TitleBar::window_options()
            };
            let owner = host.clone();
            if let Err(error) = gpui_kit::open_window(opts, cx, move |window, cx| {
                window.set_window_title(&goodgood_app::config::app_title());
                let mut prefs = prefs::Prefs::load(
                    host.path()
                        .app_config_dir()
                        .expect("application config")
                        .join("preferences.json"),
                );
                prefs.initialize_window_motion();
                // The saved switch opens the AI access pipe as the app starts;
                // the app is up then, so an update relaunch is over before the
                // bridge stops seeing the update marker.
                crate::automation::apply(&host, prefs.get("aiAccess", false));
                crate::updater::clear_update_marker(&host);
                // Before the theme and the first layout: the chosen bundled
                // font, text sizes and the viewport depend on them.
                appearance::apply_font_family(appearance::FontFamily::load(&prefs), cx);
                appearance::apply_font_size(appearance::FONT_SIZE.load(&prefs));
                appearance::apply_scale(appearance::SCALE.load(&prefs), window, cx);
                let saved = host.state::<crate::settings::SettingsStore>().get();
                theme::apply(
                    if crate::platform::is_dark(saved.theme) {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    },
                    window,
                    cx,
                );
                scrollbar::style_library(crate::platform::is_dark(saved.theme), cx);
                let view =
                    cx.new(|cx| Desktop::new(host.clone(), options.clone(), prefs, window, cx));
                // Apply platform integration after the component root is constructed.
                window.defer(cx, move |window, cx| {
                    crate::platform::attach_window(&host, &options, window, cx);
                });
                let placements = view.read(cx).chart_placements.clone();
                let clock = view.read(cx).chart_clock.clone();
                let active = view.read(cx).active_charts.clone();
                let shift = view.read(cx).page_shift.clone();
                let pane = view.read(cx).pane_motion.clone();
                let motions = view.read(cx).live_motions.clone();
                let charts = cx.new(|_| {
                    charts::ChartLayer::new(placements, clock, active, shift, pane, motions)
                });
                view.update(cx, |desktop, _| desktop.chart_layer = Some(charts.clone()));
                let place = view.read(cx).hundred_place.clone();
                let shift = view.read(cx).page_shift.clone();
                let owner = view.downgrade();
                let hundred = cx.new(|_| hundred::HundredLayer::new(owner, place, shift));
                let state = view.read(cx).scrim.clone();
                let scrim = cx.new(|_| dialogs::Scrim {
                    state,
                    captions: false,
                });
                view.update(cx, |desktop, _| desktop.scrim_view = Some(scrim.clone()));
                cx.new(|_| DesktopRoot {
                    desktop: view,
                    charts,
                    hundred,
                    scrim,
                })
            }) {
                goodgood_core::diagnostics::warn(
                    "native window creation",
                    goodgood_core::diagnostics::error_chain(error.as_ref()),
                );
                *run_open_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
                owner.exit(1);
                cx.quit();
                return;
            }
            cx.on_app_quit(move |_| {
                owner.exit(0);
                // Release the device notification without blocking the quit path.
                crate::commands::devices::stop_watch();
                crate::commands::devices::stop_dropout_watcher_async();
                // Stop a memory dump and briefly wait for its partial file to be
                // removed before the process ends.
                crate::commands::shutdown_dump(owner.state::<crate::AppState>());
                crate::automation::shutdown();
                // Windows session end (log off, shutdown, Restart Manager) runs
                // these handlers synchronously before the message loop exits.
                crate::release_power_rules();
                crate::window_state::flush();
                // Preferences are written in the background: finish before exit.
                prefs::flush(Duration::from_secs(2));
                // At the end of the Windows session the process may end before
                // the platform closes its windows. A network session left then
                // has a name no later logon looks for.
                crate::stop_network_session();
                async {}
            })
            .detach();
        });
    if let Some(error) = open_error.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return Err(error.context("create native window"));
    }
    Ok(())
}
/// Writes the interface preferences still queued (they are saved in the
/// background), for exits that skip the application quit handlers.
pub(crate) fn flush_preferences() {
    prefs::flush(Duration::from_secs(2));
}
/// Opt-in record of UI-thread work outside drawing, for the frame trace
/// (`GOODGOOD_GPUI_FRAME_TRACE`): what ran and for how long, on the probe's clock.
fn trace_work(event: &str, detail: Option<&str>, started: Instant) {
    use gpui_kit::gpui::profiler;
    if profiler::phase_trace_enabled() {
        let us = started.elapsed().as_micros();
        if us >= 300 {
            println!(
                "{}",
                json!({"event":"ui-work-slice","what":event,"detail":detail,"us":us,"atQpc":profiler::trace_clock_100ns()})
            );
        }
    }
}
struct DesktopRoot {
    desktop: Entity<Desktop>,
    charts: Entity<charts::ChartLayer>,
    hundred: Entity<hundred::HundredLayer>,
    scrim: Entity<dialogs::Scrim>,
}

impl Render for DesktopRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(
                self.desktop
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
            .child(self.charts.clone())
            .child(self.hundred.clone())
            .child(self.scrim.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DetailsMode, OptionalPages, PAGES, SHORTCUT_PAGES, navigation_pages, reachable_page,
        start_page, start_pages, tray_page,
    };
    use serde_json::{Value, json};

    #[test]
    fn the_details_mode_keeps_an_earlier_choice_and_cycles_through_three() {
        // Earlier versions saved whether the pane was open.
        assert_eq!(DetailsMode::parse(&json!(true)), DetailsMode::Open);
        assert_eq!(DetailsMode::parse(&json!(false)), DetailsMode::Closed);
        assert_eq!(DetailsMode::parse(&Value::Null), DetailsMode::Open);
        for mode in [DetailsMode::Open, DetailsMode::Auto, DetailsMode::Closed] {
            assert_eq!(DetailsMode::parse(&json!(mode.key())), mode);
        }
        assert_eq!(DetailsMode::Open.next(), DetailsMode::Auto);
        assert_eq!(DetailsMode::Auto.next(), DetailsMode::Closed);
        assert_eq!(DetailsMode::Closed.next(), DetailsMode::Open);
    }

    #[test]
    fn a_start_opens_a_saved_page_other_than_settings() {
        // Every page can be chosen except Components, Settings and About.
        let choices = start_pages().map(|(page, _)| *page).collect::<Vec<_>>();
        assert_eq!(
            choices,
            [
                "processes",
                "performance",
                "services",
                "startup",
                "network",
                "history"
            ]
        );
        for page in &choices {
            assert_eq!(start_page(&json!(page)), *page);
        }
        // Anything else opens the process page.
        assert_eq!(PAGES[0].0, "processes");
        for saved in [
            Value::Null,
            json!("settings"),
            json!("components"),
            json!("Performance"),
            json!(""),
            json!(2),
            json!({"page": "history"}),
        ] {
            assert_eq!(start_page(&saved), "processes", "{saved}");
        }
    }

    #[test]
    fn control_digits_keep_their_pages_whatever_the_navigation_lists() {
        // Ctrl+1 to Ctrl+9 name pages, not positions in the navigation: the
        // optional pages between Connections and History must not shift
        // History, Components, Settings or About.
        assert_eq!(
            SHORTCUT_PAGES,
            [
                "processes",
                "performance",
                "services",
                "startup",
                "network",
                "history",
                "components",
                "settings",
                "about"
            ]
        );
        for page in SHORTCUT_PAGES {
            assert!(PAGES.iter().any(|(name, _)| *name == page), "{page}");
        }
        // Every page but the optional ones has a shortcut.
        for (page, _) in PAGES {
            assert_eq!(
                SHORTCUT_PAGES.contains(&page),
                !matches!(page, "containers" | "audit" | "logs" | "devices"),
                "{page}"
            );
        }
    }

    #[test]
    fn an_optional_page_is_one_only_while_it_is_turned_on() {
        let off = OptionalPages::default();
        let containers = OptionalPages {
            containers: true,
            ..off
        };
        let audit = OptionalPages { audit: true, ..off };
        let logs = OptionalPages { logs: true, ..off };
        let devices = OptionalPages {
            devices: true,
            ..off
        };
        let both = OptionalPages {
            containers: true,
            audit: true,
            ..off
        };
        let all = OptionalPages {
            containers: true,
            audit: true,
            logs: true,
            devices: true,
        };
        assert_eq!(navigation_pages(off).len(), PAGES.len() - 4);
        for (optional, page) in [
            (containers, "containers"),
            (audit, "audit"),
            (logs, "logs"),
            (devices, "devices"),
        ] {
            let listed = navigation_pages(optional);
            assert_eq!(listed.len(), PAGES.len() - 3);
            assert!(listed.iter().any(|(name, _)| *name == page));
            // Neither a saved page nor a start can land on it while it is off.
            assert_eq!(reachable_page(page.into(), off), "processes");
            assert_eq!(reachable_page(page.into(), optional), page);
            assert!(start_pages().all(|(name, _)| *name != page));
        }
        assert_eq!(reachable_page("audit".into(), containers), "processes");
        for optional in [containers, audit, both] {
            assert_eq!(reachable_page("logs".into(), optional), "processes");
            assert_eq!(reachable_page("logs".into(), logs), "logs");
        }
        // After Connections: the devices page, then containers, audit and logs
        // before History.
        let names: Vec<_> = navigation_pages(all)
            .iter()
            .map(|(page, _)| *page)
            .collect();
        let at = names.iter().position(|page| *page == "audit").unwrap();
        assert_eq!(
            names[at - 3..=at + 2],
            [
                "network",
                "devices",
                "containers",
                "audit",
                "logs",
                "history"
            ]
        );
        assert_eq!(reachable_page("history".into(), off), "history");
    }

    #[test]
    fn tray_page_is_opt_in_and_uses_the_current_default() {
        let restored = json!({"from":"tray", "firstShow":false});
        for mode in ["", "current", "unknown"] {
            assert_eq!(tray_page(mode, &json!("processes"), &restored), None);
        }
        for (page, _) in start_pages() {
            assert_eq!(tray_page("default", &json!(page), &restored), Some(*page));
        }
        assert_eq!(
            tray_page("default", &json!("invalid-page"), &restored),
            Some("processes")
        );
    }

    #[test]
    fn tray_page_preserves_initial_update_and_minimized_restores() {
        for restored in [
            json!({"from":"tray", "firstShow":true}),
            json!({"from":"minimized", "firstShow":false}),
            json!({"from":"minimized", "firstShow":true}),
            json!({"from":"tray"}),
            json!({"from":"unknown", "firstShow":false}),
        ] {
            assert_eq!(tray_page("default", &json!("processes"), &restored), None);
        }
    }
}
