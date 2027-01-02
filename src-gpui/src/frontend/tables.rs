//! Native virtual tables share one column model and preserve process-instance identity.
use super::*;
mod body;
mod cell_text;
mod cells;
mod groups;
mod header;
pub(in crate::frontend) mod touch;
use header::{HeaderDrag, HeaderPayload};
mod widths;
use gpui_kit::base::ElementExt;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    menu::PopupMenu,
    table::{Column, ColumnFixed, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
};

#[derive(Clone, Copy, PartialEq)]
enum CellKind {
    Dim,
    Mono,
    MonoDim,
    Count,
    Pid,
    ServicePid,
    Port,
    PortDim,
    Percent,
    Memory,
    Rate,
    Name,
    Protocol,
    ConnectionState,
    ConnectionDirection,
    ConnectionScope,
    ConnectionTime,
    ConnectionCloseReason,
    ServiceState,
    ServiceKind,
    StartType,
    Enabled,
    StartupLocation,
    StartupTrigger,
    ProcessText,
    Identifier,
    NetworkRate,
    Duration,
    Timestamp,
    ProcessBoolean,
    AddressSpace,
    /// A program file's digital signature: an icon and its state or signer.
    Signature,
    /// The ports a process listens on, summarized; the hint lists them all.
    ListeningPorts,
    /// A container's state: a dot and its label.
    ContainerState,
    /// A container's figure or date, by column (`container_cell`).
    Container,
    /// An audit item's title or severity, its area, grade and result.
    AuditText,
    AuditDim,
    AuditGrade,
    AuditStatus,
    /// A device's category, connection, speed and status.
    DeviceKind,
    DeviceBus,
    DeviceLink,
    DeviceStatus,
}
/// A CSS grid track from the tables: a fixed width or `minmax(min, fr)`.
#[derive(Clone, Copy, PartialEq)]
enum Track {
    Fixed(f32),
    Flex(f32, f32),
}
#[derive(Clone)]
struct Field {
    key: &'static str,
    label: String,
    kind: CellKind,
    track: Track,
    end: bool,
}

struct TableLayout<'a> {
    available: Pixels,
    columns: &'a columns::Preferences,
    totals: HashMap<String, String>,
    bits: bool,
    scope: (&'a str, &'a str),
    thresholds: &'a goodgood_core::thresholds::UsageThresholds,
    memory_total: f64,
    /// The process list the automatic column widths measure (`WidthRows`).
    measured: Option<Arc<Vec<WidthRow>>>,
}
/// Header and row geometry of the tables.
const ROW_HEIGHT: f32 = 30.;
const ROW_INSET: f32 = 4.;
const CELL_PADDING: f32 = 10.;
/// How far the rows of a user's group stand in from its heading.
const USER_INSET: f32 = 20.;
/// The process table's header band: a total above each label, the interface's
/// cell padding and the band's own separator row.
const PROCESS_HEADER_BAND: f32 = 49.;
/// The process header band at the chosen font size: its total (15 px, line
/// height 1.25) and label (12 px, 1.4) grow with the text.
fn process_header_band() -> Pixels {
    px(PROCESS_HEADER_BAND) + theme::text_growth(15., 1.25) + theme::text_growth(12., 1.4)
}
/// The process table header: 4 px above the band, its separator the last row.
pub(super) fn process_header_height() -> Pixels {
    px(4.) + process_header_band()
}
/// The table's fixed budget for `rows` process lines, header, rail and border.
pub(super) fn process_table_height(rows: usize) -> Pixels {
    process_header_height() + px(ROW_HEIGHT * rows as f32 + scrollbar::SIZE + 2.)
}
fn fields(page: &str, sources: columns::Sources, _available: f32) -> Vec<Field> {
    use CellKind::*;
    use Track::*;
    let definitions: Vec<(&str, &str, CellKind, Track)> = match page {
        "services" => vec![
            (
                "displayName",
                "services.column.display",
                Name,
                Flex(220., 1.3),
            ),
            ("name", "common.name", Dim, Flex(110., 0.6)),
            ("kind", "services.column.kind", ServiceKind, Fixed(140.)),
            ("pid", "processes.column.pid.label", ServicePid, Fixed(72.)),
            ("state", "common.status", ServiceState, Fixed(104.)),
            (
                "startType",
                "services.column.startType",
                StartType,
                Fixed(160.),
            ),
            ("path", "services.column.path", MonoDim, Flex(200., 1.2)),
            (
                "description",
                "services.column.description",
                Dim,
                Flex(200., 1.3),
            ),
        ],
        "startup" => vec![
            ("name", "common.name", Name, Flex(200., 1.2)),
            (
                "publisher",
                "startup.column.publisher",
                Dim,
                Flex(140., 0.8),
            ),
            ("enabled", "common.status", Enabled, Fixed(116.)),
            (
                "location",
                "startup.column.location",
                StartupLocation,
                Flex(150., 0.8),
            ),
            (
                "trigger",
                "startup.column.trigger",
                StartupTrigger,
                Flex(120., 0.7),
            ),
            ("command", "common.command", MonoDim, Flex(220., 1.6)),
        ],
        "network" => vec![
            ("name", "connections.column.process", Name, Flex(180., 1.1)),
            ("pid", "processes.column.pid.label", Pid, Fixed(72.)),
            (
                "protocol",
                "connections.column.protocol",
                Protocol,
                // Its header also holds the protocol filter's button.
                Fixed(104.),
            ),
            (
                "direction",
                "connections.column.direction",
                ConnectionDirection,
                Fixed(112.),
            ),
            (
                "scope",
                "connections.column.scope",
                ConnectionScope,
                Fixed(96.),
            ),
            (
                "localAddress",
                "connections.column.localAddress",
                Mono,
                Flex(130., 0.9),
            ),
            (
                "localPort",
                "connections.column.localPort",
                Port,
                Fixed(88.),
            ),
            (
                "remoteAddress",
                "connections.column.remoteAddress",
                MonoDim,
                Flex(130., 0.9),
            ),
            (
                "remotePort",
                "connections.column.remotePort",
                PortDim,
                Fixed(88.),
            ),
            ("service", "connections.column.service", Dim, Fixed(96.)),
            ("state", "common.status", ConnectionState, Fixed(96.)),
            (
                "startedAt",
                "connections.column.startedAt",
                ConnectionTime,
                Fixed(150.),
            ),
            (
                "endedAt",
                "connections.column.endedAt",
                ConnectionTime,
                Fixed(150.),
            ),
            (
                "closeReason",
                "connections.column.closeReason",
                ConnectionCloseReason,
                Fixed(110.),
            ),
        ],
        // In the order they matter when the table is wider than the window
        // (it scrolls sideways, as the other lists do, from a minimum width
        // of about 1250; the created column widens for the regional format): what a container is, then how it is doing, then the
        // figures that change least often. The name and image columns are
        // flexible and cut a long text with an ellipsis; the figures are fixed.
        "containers" => vec![
            ("name", "common.name", Name, Flex(160., 1.3)),
            ("image", "containers.column.image", Dim, Flex(140., 1.)),
            ("state", "common.status", ContainerState, Fixed(108.)),
            ("cpu", "containers.column.cpu", Container, Fixed(72.)),
            (
                "memUsage",
                "containers.column.memory",
                Container,
                Fixed(140.),
            ),
            ("netRx", "containers.column.netRx", Container, Fixed(96.)),
            ("netTx", "containers.column.netTx", Container, Fixed(96.)),
            (
                "blkRead",
                "containers.column.blkRead",
                Container,
                Fixed(96.),
            ),
            (
                "blkWrite",
                "containers.column.blkWrite",
                Container,
                Fixed(96.),
            ),
            ("pids", "containers.column.pids", Container, Fixed(64.)),
            (
                "created",
                "containers.column.created",
                Container,
                Fixed(150.),
            ),
        ],
        // The number first: it is how the guide names an item.
        "devices" => vec![
            ("name", "devicesPage.column.name", Name, Flex(220., 1.6)),
            (
                "kind",
                "devicesPage.column.category",
                DeviceKind,
                Fixed(112.),
            ),
            (
                "bus",
                "devicesPage.column.connection",
                DeviceBus,
                Fixed(104.),
            ),
            (
                "current",
                "devicesPage.column.current",
                DeviceLink,
                Fixed(120.),
            ),
            (
                "maximum",
                "devicesPage.column.maximum",
                DeviceLink,
                Fixed(120.),
            ),
            (
                "status",
                "devicesPage.column.status",
                DeviceStatus,
                Fixed(132.),
            ),
        ],
        "audit" => vec![
            ("id", "auditPage.column.id", Name, Fixed(72.)),
            ("title", "auditPage.column.title", AuditText, Flex(180., 1.)),
            (
                "severity",
                "auditPage.column.severity",
                AuditText,
                Fixed(76.),
            ),
            ("area", "auditPage.column.area", AuditDim, Fixed(88.)),
            ("grade", "auditPage.column.grade", AuditGrade, Fixed(88.)),
            (
                "status",
                "auditPage.column.status",
                AuditStatus,
                Fixed(120.),
            ),
        ],
        _ => return process_fields(&columns::Preferences::default(), sources),
    };
    definitions
        .into_iter()
        .map(|(key, title, kind, track)| Field {
            key,
            label: label(title),
            kind,
            track,
            end: matches!(
                kind,
                Count | Pid | ServicePid | Port | PortDim | Percent | Memory | Rate
            ) || (kind == Container && key != "created"),
        })
        .collect()
}

fn process_fields(preferences: &columns::Preferences, sources: columns::Sources) -> Vec<Field> {
    use columns::Format;
    preferences
        .visible(sources)
        .into_iter()
        .map(|column| {
            let kind = match column.format {
                Format::Name => CellKind::Name,
                Format::Text => CellKind::ProcessText,
                Format::Identifier if column.key == "pid" => CellKind::Pid,
                Format::Identifier => CellKind::Identifier,
                Format::Count => CellKind::Count,
                Format::Percent => CellKind::Percent,
                Format::Memory => CellKind::Memory,
                Format::AddressSpace => CellKind::AddressSpace,
                Format::Rate => CellKind::Rate,
                Format::Network => CellKind::NetworkRate,
                Format::Duration => CellKind::Duration,
                Format::Timestamp => CellKind::Timestamp,
                Format::Boolean => CellKind::ProcessBoolean,
                Format::Signature => CellKind::Signature,
                Format::Ports => CellKind::ListeningPorts,
            };
            Field {
                key: column.key,
                label: label(&format!("processes.column.{}.label", column.key)),
                kind,
                // Automatic widths are settled in `NativeTable::configure`;
                // until then a column takes its designed width.
                track: Track::Fixed(if preferences.auto_width {
                    column.width
                } else {
                    preferences.set_width(column.key).unwrap_or(column.width)
                }),
                end: !matches!(
                    column.format,
                    Format::Name
                        | Format::Text
                        | Format::Timestamp
                        | Format::Boolean
                        | Format::Signature
                        | Format::Ports
                ),
            }
        })
        .collect()
}
/// A process's base priority as its priority class, or as the number Windows
/// reports when it matches no class.
pub(in crate::frontend) fn base_priority(process: &Value) -> Option<String> {
    let value = process["basePriority"].as_i64()?;
    Some(match model::priority_class(process) {
        Some(class) => label(&format!("processes.priority.{class}")),
        None => crate::regional::number!("{value}"),
    })
}

/// Why a base priority shows as a number: it lies between two classes.
pub(in crate::frontend) fn base_priority_hint(process: &Value) -> Option<String> {
    if model::priority_class(process).is_some() {
        return None;
    }
    let base = process["basePriority"].as_i64()?;
    let class = |(value, class): (i64, &str)| {
        format!(
            "{} ({value})",
            label(&format!("processes.priority.{class}"))
        )
    };
    Some(match model::priority_neighbours(base) {
        (Some(below), Some(above)) => tr!(
            "processes.basePriorityBetween",
            below = class(below),
            above = class(above)
        ),
        _ => label("processes.basePriorityCustom"),
    })
}

/// The text of a container list's figure or date. Rates follow the interface's
/// network unit; a figure the engine did not give reads as missing.
fn container_cell(raw: &Value, key: &str, bits: bool) -> String {
    let missing = || label("format.missing");
    let number = |key: &str| raw[key].as_f64().filter(|value| value.is_finite());
    match key {
        "cpu" => number("cpu")
            .map(|value| format!("{}%", theme::cpu(value)))
            .unwrap_or_else(missing),
        "memUsage" => match (number("memUsage"), number("memLimit")) {
            (Some(usage), Some(limit)) => {
                format!("{} / {}", theme::memory(usage), theme::memory(limit))
            }
            (Some(usage), None) => theme::memory(usage),
            _ => missing(),
        },
        "netRx" | "netTx" => number(key)
            .map(|value| {
                if value < 1. {
                    "0".into()
                } else {
                    theme::network(value, bits)
                }
            })
            .unwrap_or_else(missing),
        "blkRead" | "blkWrite" => number(key)
            .map(|value| theme::bytes(value, true))
            .unwrap_or_else(missing),
        "pids" => number("pids").map(theme::count).unwrap_or_else(missing),
        "created" => number("created")
            .filter(|seconds| *seconds > 0.)
            .map(|seconds| pages::date_time(seconds * 1000.))
            .unwrap_or_else(missing),
        _ => String::new(),
    }
}

fn cell(row: &Row, field: &Field) -> String {
    let raw = &row.raw;
    let missing = || label("format.missing");
    match field.kind {
        CellKind::Container => container_cell(raw, field.key, false),
        // The rows keep each rank under the column's key, for sorting, and the
        // name under `<key>Key`.
        CellKind::AuditText | CellKind::AuditDim if field.key == "title" => {
            text(raw, "title").to_owned()
        }
        CellKind::AuditText | CellKind::AuditDim | CellKind::AuditGrade | CellKind::AuditStatus => {
            let value = text(raw, &format!("{}Key", field.key));
            label(&format!("audit.{}.{value}", field.key))
        }
        CellKind::DeviceKind => {
            let key = text(raw, "kindKey");
            if key.is_empty() {
                missing()
            } else {
                label(&format!("devicesPage.category.{key}"))
            }
        }
        CellKind::DeviceBus => {
            let key = text(raw, "busKey");
            if key.is_empty() {
                missing()
            } else {
                label(&format!("devicesPage.connection.{key}"))
            }
        }
        CellKind::DeviceLink => super::devices::link_speed_text(super::devices::parse_link_speed(
            &raw["link"][field.key],
        )),
        CellKind::DeviceStatus => {
            if let Some(count) = raw["problemBelow"].as_u64().filter(|count| *count > 0) {
                super::devices::problem_below_text(count)
            } else {
                let status = text(raw, "statusKey");
                if status == "problem" {
                    raw["problemCode"].as_u64().map_or_else(
                        || label("devicesPage.status.problem"),
                        |code| super::devices::problem_code_text(code as u32),
                    )
                } else if status.is_empty() {
                    missing()
                } else {
                    label(&format!("devicesPage.status.{status}"))
                }
            }
        }
        CellKind::ContainerState => label(&format!("containers.state.{}", text(raw, "state"))),
        CellKind::Name => row.title.clone(),
        CellKind::ProcessText => row
            .column_text(field.key)
            .map(|value| columns::shown(field.key, value).into_owned())
            .unwrap_or_else(missing),
        CellKind::Signature => super::signatures::cell(row).text,
        CellKind::ListeningPorts => row.column_text(field.key).unwrap_or_default().to_owned(),
        // A process's priority class by name; groups mix them and show none.
        CellKind::Identifier if field.key == "basePriority" => row
            .metric(field.key)
            .and_then(|_| base_priority(&row.members[0]))
            .unwrap_or_else(missing),
        CellKind::Identifier => row
            .metric(field.key)
            .map(|value| crate::regional::number!("{value:.0}"))
            .unwrap_or_else(missing),
        CellKind::Duration => row
            .metric(field.key)
            .map(pages::cpu_time)
            .unwrap_or_else(missing),
        CellKind::Timestamp => row
            .metric(field.key)
            .map(pages::date_time)
            .unwrap_or_else(missing),
        CellKind::AddressSpace => row
            .metric(field.key)
            .map(|value| theme::bytes(value, false))
            .unwrap_or_else(missing),
        CellKind::ProcessBoolean => row
            .metric(field.key)
            .map(|value| {
                label(match (field.key, value > 0.) {
                    ("suspended" | "elevated", true) => "processes.columns.yes",
                    ("suspended" | "elevated", false) => "processes.columns.no",
                    (_, true) => "common.on",
                    (_, false) => "common.off",
                })
            })
            .unwrap_or_else(missing),
        CellKind::Dim | CellKind::Mono | CellKind::MonoDim => {
            let value = &raw[field.key];
            let mut shown = value.as_str().map(str::to_owned).unwrap_or_else(|| {
                if !value.is_null() {
                    value.to_string()
                } else if field.key == "publisher" {
                    missing()
                } else {
                    String::new()
                }
            });
            if field.key == "command"
                && let Some(extra) = raw["extraActions"].as_u64().filter(|extra| *extra > 0)
            {
                if !shown.is_empty() {
                    shown.push(' ');
                }
                shown.push_str(&tr!("startup.moreActions", count = extra));
            }
            shown
        }
        CellKind::Pid => {
            if row.members.len() > 1 || row.section.is_some() {
                String::new()
            } else {
                raw["pid"]
                    .as_u64()
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            }
        }
        // A stopped service has no process.
        CellKind::ServicePid => raw["pid"]
            .as_u64()
            .filter(|pid| *pid != 0)
            .map(|v| v.to_string())
            .unwrap_or_default(),
        CellKind::Count => row
            .metric(field.key)
            .map(theme::count)
            .unwrap_or_else(missing),
        CellKind::Percent => row
            .metric(field.key)
            .map(|value| format!("{}%", theme::cpu(value)))
            .unwrap_or_else(missing),
        CellKind::Memory => row
            .metric(field.key)
            .map(|value| {
                if field.key.starts_with("io") && field.key.ends_with("Total") {
                    theme::bytes(value, false)
                } else {
                    theme::memory(value)
                }
            })
            .unwrap_or_else(missing),
        CellKind::Rate | CellKind::NetworkRate => row
            .metric(field.key)
            .map(|v| theme::bytes(v, true))
            .unwrap_or_else(missing),
        CellKind::ServiceState => label(&format!("services.state.{}", text(raw, "state"))),
        CellKind::ServiceKind => {
            let kind = text(raw, "kind");
            label(&format!(
                "services.kind.{}",
                if kind.is_empty() { "service" } else { kind }
            ))
        }
        CellKind::StartType => {
            if raw["startType"].is_null() {
                missing()
            } else {
                label(&format!("services.startType.{}", text(raw, "startType")))
            }
        }
        CellKind::Enabled => {
            if boolean(raw, "advanced") {
                match raw["isDefault"].as_bool() {
                    Some(true) => label("startup.default"),
                    Some(false) => label("startup.notDefault"),
                    None => missing(),
                }
            } else {
                label(if text(raw, "blocked") == "unavailable" {
                    "startup.unavailable"
                } else if boolean(raw, "enabled") {
                    "common.enabled"
                } else {
                    "common.disabled"
                })
            }
        }
        CellKind::StartupLocation => label(&format!("startup.location.{}", text(raw, "location"))),
        CellKind::StartupTrigger => super::lists::startup_trigger_texts(raw).join(" · "),
        CellKind::Protocol => text(raw, "protocol").to_uppercase(),
        CellKind::Port | CellKind::PortDim => raw[field.key]
            .as_u64()
            .map(|v| v.to_string())
            .unwrap_or_default(),
        CellKind::ConnectionState => {
            let state = text(raw, "state");
            if state.is_empty() {
                String::new()
            } else {
                label(&format!("connections.state.{state}"))
            }
        }
        CellKind::ConnectionDirection => {
            let direction = text(raw, "direction");
            if direction.is_empty() {
                String::new()
            } else {
                label(&format!("connections.direction.{direction}"))
            }
        }
        CellKind::ConnectionScope => {
            let scope = text(raw, "scope");
            if scope.is_empty() {
                String::new()
            } else {
                label(&format!("connections.scope.{scope}"))
            }
        }
        CellKind::ConnectionTime => raw[field.key]
            .as_u64()
            .filter(|at| *at > 0)
            .map(|at| pages::date_time(at as f64))
            .unwrap_or_default(),
        CellKind::ConnectionCloseReason => {
            let reason = text(raw, "closeReason");
            if reason.is_empty() {
                String::new()
            } else {
                label(&format!("connections.closeReason.{reason}"))
            }
        }
    }
}

fn display_cell(row: &Row, field: &Field, bits: bool) -> String {
    if field.kind == CellKind::Container {
        container_cell(&row.raw, field.key, bits)
    } else if field.kind == CellKind::NetworkRate {
        row.metric(field.key)
            .map(|value| {
                if value < 1. {
                    "0".into()
                } else {
                    theme::network(value, bits)
                }
            })
            .unwrap_or_else(|| label("format.missing"))
    } else {
        cell(row, field)
    }
}
pub(super) struct NativeTable {
    owner: WeakEntity<Desktop>,
    page: String,
    rows: Arc<Vec<Row>>,
    fields: Vec<Field>,
    columns: Vec<Column>,
    available: Pixels,
    process_columns: columns::Preferences,
    font_size: Pixels,
    font_family: SharedString,
    locale: goodgood_core::i18n::Locale,
    bits: bool,
    thresholds: goodgood_core::thresholds::UsageThresholds,
    memory_total: f64,
    scope: (String, String),
    totals: HashMap<String, String>,
    auto_widths: widths::AutoWidths,
    /// The process list the automatic widths measure (`WidthRows`); the
    /// rows shown stand in until there is one.
    measured: Arc<Vec<WidthRow>>,
    /// Fixed column widths of the other tables for the current language and
    /// text size, by page and column (`fit_fixed`).
    fitted: HashMap<(String, &'static str), f32>,
    cell_values: widths::CellValues,
    horizontal: Option<ScrollHandle>,
    /// A row the desktop selected itself; the table's select event for it is ignored.
    echo: Option<usize>,
    /// Process rows selected together for batch actions.
    multi_selected: Arc<HashSet<String>>,
    /// Ctrl and Shift held on the last row click.
    row_click: (bool, bool),
    /// Cell hints (`tips`): the row under the pointer reports its hinted
    /// parts, read from the list's scroll handle once this render lays out rows.
    tips: tips::Tips,
    list: Option<ScrollHandle>,
    /// The list's handle as the rows are scrolled to with (`body`).
    vertical: Option<UniformListScrollHandle>,
    /// The view that draws the rows GoodGood draws (`body::TableBody`).
    body: Option<Entity<body::TableBody>>,
    /// Whether GoodGood draws this frame's rows (`body`), settled by the frame
    /// before the table renders; the component's table then has none.
    own_rows: bool,
    /// The row the table selected last, which the keys go on from (`body`).
    selected_row: Option<usize>,
    near: Option<usize>,
    near_due: bool,
    /// Why disk readings are missing, as of a sample.
    disk_hint: RefCell<Option<(u64, String)>>,
    /// A process header being dragged: its column follows the pointer while
    /// the others make room, gliding to their new places (`flip`).
    header_drag: Option<HeaderDrag>,
    /// Columns gliding to new places after the dragged one passed them.
    flips: flip::Flips,
    /// The header band, which clips gliding header cells.
    header_band: Rc<Cell<Bounds<Pixels>>>,
    /// The column raised under the pointer, until it has glided into place.
    lifted: Option<&'static str>,
    /// Process columns on their way to a new width (`TableFrame` steps them).
    width_glides: HashMap<&'static str, WidthGlide>,
    /// The process column whose right edge is under the pointer, and since
    /// when (`header::track_edge`).
    edge_hover: Option<usize>,
    edge_since: Option<Instant>,
    /// A column just set back to its automatic width, and when (`header::restore_wash`).
    restored: Option<(&'static str, Instant)>,
    /// The column whose edge is being dragged to another width.
    resizing: Option<usize>,
    /// A process column a double-click on its edge just fitted, until the
    /// next single press (`fit_column`). The table drags no edge meanwhile,
    /// so the widths it reports then are its rounding of the fit, not a
    /// width to keep.
    edge_fitted: Option<&'static str>,
    /// The process list's user and category groups (`groups`).
    group_view: groups::GroupView,
}
/// A column easing from one width to another.
#[derive(Clone, Copy)]
struct WidthGlide {
    from: f32,
    to: f32,
    started: Instant,
}
impl WidthGlide {
    fn progress(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.started).as_secs_f32() / widths::RESIZE.as_secs_f32()
    }
    fn at(&self, now: Instant) -> f32 {
        let progress = self.progress(now);
        // The curve lands a hair off either end: its ends are taken exactly.
        if progress <= 0. {
            self.from
        } else if progress >= 1. {
            self.to
        } else {
            self.from + (self.to - self.from) * theme::ease_move(progress)
        }
    }
}
pub(super) struct TableFrame {
    state: Entity<TableState<NativeTable>>,
}
impl TableFrame {
    /// What a key that moves the selected row does (`NativeTable::step`).
    fn step<A: 'static>(&self, step: body::Step) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        let state = self.state.clone();
        move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |state, cx| NativeTable::step(state, step, cx));
        }
    }
}
impl Render for TableFrame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Columns on their way to a new width take a step each frame. Not
        // while a header is dragged: the table's widths are the drag's then,
        // and nothing steps, so no frames are asked for. The drag draws the
        // window again as the pointer moves and once more when it ends, which
        // takes the glides up again.
        let now = Instant::now();
        // Who draws this frame's rows (`body`), settled before the table
        // counts them. A new theme draws the table without configuring its
        // columns: the cells' styles follow it here, before anything of this
        // frame shows a cell (the held headings below among them).
        let own_rows = self.state.update(cx, |state, cx| {
            let delegate = state.delegate_mut();
            delegate.cell_values.prepare(cx);
            delegate.own_rows = delegate.draws_rows(now, window);
            delegate.own_rows && !delegate.rows.is_empty()
        });
        let gliding = self.state.update(cx, |state, cx| {
            if cx.has_active_drag() {
                return false;
            }
            let (changed, gliding) = state.delegate_mut().glide_widths(now);
            if changed {
                state.refresh(cx);
                cx.notify();
            }
            gliding
        });
        if gliding {
            window.request_animation_frame();
        }
        // The process list's held headings and its groups beside the scrollbar
        // (`groups`): planned before the table renders, from where it is
        // scrolled. The rows GoodGood draws come with their own (`body`).
        let groups = self.state.update(cx, |state, cx| {
            let delegate = state.delegate_mut();
            if own_rows || delegate.page != "processes" {
                return None;
            }
            delegate.plan_groups(window, cx);
            delegate.group_overlay(process_header_band(), window, cx)
        });
        // Process headers carry a total above the label; the other tables use the
        // 34 px header cell. Both sit in a 4 px padded header row.
        let state = self.state.read(cx);
        let rows = state.vertical_scroll_handle.0.borrow().base_handle.clone();
        let table = self.state.entity_id();
        let dark = cx.theme().mode == ThemeMode::Dark;
        let processes = state.delegate().page == "processes";
        let columns = state.horizontal_scroll_handle.as_ref().clone();
        use gpui_kit::base::actions::{
            SelectDown, SelectFirst, SelectLast, SelectPageDown, SelectUp,
        };
        let bottom = if processes { scrollbar::SIZE } else { 0. };
        div()
            .relative()
            .size_full()
            // The process table keeps a rail for sideways scrolling below its
            // rows, even when the columns fit (`.hscroll`).
            .when(processes, |d| d.pb(px(scrollbar::SIZE)))
            // The keys that move the selection among rows the component's
            // table does not have, taken before it sees them (`body`).
            .when(own_rows, |d| {
                d.capture_action::<SelectUp>(self.step(body::Step::Up))
                    .capture_action::<SelectDown>(self.step(body::Step::Down))
                    .capture_action::<SelectFirst>(self.step(body::Step::First))
                    .capture_action::<SelectLast>(self.step(body::Step::Last))
                    .capture_action::<SelectPageDown>(self.step(body::Step::PageDown))
            })
            .child(scrollbar::wheel_glide(&rows, &columns, table))
            .child(
                DataTable::new(&self.state)
                    .small()
                    .header_row_height(if processes {
                        process_header_band()
                    } else {
                        px(34.) + theme::text_growth(12., 1.4)
                    })
                    .bordered(false)
                    .fixed_cols_border(false)
                    .stripe(false)
                    // The interface's scrollbars are drawn below.
                    .scrollbar_visible(false, false),
            )
            // The component's table takes the wheel all over itself for its
            // rows, which keeps it from an ancestor's scrolling; with the
            // rows GoodGood draws it has none to do that for.
            .when(own_rows, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom(px(bottom))
                        .child(gpui_kit::base::ScrollableMask::new(Axis::Vertical, &rows)),
                )
            })
            .children(groups)
            // The process page draws the list's bar itself (`Desktop::table_scrollbar`).
            .when(!processes && !own_rows, |d| {
                d.child(scrollbar::scrollbar("table-scrollbar", &rows, dark).view(table))
            })
            .when(processes, |d| {
                d.child(
                    scrollbar::scrollbar("table-columns-scrollbar", &columns, dark)
                        .rail_below(&rows)
                        .view(table),
                )
            })
    }
}
/// The labels a fixed column's cells can show, as locale keys under `prefix`,
/// and the width of what sits beside the label (the status dot and its gap).
fn cell_labels(kind: CellKind) -> (&'static str, &'static [&'static str], f32) {
    match kind {
        CellKind::ServiceState => (
            "services.state",
            &[
                "running",
                "stopped",
                "startPending",
                "stopPending",
                "paused",
                "pausePending",
                "continuePending",
            ],
            14.,
        ),
        CellKind::ServiceKind => (
            "services.kind",
            &["service", "kernelDriver", "fileSystemDriver"],
            0.,
        ),
        CellKind::StartType => (
            "services.startType",
            &[
                "auto",
                "autoDelayed",
                "manual",
                "disabled",
                "boot",
                "system",
            ],
            0.,
        ),
        CellKind::ConnectionState => (
            "connections.state",
            &[
                "listen",
                "established",
                "synSent",
                "synReceived",
                "finWait1",
                "finWait2",
                "closeWait",
                "closing",
                "lastAck",
                "timeWait",
                "closed",
            ],
            14.,
        ),
        CellKind::ConnectionDirection => (
            "connections.direction",
            &["listen", "inbound", "outbound", "loopback", "bound"],
            0.,
        ),
        CellKind::ConnectionScope => (
            "connections.scope",
            &["any", "loopback", "private", "public"],
            0.,
        ),
        CellKind::ConnectionCloseReason => (
            "connections.closeReason",
            &["normal", "reset", "timeout", "unknown"],
            0.,
        ),
        CellKind::ContainerState => (
            "containers.state",
            &[
                "created",
                "running",
                "paused",
                "restarting",
                "removing",
                "exited",
                "dead",
                "unknown",
            ],
            14.,
        ),
        CellKind::AuditDim => ("audit.area", &super::audit::AREAS, 0.),
        // The pill's padding, border and icon.
        CellKind::AuditGrade => ("audit.grade", &super::audit::GRADES, 32.),
        CellKind::AuditStatus => ("audit.status", &super::audit::STATUSES, 34.),
        CellKind::DeviceKind => ("devicesPage.category", &super::devices::CATEGORIES, 0.),
        CellKind::DeviceBus => ("devicesPage.connection", &super::devices::BUSES, 0.),
        CellKind::DeviceStatus => ("devicesPage.status", &super::devices::STATUSES, 34.),
        _ => ("", &[], 0.),
    }
}

/// Texts a fixed column's cells hold besides their labels, so the column is
/// sized for them as it is for those: the Containers page's created time,
/// which the regional formatter spells.
fn cell_samples(page: &str, key: &str) -> Vec<String> {
    match (page, key) {
        ("containers", "created") => pages::date_time_samples(),
        ("network", "startedAt" | "endedAt") => pages::date_time_samples(),
        ("startup", "enabled") => vec![label("startup.default"), label("startup.notDefault")],
        ("devices", "current" | "maximum") => vec![
            label("devicesPage.link.notReported"),
            tr!("devicesPage.link.pcie", generation = 4, lanes = 16),
            tr!("devicesPage.link.gbps", speed = 5),
            tr!("devicesPage.link.mbps", speed = 480),
            label("devicesPage.link.usbAtLeast10"),
        ],
        ("devices", "status") => vec![
            tr!("devicesPage.status.problemCode", code = 28),
            tr!("devicesPage.status.problemBelow", count = 12),
        ],
        _ => Vec::new(),
    }
}

impl NativeTable {
    /// The service, startup and connection tables size their fixed columns for
    /// Korean and English; a longer header or state label in the current
    /// language, or a longer formatted date, widens its column instead of
    /// being cut off. Measured once per language and text size.
    fn fit_fixed(&mut self, page: &str, fields: &mut [Field], cx: &App) {
        let system = gpui_kit::gpui::WindowTextSystem::new(cx.text_system().clone());
        let width = |text: &str, size: f32| {
            let run = theme::text_run(text, theme::LABEL_WEIGHT, cx);
            f32::from(
                system
                    .layout_line(text, theme::font(size), &[run], None)
                    .width,
            )
            .ceil()
        };
        for field in fields {
            let Track::Fixed(designed) = field.track else {
                continue;
            };
            let fitted = *self
                .fitted
                .entry((page.to_owned(), field.key))
                .or_insert_with(|| {
                    // The header leaves room for the sort arrow, as `AutoWidths` does.
                    let (prefix, keys, beside) = cell_labels(field.kind);
                    let content = cell_samples(page, field.key)
                        .iter()
                        .map(|text| width(text, 13.) + beside)
                        .fold(0., f32::max);
                    keys.iter()
                        .map(|key| width(&label(&format!("{prefix}.{key}")), 13.) + beside)
                        .fold(width(&field.label, 12.) + 20., f32::max)
                        .max(content)
                        + CELL_PADDING * 2.
                });
            field.track = Track::Fixed(designed.max(fitted));
        }
    }
    fn new(owner: WeakEntity<Desktop>, tips: tips::Tips) -> Self {
        Self {
            owner,
            tips,
            list: None,
            vertical: None,
            body: None,
            own_rows: false,
            selected_row: None,
            near: None,
            near_due: false,
            disk_hint: RefCell::new(None),
            header_drag: None,
            flips: Default::default(),
            header_band: Rc::new(Cell::new(Bounds::default())),
            lifted: None,
            width_glides: HashMap::new(),
            edge_hover: None,
            edge_since: None,
            restored: None,
            resizing: None,
            edge_fitted: None,
            group_view: Default::default(),
            page: String::new(),
            rows: Arc::new(vec![]),
            fields: vec![],
            columns: vec![],
            available: px(0.),
            process_columns: columns::Preferences::default(),
            font_size: px(0.),
            font_family: "".into(),
            locale: goodgood_core::i18n::locale(),
            bits: false,
            thresholds: goodgood_core::thresholds::UsageThresholds::default(),
            memory_total: 0.,
            scope: (String::new(), String::new()),
            totals: HashMap::new(),
            auto_widths: Default::default(),
            measured: Arc::new(vec![]),
            fitted: HashMap::new(),
            cell_values: Default::default(),
            horizontal: None,
            echo: None,
            multi_selected: Arc::new(HashSet::new()),
            row_click: (false, false),
        }
    }
    fn configure(
        &mut self,
        page: &str,
        rows: Arc<Vec<Row>>,
        sources: columns::Sources,
        layout: TableLayout<'_>,
        sort: (&str, bool),
        cx: &App,
    ) -> bool {
        let TableLayout {
            available,
            columns: preferences,
            totals,
            bits,
            scope,
            thresholds,
            memory_total,
            measured,
        } = layout;
        let rows_changed = !Arc::ptr_eq(&self.rows, &rows);
        // An empty list (none sampled yet) measures nothing.
        let measured = measured.filter(|measured| !measured.is_empty());
        let measured_changed = measured
            .as_ref()
            .is_some_and(|measured| !Arc::ptr_eq(&self.measured, measured));
        let totals_changed = self.totals != totals;
        let locale = goodgood_core::i18n::locale();
        self.cell_values
            .configure(&rows, page, bits, thresholds, memory_total, cx);
        self.thresholds = thresholds.clone();
        self.memory_total = memory_total;
        if rows_changed || self.page != page {
            self.group_view.groups = Rc::new(if page == "processes" {
                groups::groups(&rows)
            } else {
                Vec::new()
            });
        }
        self.rows = rows;
        self.totals = totals;
        self.bits = bits;
        if self.page == page && !self.fields.is_empty() && cx.has_active_drag() {
            return false;
        }
        let mut fields = if page == "processes" {
            process_fields(preferences, sources)
        } else {
            fields(page, sources, f32::from(available))
        };
        let font_size = theme::font(12.);
        let font_family = cx.theme().font_family.clone();
        let same_layout = self.page == page
            && self.available == available
            && self.font_size == font_size
            && self.font_family == font_family
            && self.locale == locale
            && self.scope.0 == scope.0
            && self.scope.1 == scope.1
            && (page != "processes" || &self.process_columns == preferences)
            && self
                .fields
                .iter()
                .map(|f| (&f.key, &f.label))
                .eq(fields.iter().map(|f| (&f.key, &f.label)));
        let gliding = self
            .horizontal
            .as_ref()
            .is_some_and(|h| h.wheel_target() != h.offset());
        if same_layout
            && (!preferences.auto_width
                || (!rows_changed && !totals_changed && !measured_changed)
                || gliding)
        {
            return false;
        }
        // A process column whose contents or settings ask for another width
        // eases there; a new window size, text size, typeface or language
        // takes effect at once.
        let restyled =
            self.font_size != font_size || self.locale != locale || self.font_family != font_family;
        let animate = page == "processes"
            && self.page == page
            && !self.columns.is_empty()
            && self.available == available
            && !restyled
            && !cx.reduce_motion();
        let shown: HashMap<&'static str, f32> = self
            .fields
            .iter()
            .zip(&self.columns)
            .map(|(field, column)| (field.key, f32::from(column.width)))
            .collect();
        // Measured widths last through window sizes, views, pages and column
        // order: only another text size, typeface or language measures them
        // anew.
        if restyled {
            self.auto_widths.reset();
            self.fitted.clear();
        }
        self.locale = locale;
        self.scope = (scope.0.into(), scope.1.into());
        self.available = available;
        self.font_size = font_size;
        self.font_family = font_family;
        self.process_columns = preferences.clone();
        self.page = page.into();
        if page == "processes" && preferences.auto_width {
            self.measured = match measured {
                Some(measured) => measured,
                // Until the list is built, the rows shown stand in for it.
                None if rows_changed || self.measured.is_empty() => Arc::new(
                    self.rows
                        .iter()
                        .map(|row| widths::WidthRow::of(row, &fields, bits))
                        .collect(),
                ),
                None => self.measured.clone(),
            };
            let (first, count) = self
                .list
                .as_ref()
                .map(|list| {
                    let height = f32::from(list.bounds().size.height);
                    (
                        (f32::from(-list.offset().y).max(0.) / ROW_HEIGHT) as usize,
                        if height > 0. {
                            (height / ROW_HEIGHT).ceil() as usize + 4
                        } else {
                            64
                        },
                    )
                })
                .unwrap_or((0, 64));
            self.auto_widths.apply(
                &fields,
                widths::Contents {
                    rows: &self.rows,
                    range: first..(first + count.min(96)).min(self.rows.len()),
                    measured: &self.measured,
                    totals: &self.totals,
                    values: &mut self.cell_values,
                    bits,
                },
                cx,
            );
            // The columns share the table's room by their contents
            // (`widths::allocate`). A column dragged to a width keeps it and
            // takes no part in the sharing: the others keep their widths, so
            // the drag moves only what is right of it and nothing slides back
            // once it is let go. The rows sit 4 px in from each side and the
            // scrollbar keeps its gutter.
            let room = f32::from(available) - ROW_INSET * 2. - CELL_PADDING;
            let naturals = fields
                .iter()
                .map(|field| {
                    self.auto_widths
                        .natural
                        .get(field.key)
                        .copied()
                        .unwrap_or_else(|| {
                            widths::Natural::fixed(match field.track {
                                Track::Fixed(width) | Track::Flex(width, _) => width,
                            })
                        })
                })
                .collect::<Vec<_>>();
            let mut allocated = widths::allocate(&naturals, room);
            // Full width: the name column takes the room the others leave,
            // unless it was dragged to a width of its own.
            if preferences.full_width && preferences.set_width("name").is_none() {
                let others: f32 = allocated.iter().skip(1).sum();
                if let Some(name) = allocated.first_mut() {
                    *name = name.max((room - others).floor());
                }
            }
            for (field, width) in fields.iter_mut().zip(allocated) {
                field.track = Track::Fixed(preferences.set_width(field.key).unwrap_or(width));
            }
        } else if page != "processes" {
            self.fit_fixed(page, &mut fields, cx);
        }
        let changed = !same_layout
            || !self
                .fields
                .iter()
                .map(|field| field.track)
                .eq(fields.iter().map(|field| field.track));
        self.fields = fields;
        if !changed {
            return false;
        }
        // Resolve the grid tracks like CSS: fixed tracks first, then the flexible
        // ones share what is left by their fractions without going below their minimum.
        // The rows sit 4 px in from each side and the scrollbar keeps its gutter.
        let room = f32::from(available) - ROW_INSET * 2. - CELL_PADDING;
        let fixed: f32 = self
            .fields
            .iter()
            .map(|f| match f.track {
                Track::Fixed(width) => width,
                Track::Flex(..) => 0.,
            })
            .sum();
        let mut flexible: Vec<usize> = (0..self.fields.len())
            .filter(|&i| matches!(self.fields[i].track, Track::Flex(..)))
            .collect();
        let mut widths: Vec<f32> = self
            .fields
            .iter()
            .map(|f| match f.track {
                Track::Fixed(width) => width,
                Track::Flex(minimum, _) => minimum,
            })
            .collect();
        let mut free = (room - fixed).max(0.);
        loop {
            let fractions: f32 = flexible
                .iter()
                .map(|&i| match self.fields[i].track {
                    Track::Flex(_, fr) => fr,
                    Track::Fixed(_) => 0.,
                })
                .sum();
            if fractions <= 0. {
                break;
            }
            let unit = free / fractions;
            // A track whose share falls under its minimum keeps the minimum and
            // leaves the distribution, like `minmax()` in a grid.
            let clamped: Vec<usize> = flexible
                .iter()
                .copied()
                .filter(|&i| match self.fields[i].track {
                    Track::Flex(minimum, fr) => unit * fr < minimum,
                    Track::Fixed(_) => false,
                })
                .collect();
            if clamped.is_empty() {
                for &i in &flexible {
                    if let Track::Flex(_, fr) = self.fields[i].track {
                        widths[i] = unit * fr;
                    }
                }
                break;
            }
            for i in clamped {
                free -= widths[i];
                flexible.retain(|&f| f != i);
            }
            free = free.max(0.);
        }
        // A column bound for another width glides there from where it is
        // drawn now; one already on its way to that width keeps going.
        let now = Instant::now();
        if animate {
            for (field, &target) in self.fields.iter().zip(&widths) {
                if self
                    .width_glides
                    .get(field.key)
                    .is_some_and(|glide| glide.to == target)
                {
                    continue;
                }
                let from = self
                    .width_glides
                    .get(field.key)
                    .map(|glide| glide.at(now))
                    .or_else(|| shown.get(field.key).copied());
                match from {
                    Some(from) if (from - target).abs() >= 0.5 => {
                        self.width_glides.insert(
                            field.key,
                            WidthGlide {
                                from,
                                to: target,
                                started: now,
                            },
                        );
                    }
                    _ => {
                        self.width_glides.remove(field.key);
                    }
                }
            }
            self.width_glides
                .retain(|key, _| self.fields.iter().any(|field| field.key == *key));
        } else {
            self.width_glides.clear();
        }
        self.columns = self
            .fields
            .iter()
            .zip(widths)
            .enumerate()
            .map(|(index, (field, width))| {
                let width = self
                    .width_glides
                    .get(field.key)
                    .map_or(width, |glide| glide.at(now));
                // Process columns can be dragged to a width with automatic
                // widths on as well: that column keeps it, the others still
                // follow their contents.
                let column = Column::new(field.key, field.label.clone())
                    .width(width)
                    .min_width(48.)
                    .resizable(true)
                    .movable(page == "processes" && field.key != "name")
                    .paddings(Edges::all(px(0.)))
                    .sort(if field.key == sort.0 {
                        if sort.1 {
                            ColumnSort::Descending
                        } else {
                            ColumnSort::Ascending
                        }
                    } else {
                        ColumnSort::Default
                    });
                if index == 0 {
                    column.fixed(ColumnFixed::Left)
                } else if field.end {
                    column.text_right()
                } else {
                    column
                }
            })
            .collect();
        true
    }
    /// Steps the columns gliding to new widths. Returns whether a width
    /// changed, and whether any column is still on its way.
    fn glide_widths(&mut self, now: Instant) -> (bool, bool) {
        if self.width_glides.is_empty() {
            return (false, false);
        }
        let mut changed = false;
        for (field, column) in self.fields.iter().zip(self.columns.iter_mut()) {
            if let Some(glide) = self.width_glides.get(field.key) {
                let width = px(glide.at(now));
                if column.width != width {
                    column.width = width;
                    changed = true;
                }
            }
        }
        self.width_glides
            .retain(|_, glide| glide.progress(now) < 1.);
        (changed, !self.width_glides.is_empty())
    }
    /// Marks process column `key` as set back to its automatic width, or
    /// fitted to its contents with automatic widths off; returns the width
    /// that fits them then.
    pub(super) fn restore_column(&mut self, key: &str, auto: bool, cx: &App) -> Option<f32> {
        let key = self.fields.iter().find(|field| field.key == key)?.key;
        self.mark_restored(key);
        if auto { None } else { self.fit_width(key, cx) }
    }
    /// What process column `key` takes to show every row in full: its width
    /// when fitted to its contents.
    pub(super) fn fit_width(&mut self, key: &str, cx: &App) -> Option<f32> {
        let field = self.fields.iter().find(|field| field.key == key)?.clone();
        Some(self.auto_widths.fit(
            &field,
            widths::Contents {
                rows: &self.rows,
                range: 0..0,
                measured: &self.measured,
                totals: &self.totals,
                values: &mut self.cell_values,
                bits: self.bits,
            },
            cx,
        ))
    }
}
impl TableDelegate for NativeTable {
    /// A double-click on a process column's edge: with automatic widths on,
    /// a column dragged to a width follows its contents again; with them
    /// off, the column fits its contents. Either glides there (`configure`)
    /// rather than jumping, so the table is answered with the width the
    /// column has now. Answering at all makes the table ignore drags on that
    /// edge until the next single press: the double-click's second press
    /// starts one, and a slight move would set a dragged width again.
    fn fit_column(
        &mut self,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        if self.page != "processes" {
            return None;
        }
        let key = self.fields.get(col_ix)?.key;
        let width = if self.process_columns.auto_width {
            None
        } else {
            self.fit_width(key, cx)
        };
        if !self.process_columns.auto_width || self.process_columns.overrides.contains_key(key) {
            self.mark_restored(key);
            cx.notify();
        }
        // The table rounds the answer up to whole device pixels and reports
        // the widths when that changes the column: not a width to keep.
        self.edge_fitted = Some(key);
        let owner = self.owner.clone();
        window.defer(cx, move |_, cx| {
            let _ = owner.update(cx, |this, cx| this.fit_process_column(key, width, cx));
        });
        self.columns.get(col_ix).map(|column| column.width)
    }
    fn move_column(
        &mut self,
        from: usize,
        to: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        if self.page != "processes"
            || from == 0
            || to == 0
            || from >= self.fields.len()
            || to >= self.fields.len()
        {
            return;
        }
        let field = self.fields.remove(from);
        self.fields.insert(to, field);
        let column = self.columns.remove(from);
        self.columns.insert(to, column);
    }
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }
    /// None while GoodGood draws the rows: the component then shows the body
    /// in their place (`render_empty`).
    fn rows_count(&self, _cx: &App) -> usize {
        if self.own_rows { 0 } else { self.rows.len() }
    }
    fn column(&self, index: usize, _cx: &App) -> Column {
        self.columns[index].clone()
    }
    fn perform_sort(
        &mut self,
        index: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let key = self.fields[index].key.to_owned();
        if !sortable(&self.page, &key) {
            return;
        }
        let owner = self.owner.clone();
        window.defer(cx, move |_, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.sort = key;
                this.descending = sort == ColumnSort::Descending;
                if let Some((key, value)) = sort_preference(&this.page, &this.sort, this.descending)
                {
                    this.prefs.set(&key, value);
                }
                this.rebuild_rows(false, cx);
                cx.notify();
            });
        });
    }
    fn render_header(
        &mut self,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        // The rows render after the header, laid out where the list scrolled
        // to this frame: the first one settles which reports its hints. The
        // rows GoodGood draws do this themselves, in frames of their own too
        // (`body`).
        let own_body = self.own_rows && !self.rows.is_empty();
        if !own_body {
            self.near_due = self.tips.begin(window);
            self.near = None;
        }
        // A search narrows the process list: an accent header with the card's
        // accent ring (`.workspace.filtered .thead`), rounded into the card's
        // corner, and the right one too while the details are closed.
        let filtered = (self.page == "processes")
            .then(|| self.owner.upgrade())
            .flatten()
            .map(|owner| {
                let app = owner.read(cx);
                (!app.query.trim().is_empty(), app.details_shown())
            });
        let p = Palette::current(cx);
        let now = Instant::now();
        // A drag released away from the header (no drop here) settles too.
        if self.header_drag.is_some() && !cx.has_active_drag() {
            self.settle_header_drag(!cx.reduce_motion(), now);
        }
        // Columns that have just come to rest: the frame settles again who
        // draws the rows, which it did a moment before (`body`).
        let settled = !self.own_rows && self.draws_rows(now, window);
        if self.header_drag.is_some()
            || self.flips.active(now)
            || self.restored.is_some()
            || settled
        {
            window.request_animation_frame();
        }
        let band = self.header_band.clone();
        let strip = self.lifted_strip(now, cx);
        // Column edges show where they can be dragged (`header::edge_probe`).
        let processes = self.page == "processes";
        let guide = processes.then(|| self.restore_wash(now, cx)).flatten();
        let probe = processes.then(|| self.edge_probe(cx));
        // The process header band ends in its own separator row, so the 4 px
        // below the labels are inside it (see `render_th`): no bottom padding.
        // While filtering, the workspace draws the accent separator over that
        // row (`process_header_height`).
        div()
            .id("native-table-header")
            .relative()
            .on_prepaint(move |bounds, _, _| band.set(bounds))
            .children(strip)
            .children(guide)
            .children(probe)
            .on_drag_move(
                cx.listener(|state, event: &DragMoveEvent<HeaderPayload>, window, cx| {
                    Self::follow_header(state, event, window, cx)
                }),
            )
            .on_drop(cx.listener(|state, _: &HeaderPayload, _, cx| {
                let animate = !cx.reduce_motion();
                state
                    .delegate_mut()
                    .settle_header_drag(animate, Instant::now());
                cx.notify();
            }))
            .when(self.page == "processes", |d| {
                let owner = self.owner.clone();
                d.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    cx.stop_propagation();
                    let owner = owner.clone();
                    let at = event.position;
                    window.defer(cx, move |window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            // The column under the pointer, for its own items.
                            let column = this
                                .header_bounds
                                .borrow()
                                .iter()
                                .find(|(_, bounds)| bounds.contains(&at))
                                .map(|(key, _)| key.clone());
                            this.process_header_menu(column, None, window, cx)
                        });
                    });
                })
            })
            // The process columns' edges in the header are the rows' own:
            // the rows have no inset, so neither does the header (the line
            // on an edge and a dragged column's strip are drawn by them).
            .when(!processes, |d| d.px(px(ROW_INSET)))
            .pt(px(4.))
            .when(filtered.is_none(), |d| d.pb(px(4.)))
            .when_some(filtered.filter(|(on, _)| *on), |d, (_, details)| {
                d.bg(p.accent.opacity(0.08))
                    .rounded_tl(px(7.))
                    .when(!details, |d| d.rounded_tr(px(7.)))
            })
    }
    /// The space after the last column: the columns leave room for the
    /// header's insets and the scrollbar gutter (see `configure`), and with the
    /// library's 12 px default here the header would scroll sideways by 4 px
    /// even when the columns fit, showing a horizontal thumb.
    fn render_last_empty_col(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().w(px(ROW_INSET * 2.)).h_full().flex_shrink_0()
    }
    fn render_empty(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // The rows GoodGood draws, where the component has none of its own.
        if self.own_rows
            && !self.rows.is_empty()
            && let Some(body) = &self.body
        {
            return body::TableBody::element(body);
        }
        let p = Palette::current(cx);
        let owner = self.owner.clone();
        let (message, clear) = self
            .owner
            .upgrade()
            .map(|owner| owner.read(cx).empty_message())
            .unwrap_or_default();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(p.muted)
            .child(message)
            .when_some(clear, |d, text| {
                d.child(
                    Button::new("table-clear-filter")
                        .px_3()
                        .h(px(32.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.control)
                        .text_color(p.ink)
                        .hover(move |s| s.bg(p.hover))
                        .child(text)
                        .on_click(move |_, window, cx| {
                            let owner = owner.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if matches!(this.page.as_str(), "processes" | "network") {
                                        this.prefs.set(visibility::preference(&this.page), false);
                                    }
                                    this.preference("clearSearch", Value::Null, window, cx);
                                    let page = this.page.clone();
                                    this.clear_filters(&page, cx);
                                });
                            });
                        }),
                )
            })
            .into_any_element()
    }
    fn render_th(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let field = &self.fields[index];
        let p = Palette::current(cx);
        let end = field.end;
        // Process headers: the interface's 4 px cell padding inside its 4 px
        // header padding below the label, which the header band leaves out.
        let processes = self.page == "processes";
        let filter = self.header_filter(index, cx);
        // The table keeps its own inset at the right of a header's content
        // (`widths::HEADER_INSET`): a process header leaves out as much of its
        // padding, so its figures end where the cells' do. A filter button
        // takes the end of its header.
        let mut cell = div()
            .size_full()
            .pl(px(CELL_PADDING))
            .pr(px(if processes {
                CELL_PADDING - widths::HEADER_INSET
            } else if filter.is_some() {
                FILTER_BUTTON + 4.
            } else {
                CELL_PADDING
            }))
            .pt(px(4.))
            .pb(px(if processes { 8. } else { 4. }))
            .flex()
            .flex_col()
            .justify_end()
            .when(end, |d| d.items_end())
            .when(!end, |d| d.items_start());
        if self.page != "processes" {
            cell = cell.justify_center();
        }
        if self.page == "processes"
            && let Some(owner) = self.owner.upgrade()
        {
            let app = owner.read(cx);
            let total = self.totals.get(field.key).cloned().unwrap_or_default();
            cell = cell.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(theme::font(15.))
                    .line_height(relative(1.25))
                    .font_family(theme::display_font(cx))
                    .text_color(p.ink)
                    .whitespace_nowrap()
                    .max_w_full()
                    .overflow_hidden()
                    .when(field.key == "name" && !app.query.trim().is_empty(), |d| {
                        let tip = label("processes.filtered");
                        d.child(
                            div()
                                .id("filter-mark")
                                .flex()
                                .flex_shrink_0()
                                .child(icon("FilterIcon", p.accent).size(px(13.)))
                                .tooltip(move |window, cx| {
                                    widgets::tooltip(tip.clone(), window, cx)
                                }),
                        )
                    })
                    .child(raised_brackets(total, theme::font(15.))),
            );
        }
        let owner = self.owner.clone();
        let key = field.key.to_owned();
        let sort = owner
            .upgrade()
            .map(|owner| {
                let app = owner.read(cx);
                (app.sort == key, app.descending, app.held_order)
            })
            .unwrap_or_default();
        let label = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .min_w_0()
            .max_w_full()
            .text_size(theme::font(12.))
            .line_height(relative(1.4))
            .when(processes, |d| d.mt(px(1.)))
            .whitespace_nowrap()
            .text_color(if sort.0 { p.ink } else { p.muted })
            .when(sort.0, |d| d.font_weight(theme::LABEL_WEIGHT))
            .child(div().min_w_0().truncate().child(field.label.clone()))
            .when(sort.0 && !sort.2, |d| {
                d.child(
                    icon(if sort.1 { "ChevronDown" } else { "ChevronUp" }, p.ink)
                        .size(px(12.))
                        .flex_shrink_0(),
                )
            })
            // Rows held out of this order (`Desktop::holds_order`): the
            // arrow gives way to a pause mark in the accent until they re-sort.
            .when(sort.0 && sort.2, |d| {
                let tip = theme::label("processes.orderHeld");
                d.child(
                    div()
                        .id("order-held-mark")
                        .flex()
                        .flex_shrink_0()
                        .child(icon("PauseIcon", p.accent).size(px(12.)))
                        .tooltip(move |window, cx| {
                            widgets::wrapping_tooltip(tip.clone().into(), px(320.), window, cx)
                        }),
                )
            });
        let hover = p.hover;
        let press = p.press;
        let header_bounds = owner
            .upgrade()
            .map(|owner| owner.read(cx).header_bounds.clone());
        let measured_key = key.clone();
        // A column the table cannot sort by has a disabled header: no
        // hover or press fill, and a click does nothing (`.th:disabled`).
        let sortable = sortable(&self.page, &key);
        // While a column edge is dragged, the headers it passes over stay
        // quiet: no hover fill and no description.
        let resizing = self.resizing.is_some();
        let button = Button::new(("column-sort", index))
            .size_full()
            .min_w_0()
            .rounded(px(4.))
            .bg(gpui_kit::gpui::transparent_black())
            .on_prepaint(move |bounds, _, _| {
                if let Some(headers) = &header_bounds {
                    headers.borrow_mut().insert(measured_key.clone(), bounds);
                }
            })
            .when(sortable && !resizing, |button| {
                button
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(press))
            })
            .disabled(!sortable)
            .accessibility_label(field.label.clone())
            .when(self.page == "processes" && !resizing, |button| {
                // The memory header's figure is whole-system usage, its rows
                // private working sets: the hint names both.
                let title = theme::label(&if key == "mem" {
                    "processes.memoryScope.header".to_owned()
                } else {
                    format!("processes.column.{key}.title")
                });
                // Wrapped like the cells' tips: some descriptions run to a few sentences.
                button.tooltip(move |window, cx| {
                    widgets::wrapping_tooltip(title.clone().into(), px(420.), window, cx)
                })
            })
            .child(cell.child(label))
            .on_click(move |_, window, cx| {
                let owner = owner.clone();
                let key = key.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |this, cx| this.act(Action::Sort(key), window, cx));
                });
            });
        let header = self.header_cell(index, button, window, cx);
        match filter {
            Some(filter) => div()
                .relative()
                .size_full()
                .child(header)
                .child(filter)
                .into_any_element(),
            None => header,
        }
    }
    fn render_td(
        &mut self,
        row_index: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let content = self.td_content(row_index, column, window, cx);
        self.gliding_cell(column, false, content)
    }
    fn render_tr(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        if std::mem::take(&mut self.near_due) {
            self.near = self.list.as_ref().and_then(|list| {
                self.tips
                    .row_under(list, ROW_HEIGHT, self.rows.len(), window)
                    // Under a held heading, the row is out of sight.
                    .filter(|_| !self.group_view.covers(list, window))
            });
        }
        let p = Palette::current(cx);
        let row = &self.rows[index];
        let tint = self
            .group_view
            .tone(index)
            .map(|tone| tone.color(&p).opacity(groups::HEADING_TINT))
            .or_else(|| {
                (self.page == "network" && row.section.is_some())
                    .then(|| p.accent.opacity(groups::HEADING_TINT))
            });
        let (selected, emphasis, fresh, searching) = self
            .owner
            .upgrade()
            .map(|owner| {
                let app = owner.read(cx);
                (
                    app.selected
                        .get(&self.page)
                        .is_some_and(|key| *key == row.key),
                    (self.page == "processes")
                        .then(|| app.row_emphasis(row, !cx.reduce_motion()))
                        .flatten(),
                    self.page == "network" && app.is_fresh_connection(row),
                    !app.query.trim().is_empty(),
                )
            })
            .unwrap_or_default();
        let exited = row.section.is_none()
            && !row.members.is_empty()
            && row.members.iter().all(|member| boolean(member, "exited"));
        // A heading cannot fold while a search shows every match; its row says so.
        let locked = (row.section.is_some() && searching && self.is_near(index))
            .then(|| label("processes.sectionSearching"));
        // Pinned rows lead the list; a line under the last one ends them.
        let last_pinned = row.pinned && self.rows.get(index + 1).is_some_and(|next| !next.pinned);
        // A double-click folds a group (the table reports the first, click
        // count 2). Another double-click right after it arrives as clicks 3 and
        // 4 within the system's double-click time and would be lost until that
        // time passed: every completed pair folds again. A category heading
        // folds on every press instead (its select event), as the interface's
        // `onClick`: no pair folds it again.
        let refold =
            (self.page == "processes" && row.expandable && row.section.is_none()).then(|| {
                let owner = self.owner.clone();
                let key = row.key.clone();
                move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let count = event.click_count();
                    if count >= 4 && count.is_multiple_of(2) {
                        let owner = owner.clone();
                        let key = key.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = owner
                                .update(cx, |this, cx| this.act(Action::Fold(key), window, cx));
                        });
                    }
                }
            });
        let tr = div()
            .id(("native-row", index))
            .relative()
            .border_b_0()
            .rounded(px(4.));
        let tr = match locked {
            Some(hint) => self
                .tips
                .target(tr, tips::id((&self.page, &row.key, "row")), hint),
            None => tr,
        };
        tr.when_some(refold, |d, refold| d.on_click(refold))
            // A group's heading in its colour (`groups`).
            .when_some(tint, |d, tint| d.bg(tint))
            .when(fresh, |d| d.bg(p.network.opacity(0.15)))
            .when(row.highlight, |d| d.bg(p.accent.opacity(0.10)))
            .when_some(emphasis, |d, (kind, alpha)| {
                let color = match kind {
                    activity::Kind::New => p.good,
                    activity::Kind::Exited => p.danger,
                };
                if !cx.reduce_motion() {
                    window.request_animation_frame();
                }
                d.bg(color.opacity(0.18 * alpha))
            })
            .when(exited, |d| d.opacity(0.6))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded(px(2.))
                        .bg(p.accent),
                )
            })
            .when(last_pinned, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .right(px(8.))
                        .bottom(px(-1.))
                        .h(px(1.))
                        .bg(p.stroke_strong),
                )
            })
    }
    // Row menus open from the desktop (see `RightClickedRow`), where submenus can nest.
    fn context_menu(
        &mut self,
        _index: usize,
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        menu
    }
}
/// Shows the desktop's selection in the table without the side effects of a
/// click: no select event back to the desktop (which would toggle it off) and no
/// scroll to the row, which would pull the list back whenever rows reorder.
fn mirror_selection(
    state: &mut TableState<NativeTable>,
    index: usize,
    cx: &mut Context<TableState<NativeTable>>,
) {
    state.delegate_mut().echo = Some(index);
    state.set_selected_row(index, cx);
    state
        .vertical_scroll_handle
        .0
        .borrow_mut()
        .deferred_scroll_to_item = None;
}
/// How often, at most, the samples build the list the column widths
/// measure again (`WidthRows`). Rows on screen widen a column with each
/// sample in between, so only rows scrolled away, folded or left out by a
/// search wait for it.
pub(super) const WIDTH_ROWS_EVERY: Duration = Duration::from_secs(5);
pub(in crate::frontend) use widths::WidthRow;
/// The process list as the automatic column widths measure it: every group
/// open and nothing searched, so that searching or folding a group leaves
/// the widths as they are. Each row keeps only what the widths read of it
/// (`WidthRow`). Built again with another view, grouping, column choice
/// or language, and from the samples now and then; the rows shown can only
/// widen a column in between (`widths::AutoWidths::apply`).
pub(in crate::frontend) struct WidthRows {
    rows: Arc<Vec<WidthRow>>,
    shape: WidthShape,
    built: Instant,
}
/// What the measured list depends on besides the sample: the view, the
/// category headings of the name order, grouping by user, the columns
/// chosen and the language.
#[derive(PartialEq)]
struct WidthShape {
    view: String,
    sections: bool,
    users: model::UserGrouping,
    columns: Vec<String>,
    pinned: Vec<String>,
    pinned_only: bool,
    conditions: conditions::Conditions,
    rules: Vec<String>,
    locale: goodgood_core::i18n::Locale,
}
/// What the measured list is built from besides the sample, taken on the
/// UI thread for a build that may run off it.
pub(in crate::frontend) struct WidthSource {
    shape: WidthShape,
    sort: String,
    hosted: HashMap<u64, Vec<String>>,
    visibility: Option<visibility::Rules>,
    columns: columns::Preferences,
    pinned: HashSet<String>,
    conditions: conditions::Conditions,
    rules: Vec<String>,
    bits: bool,
}
impl WidthSource {
    /// The rows of `snapshot`'s processes with every group open and nothing
    /// searched (`model::ProcessOptions::open`), as the widths read them.
    pub(in crate::frontend) fn build(self, snapshot: &Value) -> WidthRows {
        let none = HashSet::new();
        let users = model::UserGroups::grouping(values(&snapshot["sessions"]), self.shape.users);
        let matcher = conditions::Matcher::new(&self.conditions, self.rules.clone());
        let rows = model::process_rows(
            values(&snapshot["processes"]),
            model::ProcessOptions {
                mode: &self.shape.view,
                query: "",
                sort: &self.sort,
                descending: false,
                expanded: &none,
                tree_expanded: &none,
                tree_folded: &none,
                tree_depth: 0,
                subtree_sums: false,
                sections: &none,
                hosted: &self.hosted,
                visibility: self.visibility.as_ref(),
                users: users.as_ref(),
                user_folds: &none,
                pinned: &self.pinned,
                pinned_only: self.shape.pinned_only,
                conditions: Some(&matcher),
                open: true,
            },
        );
        let fields = process_fields(&self.columns, columns::Sources::of(snapshot));
        WidthRows {
            rows: Arc::new(
                rows.iter()
                    .map(|row| WidthRow::of(row, &fields, self.bits))
                    .collect(),
            ),
            shape: self.shape,
            built: Instant::now(),
        }
    }
}
/// How far the brackets in a process header's figures are raised, in em.
/// The display font has no case-sensitive forms: its brackets reach below
/// the baseline as they do around lowercase text, and hang under the
/// figures and the Korean text between them. Raised, they centre on both.
const BRACKET_RAISE: f32 = 0.08;
/// `text` set in `size` with its brackets raised (`BRACKET_RAISE`).
fn raised_brackets(text: String, size: Pixels) -> AnyElement {
    if !text.contains(['(', ')']) {
        return text.into_any_element();
    }
    let mut row = div().flex();
    let mut start = 0;
    for (at, bracket) in text.match_indices(['(', ')']) {
        if start < at {
            row = row.child(text[start..at].to_owned());
        }
        row = row.child(
            div()
                .relative()
                .top(-size * BRACKET_RAISE)
                .child(bracket.to_owned()),
        );
        start = at + bracket.len();
    }
    if start < text.len() {
        row = row.child(text[start..].to_owned());
    }
    row.into_any_element()
}
/// The note and pin of the row marked `key`.
fn row_mark(marks: &Value, key: &str) -> (Option<String>, bool) {
    (
        marks[key]["note"].as_str().map(str::to_owned),
        boolean(&marks[key], "pinned"),
    )
}
/// The icon a row shows: a WebView's host application's, else its own.
/// The interface's preference: whether the pointer over the process list
/// holds its order (on unless turned off).
pub(in crate::frontend) const HOLD_ORDER: &str = "holdOrderOnHover";
impl Desktop {
    /// Whether the process list holds its order: the pointer is over it (as
    /// `HOLD_ORDER` allows), or a menu or dialog is open. Its rows keep their
    /// places while samples arrive and groups fold or unfold, until neither holds.
    pub(in crate::frontend) fn holds_order(&self) -> bool {
        (self.pointer_in_table && self.hover_holds_order())
            || self.modal.is_some()
            || self.popup.is_some()
    }
    /// Whether the pointer over the process list holds its order (`HOLD_ORDER`).
    pub(in crate::frontend) fn hover_holds_order(&self) -> bool {
        self.prefs.get(HOLD_ORDER, true)
    }
    pub(in crate::frontend) fn rebuild_rows(&mut self, hold: bool, cx: &mut Context<Self>) {
        self.rebuild_rows_prepared(hold, None, cx);
    }
    pub(in crate::frontend) fn rebuild_rows_prepared(
        &mut self,
        hold: bool,
        prepared: Option<Vec<Row>>,
        cx: &mut Context<Self>,
    ) {
        if self.page == "network" && self.network_view != "connections" {
            // The captured traffic has its own list on the connections page.
            cx.notify();
            return;
        }
        let started = Instant::now();
        let mut rows = if let Some(rows) = prepared {
            rows
        } else if self.page == "processes" {
            let users = self.user_groups();
            let visibility = self.visibility_rules("processes");
            let hosted = self.hosted_services();
            let pinned = self.process_pins();
            let conditions_state = conditions::Conditions::load(&self.prefs);
            let rules = conditions::rules_from_data(&self.data);
            let matcher = conditions::Matcher::new(&conditions_state, rules);
            let options = model::ProcessOptions {
                mode: &self.view,
                query: &self.query,
                sort: &self.sort,
                descending: self.descending,
                expanded: &self.expanded,
                tree_expanded: &self.tree_expanded,
                tree_folded: &self.tree_folded,
                tree_depth: model::tree_depth(
                    &self.prefs.get::<String>(model::TREE_DEPTH, "off".into()),
                ),
                subtree_sums: self.prefs.get::<bool>(model::TREE_SUBTREE_SUM, true),
                sections: &self.sections,
                hosted: &hosted,
                visibility: visibility.as_ref(),
                users: users.as_ref(),
                user_folds: &self.user_folds,
                pinned: &pinned,
                pinned_only: self.pinned_only(),
                conditions: Some(&matcher),
                open: false,
            };
            if self.activity.exited_is_empty() {
                model::process_rows(values(&self.snapshot["processes"]), options)
            } else {
                let mut processes = values(&self.snapshot["processes"]).to_vec();
                processes.extend(self.activity.exited_values().cloned());
                model::process_rows(&processes, options)
            }
        } else if self.page == "devices" && self.devices.view == "tree" {
            self.devices_tree_rows()
        } else {
            let page = self.page.clone();
            let spec = self.list_spec(&page, first_column(&page));
            if page == "network" {
                let (source, owners) = self.connection_source();
                lists::list_rows(
                    &spec,
                    source.as_deref().map(values).unwrap_or_default(),
                    &owners,
                )
            } else {
                let items;
                let source = match page.as_str() {
                    "services" | "startup" => self.data.get(&page).map(values),
                    // The rows of the engine's last read.
                    "containers" => self.data.get(&page).map(|read| values(&read["containers"])),
                    "audit" => {
                        items = self.audit_rows();
                        Some(items.as_slice())
                    }
                    "devices" => {
                        items = self.devices.row_values();
                        Some(items.as_slice())
                    }
                    _ => None,
                };
                lists::list_rows(&spec, source.unwrap_or_default(), &HashMap::new())
            }
        };
        // The other lists come with their marks, pinned rows first.
        if self.page == "processes" {
            self.mark_rows(&mut rows);
            // A search, a fold or another order leaves the measured list as
            // it is; another view or grouping builds it again.
            self.refresh_width_rows(None, cx);
        }
        if hold && self.page == "processes" {
            let order: HashMap<_, _> = self
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| (&r.key, i))
                .collect();
            // Rows keep their places; a new row follows the row it comes after in
            // the fresh order, so it stays in its category instead of dropping to the end.
            let fresh: Vec<String> = rows.iter().map(|r| r.key.clone()).collect();
            let mut place = -1.;
            let mut keyed: Vec<(f64, Row)> = rows
                .into_iter()
                .map(|row| {
                    place = match order.get(&row.key) {
                        Some(&index) => index as f64,
                        None => place + 1e-6,
                    };
                    (place, row)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            rows = keyed.into_iter().map(|(_, row)| row).collect();
            self.held_order = !rows.iter().map(|r| &r.key).eq(fresh.iter());
        } else {
            self.held_order = false;
        }
        let rows = Arc::new(rows);
        self.install_rows(rows.clone(), cx);
        if self.page == "network" {
            self.keep_connection_rows(rows);
        }
        super::trace_work(
            "rows",
            Some(&format!("{} {}", self.page, self.rows.len())),
            started,
        );
        let elapsed = started.elapsed().as_micros() as u64;
        self.work.rows_us += elapsed;
        self.work.rows_max_us = self.work.rows_max_us.max(elapsed);
        self.work.row_builds += 1;
    }
    /// Gives process rows the note and pin of their row marks.
    fn mark_rows(&self, rows: &mut [Row]) {
        let marks = self.marks();
        for row in rows {
            if let Some(key) = &row.mark_key {
                (row.note, row.pinned) = row_mark(&marks, key);
            }
        }
    }
    /// What the process list measured for the column widths depends on
    /// besides the sample.
    fn width_shape(
        &self,
        columns: &columns::Preferences,
        pinned: &HashSet<String>,
        conditions: &conditions::Conditions,
        rules: &[String],
    ) -> WidthShape {
        let mut keys = columns.selected.clone();
        keys.sort();
        let mut pinned_keys: Vec<String> = pinned.iter().cloned().collect();
        pinned_keys.sort();
        WidthShape {
            view: self.view.clone(),
            sections: self.sort == "name",
            users: self.user_grouping(),
            columns: keys,
            pinned: pinned_keys,
            pinned_only: self.pinned_only(),
            conditions: conditions.clone(),
            rules: rules.to_vec(),
            locale: goodgood_core::i18n::locale(),
        }
    }
    /// What to build the process list measured for the column widths from,
    /// if it is to be built again: there is none, or the list takes another
    /// shape; with a new sample, also once it is `older` than that. Only
    /// while the process page sizes its columns automatically, and no build
    /// is under way.
    pub(in crate::frontend) fn width_source(&self, older: Option<Duration>) -> Option<WidthSource> {
        if self.page != "processes" || self.width_pending {
            return None;
        }
        let columns = columns::Preferences::load(&self.prefs);
        if !columns.auto_width {
            return None;
        }
        let pinned = pins::current_keys(&self.prefs, &self.data);
        let conditions = conditions::Conditions::load(&self.prefs);
        let rules = conditions::rules_from_data(&self.data);
        let shape = self.width_shape(&columns, &pinned, &conditions, &rules);
        let due = self.width_rows.as_ref().is_none_or(|built| {
            built.rows.is_empty()
                || built.shape != shape
                || older.is_some_and(|older| built.built.elapsed() >= older)
        });
        due.then(|| WidthSource {
            shape,
            sort: self.sort.clone(),
            hosted: self.hosted_services(),
            visibility: self.visibility_rules("processes"),
            columns,
            pinned,
            conditions,
            rules,
            bits: self.prefs.get::<String>("netUnit", "bytes".into()) == "bits",
        })
    }
    /// Keeps `built` as the list the column widths measure, with the row marks.
    pub(in crate::frontend) fn keep_width_rows(&mut self, mut built: WidthRows) {
        if let Some(rows) = Arc::get_mut(&mut built.rows) {
            let marks = self.marks();
            for row in rows {
                if let Some(key) = &row.mark_key {
                    (row.note, row.pinned) = row_mark(&marks, key);
                }
            }
        }
        self.width_rows = Some(built);
    }
    /// Builds the list the column widths measure again if it is due
    /// (`width_source`): off the UI thread from the latest sample, the
    /// widths keeping the list they have until it is done. Test samples
    /// have no such source and build it here.
    pub(in crate::frontend) fn refresh_width_rows(
        &mut self,
        older: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.width_source(older) else {
            return;
        };
        let latest = if self.options.fixture.is_none() {
            self.host.state::<crate::Latest>().0.read().unwrap().clone()
        } else {
            None
        };
        let Some(snapshot) = latest else {
            let built = source.build(&self.snapshot);
            self.keep_width_rows(built);
            return;
        };
        self.width_pending = true;
        let task = cx.background_executor().spawn(async move {
            let model = serde_json::to_value(snapshot.as_ref()).expect("snapshot model");
            source.build(&model)
        });
        cx.spawn(async move |this, cx| {
            let built = task.await;
            let _ = this.update(cx, |this, cx| {
                this.width_pending = false;
                this.keep_width_rows(built);
                if this.page == "processes" {
                    this.configure_table(cx);
                }
            });
        })
        .detach();
    }
    /// Shows `rows` on the current page's table.
    pub(in crate::frontend) fn install_rows(
        &mut self,
        rows: Arc<Vec<Row>>,
        cx: &mut Context<Self>,
    ) {
        self.rows_epoch = self.rows_epoch.wrapping_add(1);
        if rows.len() != self.rows.len() {
            self.list
                .reset_with_uniform_height(rows.len(), px(ROW_HEIGHT));
        }
        let previous_rows = std::mem::replace(&mut self.rows, rows);
        self.configure_table(cx);
        // Retain old rows until delegates release them, then reclaim the value trees off-thread.
        if !previous_rows.is_empty() {
            cx.background_executor()
                .spawn(async move { drop(previous_rows) })
                .detach();
        }
    }
    /// Lays the current page's table out for its rows and the column widths.
    pub(in crate::frontend) fn configure_table(&mut self, cx: &mut Context<Self>) {
        // Apply data before rendering. Updating TableState from table_view
        // invalidates its parent during paint and rebuilds Desktop twice per sample.
        if let Some(table) = &self.table {
            let rows = self.rows.clone();
            let page = self.page.clone();
            let sources = columns::Sources::of(&self.snapshot);
            let sort = (self.sort.as_str(), self.descending);
            let column_preferences = columns::Preferences::load(&self.prefs);
            let totals = self.process_column_totals(&column_preferences);
            let bits = self.prefs.get::<String>("netUnit", "bytes".into()) == "bits";
            let scope = (self.view.as_str(), self.query.as_str());
            let thresholds = self.thresholds();
            let memory_total = number(&self.snapshot["system"], "memTotal");
            let measured = self.width_rows.as_ref().map(|built| built.rows.clone());
            let selected = self
                .selected
                .get(&page)
                .and_then(|key| rows.iter().position(|row| &row.key == key));
            let multi = Arc::new(self.process_multi.clone());
            table.update(cx, |state, cx| {
                let available = state.delegate().available;
                if available <= px(0.) {
                    return;
                }
                state.delegate_mut().multi_selected = multi;
                if state.delegate_mut().configure(
                    &page,
                    rows,
                    sources,
                    TableLayout {
                        available,
                        columns: &column_preferences,
                        totals,
                        bits,
                        scope,
                        thresholds: &thresholds,
                        memory_total,
                        measured,
                    },
                    sort,
                    cx,
                ) {
                    state.refresh(cx);
                }
                if selected != state.selected_row() {
                    if let Some(index) = selected {
                        mirror_selection(state, index, cx);
                    } else {
                        state.clear_selection(cx);
                    }
                }
                cx.notify();
            });
        }
        if let Some(frame) = &self.table_frame {
            frame.update(cx, |_, cx| cx.notify());
        }
    }
    /// The list's vertical scrollbar for a page that draws it beside the table:
    /// the process page, whose list is drawn narrower than it is laid out while
    /// the details pane opens or closes.
    pub(in crate::frontend) fn table_scrollbar(&self, cx: &App) -> Option<scrollbar::Scrollbar> {
        let table = self.table.as_ref()?;
        let rows = table
            .read(cx)
            .vertical_scroll_handle
            .0
            .borrow()
            .base_handle
            .clone();
        Some(
            scrollbar::scrollbar("table-scrollbar", &rows, self.palette.dark)
                .view(table.entity_id()),
        )
    }
    /// Where the list draws the row at `index`, scrolled as it is: where a
    /// test presses on it (see `Tips::row_under` for the same measure).
    pub(in crate::frontend) fn row_bounds(&self, index: usize, cx: &App) -> Option<Bounds<Pixels>> {
        let list = self.table.as_ref()?.read(cx).delegate().list.clone()?;
        let viewport = list.bounds();
        (index < self.rows.len()).then(|| {
            Bounds::new(
                point(
                    viewport.left(),
                    viewport.top() + list.offset().y + px(ROW_HEIGHT * index as f32),
                ),
                size(viewport.size.width, px(ROW_HEIGHT)),
            )
        })
    }
    pub(in crate::frontend) fn table_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.table.is_none() {
            let owner = cx.entity().downgrade();
            let tips = self.tips.clone();
            let table = cx.new(|cx| {
                let mut state = TableState::new(NativeTable::new(owner, tips), window, cx)
                    .col_selectable(false)
                    .sortable(false)
                    // Process headers are dragged by the table itself (`HeaderDrag`).
                    .col_movable(false);
                let list = state.vertical_scroll_handle.0.borrow().base_handle.clone();
                let horizontal = state.horizontal_scroll_handle.as_ref().clone();
                // A wheel glide draws only the table frame (the nearest cached
                // view around the rows) in each frame; the regions and the
                // desktop around it replay. What reads the offsets outside
                // the frame asks for its own frames (`scrollbar::Scrollbar`).
                list.isolate_glides();
                horizontal.isolate_glides();
                state.delegate_mut().vertical = Some(state.vertical_scroll_handle.clone());
                state.delegate_mut().list = Some(list);
                state.delegate_mut().horizontal = Some(horizontal);
                state
            });
            self.subscriptions.push(cx.subscribe_in(
                &table,
                window,
                |this, source, event, window, cx| match event {
                    TableEvent::MoveColumn(_, to) => {
                        let state = source.read(cx);
                        if state.delegate().page != "processes" {
                            return;
                        }
                        let fields = &state.delegate().fields;
                        let Some(moved) = fields.get(*to) else {
                            return;
                        };
                        let mut preferences = columns::Preferences::load(&this.prefs);
                        if preferences
                            .move_before(moved.key, fields.get(to + 1).map(|field| field.key))
                        {
                            this.set_process_columns(preferences, cx);
                        }
                    }
                    TableEvent::ColumnWidthsChanged(widths) => {
                        let source = source.read(cx);
                        let delegate = source.delegate();
                        // Not a drag: a double-click just fitted a column.
                        if delegate.page != "processes" || delegate.edge_fitted.is_some() {
                            return;
                        }
                        let mut preferences = columns::Preferences::load(&this.prefs);
                        for ((field, column), width) in
                            delegate.fields.iter().zip(&delegate.columns).zip(widths)
                        {
                            let width = f32::from(*width).clamp(48., 1200.);
                            if !preferences.auto_width {
                                preferences.widths.insert(field.key.into(), width);
                            } else if (f32::from(column.width) - width).abs() >= 0.5 {
                                // Only the column dragged: the others keep
                                // following their contents.
                                preferences.overrides.insert(field.key.into(), width);
                            }
                        }
                        this.prefs.set(columns::PREFERENCE, preferences);
                        cx.notify();
                    }
                    TableEvent::SelectRow(index) => {
                        let (echo, modifiers) =
                            this.table
                                .as_ref()
                                .map_or((false, (false, false)), |table| {
                                    table.update(cx, |state, _| {
                                        let echo = state.delegate_mut().echo.take() == Some(*index);
                                        let modifiers =
                                            std::mem::take(&mut state.delegate_mut().row_click);
                                        (echo, modifiers)
                                    })
                                });
                        if echo {
                            return;
                        }
                        if let Some(row) = this.rows.get(*index).cloned() {
                            if row.section.is_some() {
                                this.act(Action::Fold(row.key.clone()), window, cx);
                                this.sync_table_selection(cx);
                            } else if this.page == "processes" && (modifiers.0 || modifiers.1) {
                                this.act(
                                    Action::MultiSelect(row.key.clone(), modifiers.0, modifiers.1),
                                    window,
                                    cx,
                                );
                            } else {
                                this.act(Action::Select(row.key.clone()), window, cx);
                            }
                        }
                    }
                    TableEvent::DoubleClickedRow(index) => {
                        if let Some(row) = this.rows.get(*index) {
                            let row = row.clone();
                            if matches!(this.page.as_str(), "network" | "containers")
                                && row.section.is_some()
                            {
                                // The heading folded on the first click already.
                            } else if this.page == "processes"
                                || (this.page == "devices" && this.devices.view == "tree")
                            {
                                // A heading already folded on this press (`SelectRow`).
                                if row.expandable && row.section.is_none() {
                                    this.act(Action::Fold(row.key.clone()), window, cx);
                                }
                            } else {
                                this.activate_row(&row, window, cx);
                            }
                        }
                    }
                    TableEvent::RightClickedRow(Some(index)) => {
                        this.open_row_menu(*index, window, cx);
                    }
                    TableEvent::ClearSelection => {
                        // A selection the current filter or folding hides stays
                        // selected; only clearing a visible row deselects it.
                        if this
                            .selected
                            .get(&this.page)
                            .is_some_and(|key| this.rows.iter().any(|row| &row.key == key))
                        {
                            this.selected.remove(&this.page);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            ));
            let body = cx.new(|_| body::TableBody::new(table.downgrade()));
            table.update(cx, |state, _| state.delegate_mut().body = Some(body));
            self.table = Some(table);
            let state = self.table.as_ref().expect("table created").clone();
            self.table_frame = Some(cx.new(|_| TableFrame { state }));
            self.tables.insert(
                self.page.clone(),
                (
                    self.table.as_ref().unwrap().clone(),
                    self.table_frame.as_ref().unwrap().clone(),
                ),
            );
        }
        let table = self.table.as_ref().expect("table initialized").clone();
        let rows = self.rows.clone();
        let page = self.page.clone();
        let sources = columns::Sources::of(&self.snapshot);
        let sort = (self.sort.as_str(), self.descending);
        let column_preferences = columns::Preferences::load(&self.prefs);
        let bits = self.prefs.get::<String>("netUnit", "bytes".into()) == "bits";
        let scope = (self.view.as_str(), self.query.as_str());
        let thresholds = self.thresholds();
        let memory_total = number(&self.snapshot["system"], "memTotal");
        let measured = self.width_rows.as_ref().map(|built| built.rows.clone());
        let available = window.viewport_size().width
            - px(24.)
            - px(if self.page == "processes" && self.details_shown() {
                self.details_display_width(window)
            } else if self.page == "audit" {
                self.audit_pane_width(window)
            } else if self.page == "devices" {
                self.devices_pane_width(window)
            } else {
                0.
            })
            - px(if self.nav_top {
                0.
            } else {
                self.side_nav_width()
            });
        let selected = self
            .selected
            .get(&page)
            .and_then(|key| rows.iter().position(|r| &r.key == key));
        // Whether the table is laid out anew. The column totals read every
        // process and only that uses them: a frame that scrolls the list or
        // moves a highlight leaves them alone.
        let stale = {
            let state = table.read(cx);
            let delegate = state.delegate();
            !Arc::ptr_eq(&delegate.rows, &rows)
                || delegate.available != available
                || (page == "processes" && delegate.process_columns != column_preferences)
                || delegate.font_size != theme::font(12.)
                || delegate.font_family != cx.theme().font_family
                || delegate.bits != bits
                || delegate.thresholds != thresholds
                || delegate.memory_total.to_bits() != memory_total.to_bits()
                || delegate.locale != goodgood_core::i18n::locale()
        };
        let totals = if stale {
            self.process_column_totals(&column_preferences)
        } else {
            HashMap::new()
        };
        let changed = table.update(cx, |state, cx| {
            let mut changed = false;
            // A column dragged to a width is drawn at it already: a glide to
            // the saved width starts there, not where the drag began.
            if !cx.has_active_drag() {
                for index in 0..state.delegate().columns.len() {
                    if let Some(width) = state.col_width(index) {
                        state.delegate_mut().columns[index].width = width;
                    }
                }
            }
            if stale {
                if state.delegate_mut().configure(
                    &page,
                    rows,
                    sources,
                    TableLayout {
                        available,
                        columns: &column_preferences,
                        totals,
                        bits,
                        scope,
                        thresholds: &thresholds,
                        memory_total,
                        measured,
                    },
                    sort,
                    cx,
                ) {
                    state.refresh(cx);
                }
                changed = true;
            }
            if selected != state.selected_row() {
                changed = true;
                if let Some(index) = selected {
                    mirror_selection(state, index, cx);
                } else {
                    state.clear_selection(cx);
                }
            }
            if changed {
                cx.notify();
            }
            changed
        });
        if changed && let Some(frame) = &self.table_frame {
            frame.update(cx, |_, cx| cx.notify());
        }
        let tips = self.tips.clone();
        div()
            .id("table-region")
            .size_full()
            // A row under the pointer takes its fill in place: the list does
            // not render for the pointer moving over it. What a row shows for
            // the pointer otherwise asks for its own render (`tips`).
            .hover_fills_in_place()
            .on_hover(cx.listener(|this, hovered, window, cx| {
                this.pointer_in_table = *hovered;
                if !hovered {
                    this.tips.dismiss(window, cx);
                    // Only the process list holds its order under the pointer.
                    if this.page == "processes" {
                        this.rebuild_rows(false, cx);
                    }
                }
                // Outside the list, only the status bar says the order is
                // held: the desktop draws its own tree again. Rows put back
                // in order told the list themselves (`install_rows`).
                window.request_view_redraw(cx.entity_id());
            }))
            // Cell hints follow the pointer here, one listener for the table.
            .on_mouse_move(move |event, window, cx| tips.moved(event, window, cx))
            .child(self.table_touch(cx))
            .child(
                self.table_frame
                    .as_ref()
                    .expect("table frame")
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
            .into_any_element()
    }
    /// Narrows a list by the column filter kept under `preference` and keeps
    /// the choice for the next start; an unknown choice is "all".
    pub(in crate::frontend) fn set_filter(
        &mut self,
        preference: &str,
        choice: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(filter) = all_filters().find(|filter| filter.preference == preference) else {
            return;
        };
        let choice = if filter.offers(choice) {
            choice
        } else {
            filter.default_choice
        };
        self.filters.insert(filter.preference, choice.into());
        self.prefs.set(filter.preference, choice);
        self.rebuild_rows(false, cx);
    }
    /// Sets every column filter of `page`'s list back to its default.
    pub(in crate::frontend) fn clear_filters(&mut self, page: &str, cx: &mut Context<Self>) {
        if page == "audit" {
            self.audit.filters = Default::default();
        }
        if page == "devices" {
            self.devices.kind = "all".into();
            self.devices.bus = "all".into();
            self.devices.status = "all".into();
            self.devices.show_software = true;
        }
        for filter in column_filters(page) {
            self.filters
                .insert(filter.preference, filter.default_choice.into());
            self.prefs.set(filter.preference, filter.default_choice);
        }
        self.rebuild_rows(false, cx);
    }
    /// Whether the page's list can be copied: a list page with a data row.
    pub(in crate::frontend) fn list_copyable(&self) -> bool {
        matches!(
            self.page.as_str(),
            "processes" | "services" | "startup" | "network" | "containers" | "devices"
        ) && self.rows.iter().any(|row| row.section.is_none())
    }
    /// The current list page's columns as the table shows them, and whether
    /// network rates read in bits.
    fn copy_fields(&self) -> (Vec<Field>, bool) {
        let sources = columns::Sources::of(&self.snapshot);
        let fields = if self.page == "processes" {
            process_fields(&columns::Preferences::load(&self.prefs), sources)
        } else {
            fields(&self.page, sources, f32::MAX)
        };
        let bits = self.prefs.get::<String>("netUnit", "bytes".into()) == "bits";
        (fields, bits)
    }
    /// The current page's list as tab-separated text, headers first: the
    /// shown rows with the page's columns as the table prints them. Section
    /// headings are left out; a column that holds nothing for a row stays empty.
    pub(in crate::frontend) fn list_text(&self) -> Option<String> {
        if !self.list_copyable() {
            return None;
        }
        if self.page == "devices" {
            return self.devices_copy_list();
        }
        let (fields, bits) = self.copy_fields();
        let header = fields.iter().map(|field| field.label.clone());
        let rows = self
            .rows
            .iter()
            .filter(|row| row.section.is_none())
            .map(|row| row_line(row, &fields, bits, true));
        Some(
            std::iter::once(header.map(spreadsheet_cell).collect::<Vec<_>>().join("\t"))
                .chain(rows)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
    /// The selected row of the current list page as one tab-separated line
    /// (no header), for Ctrl+C. A heading row has nothing to copy.
    pub(in crate::frontend) fn selected_row_text(&self) -> Option<String> {
        if !self.list_copyable() {
            return None;
        }
        if self.page == "devices" {
            return self.devices_copy_selected();
        }
        let key = self.selected.get(&self.page)?;
        let row = self
            .rows
            .iter()
            .find(|row| &row.key == key && row.section.is_none())?;
        let (fields, bits) = self.copy_fields();
        Some(row_line(row, &fields, bits, false))
    }
    pub(in crate::frontend) fn marks(&self) -> Value {
        self.marks_of(&self.page)
    }
    /// A page's row marks, under the interface's preference.
    pub(in crate::frontend) fn marks_of(&self, page: &str) -> Value {
        self.prefs.get(
            &format!(
                "rowMarks.{}",
                if page == "network" {
                    "connections"
                } else {
                    page
                }
            ),
            json!({}),
        )
    }
    pub(in crate::frontend) fn set_mark(
        &mut self,
        key: &str,
        field: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let mut marks = self.marks();
        if !marks[key].is_object() {
            marks[key] = json!({});
        }
        marks[key][field] = value;
        self.prefs.set(
            &format!(
                "rowMarks.{}",
                if self.page == "network" {
                    "connections"
                } else {
                    &self.page
                }
            ),
            marks,
        );
        self.rebuild_rows(false, cx);
    }
}
/// Case-insensitive comparison that orders digit runs by value, like `Intl.Collator`
/// with `numeric: true`.
impl Desktop {
    fn process_column_totals(&self, preferences: &columns::Preferences) -> HashMap<String, String> {
        if self.page != "processes" {
            return HashMap::new();
        }
        preferences
            .selected
            .iter()
            .map(|key| (key.clone(), self.column_total(key)))
            .collect()
    }
    pub(in crate::frontend) fn process_columns_diagnostics(&self, cx: &App) -> Value {
        let table = self.tables.get("processes").map(|pair| &pair.0);
        let visible=table.map(|table| {
            let state=table.read(cx);
            state.delegate().fields.iter().enumerate().map(|(index,field)|json!({
                "key":field.key,"width":state.col_width(index).map(f32::from),
                "resizable":state.delegate().columns[index].resizable,
                "movable":state.delegate().columns[index].movable,
                "autoWidth":state.delegate().auto_widths.natural.get(field.key).map(|natural|natural.typical),
                "fullWidth":state.delegate().auto_widths.natural.get(field.key).map(|natural|natural.full),
                "gliding":state.delegate().width_glides.contains_key(field.key),
                "bounds":self.header_bounds.borrow().get(field.key).map(|b|[f32::from(b.left()),f32::from(b.top()),f32::from(b.size.width),f32::from(b.size.height)])
            })).collect::<Vec<_>>()
        }).unwrap_or_default();
        let anchors = self
            .ui
            .anchors
            .borrow()
            .iter()
            .filter(|(key, _)| key.starts_with("column-"))
            .map(|(key, b)| {
                (
                    key.to_string(),
                    json!([
                        f32::from(b.left()),
                        f32::from(b.top()),
                        f32::from(b.size.width),
                        f32::from(b.size.height)
                    ]),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let scroll = table.map(|table| {
            let state = table.read(cx);
            let handle = state.horizontal_scroll_handle.as_ref();
            json!({"x":f32::from(handle.offset().x),"maxX":f32::from(handle.max_offset().x),
                "y":f32::from(state.vertical_scroll_handle.0.borrow().base_handle.offset().y)})
        });
        // The groups, the headings held at the top and the name beside the scrollbar.
        let groups = table.map(|table| {
            let delegate = table.read(cx).delegate();
            delegate.group_view.diagnostics(&delegate.rows)
        });
        json!({"preferences":columns::Preferences::load(&self.prefs),"visible":visible,"anchors":anchors,
            "scroll":scroll,"sort":{"key":self.sort,"desc":self.descending},"groups":groups,
            "popup":self.popup.is_some(),"modal":self.modal.as_ref().filter(|modal|modal.kind=="columns").map(|modal|&modal.args)})
    }

    pub(in crate::frontend) fn capture_process_widths(
        &self,
        preferences: &mut columns::Preferences,
        cx: &App,
    ) {
        let table = self
            .tables
            .get("processes")
            .map(|pair| &pair.0)
            .or_else(|| {
                (self.page == "processes")
                    .then_some(self.table.as_ref())
                    .flatten()
            });
        if let Some(table) = table {
            let state = table.read(cx);
            for (index, field) in state.delegate().fields.iter().enumerate() {
                if let Some(width) = state.col_width(index) {
                    preferences
                        .widths
                        .insert(field.key.into(), f32::from(width).clamp(48., 1200.));
                }
            }
        }
    }

    /// Puts the table's own selection back on the selected row (or none), after
    /// a click the desktop did not turn into a selection.
    pub(in crate::frontend) fn sync_table_selection(&self, cx: &mut Context<Self>) {
        let selected = self
            .selected
            .get(&self.page)
            .and_then(|key| self.rows.iter().position(|row| &row.key == key));
        if let Some(table) = &self.table {
            table.update(cx, |state, cx| {
                match selected {
                    Some(index) => mirror_selection(state, index, cx),
                    None => state.clear_selection(cx),
                }
                state.set_right_clicked_row(None, cx);
            });
        }
    }
    /// The running process `pid` in the latest snapshot.
    fn process(&self, pid: u64) -> Option<&Value> {
        values(&self.snapshot["processes"])
            .iter()
            .find(|process| process["pid"].as_u64() == Some(pid))
    }
    /// Display names of the services running in each process, by PID.
    pub(in crate::frontend) fn hosted_services(&self) -> HashMap<u64, Vec<String>> {
        let mut hosted: HashMap<u64, Vec<String>> = HashMap::new();
        for service in self.data.get("services").map(values).unwrap_or_default() {
            if let Some(pid) = service["pid"].as_u64().filter(|pid| *pid != 0) {
                hosted
                    .entry(pid)
                    .or_default()
                    .push(text(service, "displayName").to_owned());
            }
        }
        hosted
    }
    /// The figure above a process column label.
    pub(in crate::frontend) fn column_total(&self, key: &str) -> String {
        let sys = &self.snapshot["system"];
        if sys.is_null() {
            return String::new();
        }
        let processes = values(&self.snapshot["processes"]);
        match key {
            "name" => {
                let total = tr!(
                    "processes.total",
                    count = number(sys, "processCount") as usize
                );
                // With system processes hidden, how many of them the list leaves out.
                let hidden = self.visibility_rules("processes").map_or(0, |rules| {
                    processes
                        .iter()
                        .filter(|process| rules.hides_process(process))
                        .count()
                });
                if hidden == 0 {
                    total
                } else {
                    tr!("processes.totalHidden", total = total, count = hidden)
                }
            }
            "cpu" => format!("{}%", number(sys, "cpu").round()),
            "mem" => format!(
                "{}%",
                (number(sys, "memUsed") / number(sys, "memTotal").max(1.) * 100.).round()
            ),
            "gpu" => {
                let gpus = values(&self.snapshot["hardware"]["gpus"]);
                if gpus.is_empty() {
                    String::new()
                } else {
                    format!(
                        "{}%",
                        gpus.iter()
                            .map(|g| number(g, "util"))
                            .fold(0., f64::max)
                            .round()
                    )
                }
            }
            "io" => theme::bytes(
                number(sys, "ioRead") + number(sys, "ioWrite") + number(sys, "ioOther"),
                true,
            ),
            "diskRead" | "diskWrite" => processes
                .iter()
                .filter_map(|p| p[key].as_f64())
                .reduce(|a, b| a + b)
                .map(|v| {
                    if v < 1. {
                        "0 KB/s".into()
                    } else {
                        theme::bytes(v, true)
                    }
                })
                .unwrap_or_else(|| label("format.missing")),
            "net" => {
                let bits = self.prefs.get::<String>("netUnit", "bytes".into()) == "bits";
                let total = processes
                    .iter()
                    .filter_map(|p| {
                        let sent = model::process_metric(p, "netSent");
                        let received = model::process_metric(p, "netReceived");
                        match (sent, received) {
                            (None, None) => None,
                            (sent, received) => Some(sent.unwrap_or(0.) + received.unwrap_or(0.)),
                        }
                    })
                    .reduce(|a, b| a + b);
                match total {
                    None => label("format.missing"),
                    Some(total) if total < 1. => "0".into(),
                    Some(total) => theme::network(total, bits),
                }
            }
            "threads" => theme::count(number(sys, "threadCount")),
            "handles" => theme::count(number(sys, "handleCount")),
            _ => String::new(),
        }
    }
    /// What an empty table says, and the label of the button that clears its filter.
    pub(in crate::frontend) fn empty_message(&self) -> (String, Option<String>) {
        let query = self.query.trim();
        if matches!(self.page.as_str(), "processes" | "network")
            && self.prefs.get(visibility::preference(&self.page), false)
        {
            return (
                label("processes.visibility.empty"),
                Some(label("processes.visibility.clear")),
            );
        }
        match self.page.as_str() {
            "processes" => (
                tr!("processes.noMatch", query = query),
                Some(label("shell.search.clear")),
            ),
            "services"
                if self
                    .data
                    .get("services")
                    .is_none_or(|s| values(s).is_empty()) =>
            {
                (label("services.loading"), None)
            }
            "services" => (
                label("services.noMatch"),
                Some(label("services.clearFilter")),
            ),
            "startup" if self.data.get("startup").is_none_or(Value::is_null) => {
                (label("startup.loading"), None)
            }
            "startup" => (label("startup.noMatch"), None),
            "containers" => self.containers_empty(),
            "audit" => self.audit_empty(),
            "devices" => self.devices_empty(),
            "network" if self.connections.as_deref().is_none_or(Value::is_null) => {
                (label("connections.loading"), None)
            }
            "network" if self.connection_tab == "closed" && query.is_empty() => {
                (label("connections.closedEmpty"), None)
            }
            "network" => (
                if !query.is_empty() && query.bytes().all(|b| b.is_ascii_digit()) {
                    tr!("connections.noMatchPort", port = query)
                } else {
                    label("connections.noMatch")
                },
                Some(label("connections.clearFilter")),
            ),
            _ => (String::new(), None),
        }
    }
}
/// A table's first column, which orders by name.
pub(super) fn first_column(page: &str) -> &'static str {
    fields(page, columns::Sources::ALL, f32::MAX)
        .first()
        .map(|field| field.key)
        .unwrap_or("name")
}
/// The order a table opens in.
pub(super) fn initial_sort(page: &str) -> (String, bool) {
    match page {
        "services" => ("displayName".into(), false),
        "network" => ("localPort".into(), false),
        "history" => ("cpu".into(), true),
        "audit" => ("id".into(), false),
        "devices" => ("status".into(), false),
        _ => ("name".into(), false),
    }
}
/// The interface's table behind each list and its sortable columns, as (field
/// here, column id there). `tableSort.<table>` keeps the saved preferences's
/// `{"id": column, "desc": bool}`, so both interfaces read the
/// same saved order. Columns the table does not sort by are left out.
type SortColumns = (&'static str, &'static [(&'static str, &'static str)]);
fn sort_columns(page: &str) -> Option<SortColumns> {
    Some(match page {
        "services" => (
            "services",
            &[
                ("displayName", "display"),
                ("name", "name"),
                ("kind", "kind"),
                ("pid", "pid"),
                ("state", "state"),
                ("startType", "start"),
                ("path", "path"),
            ],
        ),
        "startup" => (
            "startup",
            &[
                ("name", "name"),
                ("publisher", "publisher"),
                ("enabled", "state"),
                ("location", "location"),
                ("trigger", "trigger"),
            ],
        ),
        "containers" => (
            "containers",
            &[
                ("name", "name"),
                ("state", "state"),
                ("cpu", "cpu"),
                ("memUsage", "memory"),
                ("netRx", "netRx"),
                ("netTx", "netTx"),
                ("blkRead", "blkRead"),
                ("blkWrite", "blkWrite"),
                ("pids", "pids"),
                ("image", "image"),
                ("created", "created"),
            ],
        ),
        "network" => (
            "connections",
            &[
                ("name", "process"),
                ("pid", "pid"),
                ("protocol", "proto"),
                ("direction", "direction"),
                ("scope", "scope"),
                ("localAddress", "local"),
                ("localPort", "lport"),
                ("remoteAddress", "remote"),
                ("remotePort", "rport"),
                ("service", "service"),
                ("state", "state"),
                ("startedAt", "started"),
                ("endedAt", "ended"),
            ],
        ),
        "devices" => (
            "devices",
            &[
                ("name", "name"),
                ("kind", "kind"),
                ("bus", "bus"),
                ("current", "current"),
                ("maximum", "maximum"),
                ("status", "status"),
            ],
        ),
        "history" => (
            "history",
            &[
                ("name", "name"),
                ("pid", "pid"),
                ("cpu", "cpu"),
                ("mem", "mem"),
                ("io", "io"),
                ("net", "net"),
                ("gpu", "gpu"),
            ],
        ),
        _ => return None,
    })
}
/// Whether `page`'s table sorts by the column `key`; the table disables the
/// headers of the others (a column without `sortValue`).
pub(super) fn sortable(page: &str, key: &str) -> bool {
    if page == "processes" {
        return columns::definition(key).is_some();
    }
    sort_columns(page).is_none_or(|(_, columns)| columns.iter().any(|(field, _)| *field == key))
}
/// A saved `tableSort.<table>` value as a sort of `page`, if it names one of
/// the table's sortable columns (the interface's validator).
fn restore_sort(page: &str, saved: &Value) -> Option<(String, bool)> {
    let (_, columns) = sort_columns(page)?;
    let id = saved["id"].as_str()?;
    let descending = saved["desc"].as_bool()?;
    columns
        .iter()
        .find(|(_, column)| *column == id)
        .map(|(field, _)| ((*field).to_owned(), descending))
}
/// The order a list opens in after a restart: the saved one, else the default.
pub(super) fn saved_sort(page: &str, prefs: &prefs::Prefs) -> (String, bool) {
    sort_columns(page)
        .and_then(|(table, _)| {
            restore_sort(page, &prefs.get(&format!("tableSort.{table}"), Value::Null))
        })
        .unwrap_or_else(|| initial_sort(page))
}
/// The preference that keeps a sort of `page`, and its value.
pub(super) fn sort_preference(page: &str, key: &str, descending: bool) -> Option<(String, Value)> {
    if page == "processes" {
        return Some(("sort".into(), json!({"key":key,"desc":descending})));
    }
    let (table, columns) = sort_columns(page)?;
    let (_, column) = columns.iter().find(|(field, _)| *field == key)?;
    Some((
        format!("tableSort.{table}"),
        json!({"id":column,"desc":descending}),
    ))
}
/// A filter in a list column's header, as a spreadsheet's column filter: the
/// column, the interface's preference that keeps the choice, and each choice
/// with its label. A list's filters narrow it together.
pub(super) struct ColumnFilter {
    pub column: &'static str,
    pub preference: &'static str,
    /// The choice in force when none is saved; usually "all".
    pub default_choice: &'static str,
    /// The first choice, "all", leaves the list whole.
    pub choices: &'static [(&'static str, &'static str)],
}
impl ColumnFilter {
    pub(super) fn offers(&self, choice: &str) -> bool {
        self.choices.iter().any(|(offered, _)| *offered == choice)
    }
    /// The key its header button's menu hangs from.
    pub(super) fn anchor(&self) -> String {
        format!("{COLUMN_FILTER}.{}", self.column)
    }
}
const SERVICE_FILTERS: &[ColumnFilter] = &[
    ColumnFilter {
        column: "state",
        preference: "services.filter",
        default_choice: "all",
        choices: &[
            ("all", "services.filter.all"),
            ("running", "services.filter.running"),
            ("stopped", "services.filter.stopped"),
        ],
    },
    ColumnFilter {
        column: "kind",
        preference: "services.kindFilter",
        default_choice: "services",
        choices: &[
            ("services", "services.kind.service"),
            ("drivers", "services.kindFilter.drivers"),
            ("all", "services.kindFilter.all"),
        ],
    },
];
const STARTUP_FILTERS: &[ColumnFilter] = &[ColumnFilter {
    column: "location",
    preference: "startup.locationFilter",
    default_choice: "all",
    choices: &[
        ("all", "startup.locationFilter.all"),
        ("registry", "startup.locationFilter.registry"),
        ("folder", "startup.locationFilter.folder"),
        ("package", "startup.locationFilter.package"),
        ("task", "startup.locationFilter.task"),
        ("advanced", "startup.locationFilter.advanced"),
    ],
}];
/// Protocols as the table names them: "tcp6" is TCP over IPv6.
const CONNECTION_FILTERS: &[ColumnFilter] = &[
    ColumnFilter {
        column: "protocol",
        preference: "connections.protocolFilter",
        default_choice: "all",
        choices: &[
            ("all", "connections.filter.all.label"),
            ("tcp", "connections.protocolFilter.tcp"),
            ("tcp6", "connections.protocolFilter.tcp6"),
            ("udp", "connections.protocolFilter.udp"),
            ("udp6", "connections.protocolFilter.udp6"),
        ],
    },
    ColumnFilter {
        column: "direction",
        preference: "connections.directionFilter",
        default_choice: "all",
        choices: &[
            ("all", "connections.filter.all.label"),
            ("listen", "connections.direction.listen"),
            ("inbound", "connections.direction.inbound"),
            ("outbound", "connections.direction.outbound"),
            ("loopback", "connections.direction.loopback"),
            ("bound", "connections.direction.bound"),
        ],
    },
    ColumnFilter {
        column: "scope",
        preference: "connections.scopeFilter",
        default_choice: "all",
        choices: &[
            ("all", "connections.filter.all.label"),
            ("any", "connections.scope.any"),
            ("loopback", "connections.scope.loopback"),
            ("private", "connections.scope.private"),
            ("public", "connections.scope.public"),
        ],
    },
    ColumnFilter {
        column: "state",
        preference: "connections.filter",
        default_choice: "all",
        choices: &[
            ("all", "connections.filter.all.label"),
            ("listen", "connections.filter.listen.label"),
            ("established", "connections.filter.established.label"),
            ("syn", "connections.filter.syn.label"),
            ("closing", "connections.filter.closing.label"),
            ("timeWait", "connections.filter.timeWait.label"),
            ("closed", "connections.filter.closed.label"),
        ],
    },
];
/// The column filters of `page`'s list.
pub(super) fn column_filters(page: &str) -> &'static [ColumnFilter] {
    match page {
        "services" => SERVICE_FILTERS,
        "startup" => STARTUP_FILTERS,
        "network" => CONNECTION_FILTERS,
        _ => &[],
    }
}
/// The filter in the header of `page`'s column `column`, if it has one.
pub(super) fn column_filter(page: &str, column: &str) -> Option<&'static ColumnFilter> {
    column_filters(page)
        .iter()
        .find(|filter| filter.column == column)
}
fn all_filters() -> impl Iterator<Item = &'static ColumnFilter> {
    SERVICE_FILTERS
        .iter()
        .chain(STARTUP_FILTERS)
        .chain(CONNECTION_FILTERS)
}
/// The column filter's button, and the key its menus hang from.
const FILTER_BUTTON: f32 = 22.;
pub(super) const COLUMN_FILTER: &str = "column-filter";
/// The saved choices of the column filters, by preference; an unknown value
/// is "all".
pub(super) fn saved_filters(prefs: &prefs::Prefs) -> HashMap<&'static str, String> {
    all_filters()
        .filter_map(|filter| {
            let saved = prefs.get::<String>(filter.preference, filter.default_choice.into());
            let saved = if filter.offers(&saved) {
                saved
            } else {
                filter.default_choice.to_owned()
            };
            (filter.default_choice != "all" || saved != "all").then_some((filter.preference, saved))
        })
        .collect()
}
/// Text columns start ascending and figures descending, the useful first view.
pub(super) fn descending_first(page: &str, key: &str) -> bool {
    match page {
        "processes" => columns::definition(key).is_some_and(|column| {
            !matches!(
                column.format,
                columns::Format::Name
                    | columns::Format::Text
                    | columns::Format::Identifier
                    | columns::Format::Timestamp
                    | columns::Format::Ports
            )
        }),
        "services" => key == "pid",
        "startup" => key == "enabled",
        "network" => matches!(key, "pid" | "localPort" | "remotePort"),
        // Figures start with the largest, the newest container first.
        "containers" => !matches!(key, "name" | "state" | "image"),
        _ => false,
    }
}

/// One row of copied text: the cells the table shows for `fields`, the first
/// indented by the row's nesting when `indent` is set.
fn row_line(row: &Row, fields: &[Field], bits: bool, indent: bool) -> String {
    fields
        .iter()
        .enumerate()
        .map(|(at, field)| {
            let cell = spreadsheet_cell(display_cell(row, field, bits));
            if indent && at == 0 && row.depth > 0 {
                format!("{}{cell}", "  ".repeat(row.depth))
            } else {
                cell
            }
        })
        .collect::<Vec<_>>()
        .join("\t")
}

/// One cell of copied tab-separated text: tabs and line breaks become spaces so
/// the cell stays in its place, and a value a spreadsheet would read as a
/// formula (a leading `=`, `+`, `@`, or `-` other than on a plain figure, even
/// after leading whitespace or control characters) gets a leading quote.
pub(in crate::frontend) fn spreadsheet_cell(text: String) -> String {
    let text = text.replace(['\t', '\r', '\n'], " ");
    let trimmed = text.trim_start_matches(|c: char| c.is_whitespace() || c.is_control());
    let risky = match trimmed.chars().next() {
        Some('=' | '+' | '@') => true,
        // A leading minus is safe only on a plain figure such as `-12` or `-1.5%`.
        Some('-') => {
            let rest = &trimmed[1..];
            !(rest.starts_with(|c: char| c.is_ascii_digit())
                && rest
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | ',' | '%' | ' ' | '/')))
        }
        _ => false,
    };
    if risky { format!("'{text}") } else { text }
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use super::{
        CellKind, Track, Value, container_cell, fields, json, prefs, restore_sort, saved_filters,
        sort_columns, sort_preference, sortable,
    };
    use crate::frontend::columns::Sources;

    #[test]
    fn saved_orders_keep_persistent_column_ids() {
        // Values a preferences.json from the saved preferences holds.
        assert_eq!(
            restore_sort("services", &json!({"id":"start","desc":true})),
            Some(("startType".into(), true))
        );
        assert_eq!(
            restore_sort("network", &json!({"id":"lport","desc":false})),
            Some(("localPort".into(), false))
        );
        assert_eq!(
            restore_sort("startup", &json!({"id":"state","desc":true})),
            Some(("enabled".into(), true))
        );
        for page in [
            "services",
            "startup",
            "network",
            "containers",
            "history",
            "devices",
        ] {
            let (table, columns) = sort_columns(page).unwrap();
            for (field, _) in columns {
                let (key, value) = sort_preference(page, field, true).unwrap();
                assert_eq!(key, format!("tableSort.{table}"));
                assert_eq!(restore_sort(page, &value), Some(((*field).into(), true)));
            }
        }
        assert_eq!(
            sort_preference("processes", "cpu", true),
            Some(("sort".into(), json!({"key":"cpu","desc":true})))
        );
    }

    #[test]
    fn container_columns_keep_their_priority_and_a_bounded_minimum_width() {
        let columns = fields("containers", Sources::ALL, f32::MAX);
        let keys: Vec<_> = columns.iter().map(|field| field.key).collect();
        // What it is first, then how it is doing, the least urgent figures last.
        assert_eq!(
            keys,
            [
                "name", "image", "state", "cpu", "memUsage", "netRx", "netTx", "blkRead",
                "blkWrite", "pids", "created"
            ]
        );
        // The names and the images give way with an ellipsis: they are the
        // only flexible columns, and each keeps a readable minimum.
        for field in &columns {
            match field.track {
                Track::Flex(minimum, _) => {
                    assert!(matches!(field.key, "name" | "image"), "{}", field.key);
                    assert!(minimum >= 140., "{}", field.key);
                }
                Track::Fixed(width) => assert!(width >= 64., "{}", field.key),
            }
        }
        // Wider than the window's minimum, as the other lists are, so it
        // scrolls sideways; but not without bound.
        let minimum: f32 = columns
            .iter()
            .map(|field| match field.track {
                Track::Flex(minimum, _) => minimum,
                Track::Fixed(width) => width,
            })
            .sum();
        assert!((900.0..=1250.0).contains(&minimum), "{minimum}");
        // Figures align to the end, the date to the start.
        for field in columns.iter().filter(|f| f.kind == CellKind::Container) {
            assert_eq!(field.end, field.key != "created", "{}", field.key);
        }
    }

    #[test]
    fn container_figures_read_as_text_and_missing_ones_as_missing() {
        let row = json!({
            "cpu": 12.34, "memUsage": 3.0 * 1048576., "memLimit": 2.0 * 1073741824.,
            "netRx": 0.2, "netTx": 2048., "blkRead": 0., "blkWrite": 5.0 * 1048576.,
            "pids": 7, "created": 0
        });
        let missing = crate::frontend::theme::label("format.missing");
        assert_eq!(container_cell(&row, "cpu", false), "12%");
        assert!(container_cell(&row, "memUsage", false).contains(" / "));
        // An idle rate is a bare 0, as on the other lists.
        assert_eq!(container_cell(&row, "netRx", false), "0");
        assert!(!container_cell(&row, "netTx", true).is_empty());
        assert_eq!(container_cell(&row, "pids", false), "7");
        // A zero date is not a date.
        assert_eq!(container_cell(&row, "created", false), missing);
        // A stopped container gives no figures; none of them reads as a number.
        let stopped = json!({"state": "exited", "created": 1_700_000_000});
        for key in [
            "cpu", "memUsage", "netRx", "netTx", "blkRead", "blkWrite", "pids",
        ] {
            assert_eq!(container_cell(&stopped, key, false), missing, "{key}");
        }
        assert_ne!(container_cell(&stopped, "created", false), missing);
        // A value of the wrong type is missing too, not a panic.
        let odd = json!({"cpu": "fast", "memUsage": null, "pids": {"a": 1}});
        for key in ["cpu", "memUsage", "pids"] {
            assert_eq!(container_cell(&odd, key, false), missing, "{key}");
        }
    }

    #[test]
    fn only_supported_columns_sort() {
        assert!(!sortable("services", "description"));
        assert!(!sortable("startup", "command"));
        assert!(sortable("services", "startType") && sortable("processes", "threads"));
        assert!(sortable("devices", "status"));
        assert_eq!(sort_preference("services", "description", false), None);
        // The interface's validator: unsortable or unknown columns and malformed
        // values give way to the default order.
        for saved in [
            json!({"id":"desc","desc":false}),
            json!({"id":"displayName","desc":false}),
            json!({"id":"display"}),
            json!({"id":"display","desc":"true"}),
            Value::Null,
        ] {
            assert_eq!(restore_sort("services", &saved), None);
        }
    }

    #[test]
    fn filters_use_persistent_preference_keys() {
        let file = std::env::temp_dir().join(format!(
            "goodgood-native-filters-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &file,
            // "udp" was a status choice before the protocol column had its own filter.
            br#"{"values":{"services.filter":"stopped","startup.locationFilter":"task","connections.filter":"udp","connections.protocolFilter":"tcp6"}}"#,
        )
        .unwrap();
        let prefs = prefs::Prefs::load(file.clone());
        std::fs::remove_file(&file).unwrap();
        let filters = saved_filters(&prefs);
        assert_eq!(
            filters.get("services.filter").map(String::as_str),
            Some("stopped")
        );
        assert_eq!(
            filters.get("startup.locationFilter").map(String::as_str),
            Some("task")
        );
        assert_eq!(
            filters
                .get("connections.protocolFilter")
                .map(String::as_str),
            Some("tcp6")
        );
        assert_eq!(
            filters.get("services.kindFilter").map(String::as_str),
            Some("services")
        );
        assert!(!filters.contains_key("connections.filter"));
    }

    #[test]
    fn spreadsheet_cells_stay_on_one_line_and_never_start_a_formula() {
        assert_eq!(super::spreadsheet_cell("a\tb\r\nc".into()), "a b  c");
        for formula in ["=1+1", "+cmd", "@SUM(A1)", "-cmd"] {
            assert_eq!(
                super::spreadsheet_cell(formula.into()),
                format!("'{formula}")
            );
        }
        // Negative figures and ordinary text are left alone.
        for formula in ["-1+1", "--x", "-1+HYPERLINK(\"u\")", "- cmd"] {
            assert_eq!(
                super::spreadsheet_cell(formula.into()),
                format!("'{formula}")
            );
        }
        for plain in ["-12", "-1.5%", "-3 MB/s", "12", "name", ""] {
            assert_eq!(super::spreadsheet_cell(plain.into()), plain);
        }
        for formula in [" =1+1", "  +cmd", "\u{1}-cmd", " \u{0}=HYPERLINK(\"u\")"] {
            assert_eq!(
                super::spreadsheet_cell(formula.into()),
                format!("'{formula}"),
                "{formula:?}"
            );
        }
        assert_eq!(super::spreadsheet_cell("\t@SUM(A1)".into()), "' @SUM(A1)");
        // The exception for plain negative figures still applies after leading space.
        for plain in [" -12", "\u{1}-3 MB/s"] {
            assert_eq!(super::spreadsheet_cell(plain.into()), plain);
        }
        assert_eq!(super::spreadsheet_cell(" \t-1.5%".into()), "  -1.5%");
    }
}
