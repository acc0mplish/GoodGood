//! Renderer-independent view state and deterministic process identity/grouping.
use super::collation::{self, SortKey};
use super::columns;
use super::gpu_usage::{self, GpuUsage};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
mod sensor_layout;
mod sensor_ranges;
pub use sensor_layout::SensorLayout;
pub use sensor_ranges::SensorRanges;

pub fn number(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.)
}
/// Available grid space and the minimum dimensions of a processor card.
pub struct CoreGrid {
    pub count: usize,
    pub width: f32,
    pub height: f32,
    pub cell_width: f32,
    pub cell_height: f32,
    pub header_height: f32,
    pub gap: f32,
}
/// What a grid with empty slots keeps of its plot size when compared with a
/// full one: a full grid is chosen unless its plots are much smaller.
const CORE_GRID_GAPPED: f32 = 0.6;
/// Prefer full rows, then readable plots; keep a near-equal layout while
/// resizing. Empty slots remain only where no full grid fits the area with
/// cards of the minimum size (a prime count, or one whose divisors are all
/// too wide or too tall), or where its plots would be much smaller.
pub fn core_grid_columns(size: &CoreGrid, previous: usize) -> usize {
    if size.count <= 1 || size.width <= 0. {
        return 1;
    }
    let limit = (((size.width + size.gap) / (size.cell_width + size.gap)).floor() as usize)
        .max(1)
        .min(size.count);
    let score = |columns: usize| {
        let rows = size.count.div_ceil(columns);
        let width = (size.width - (columns - 1) as f32 * size.gap) / columns as f32;
        let height = (size.height - (rows - 1) as f32 * size.gap) / rows as f32;
        if height < size.cell_height - 0.5 {
            return 0.;
        }
        let plot = (width / 1.8).min(height - size.header_height);
        let slots = rows * columns;
        if slots == size.count {
            return plot;
        }
        // Among grids with empty slots, fewer of them.
        let empty = 1. - size.count as f32 / slots as f32;
        plot * CORE_GRID_GAPPED * (1. - empty * 0.5)
    };
    let mut best = limit;
    let mut best_score = 0.;
    for columns in 1..=limit {
        let value = score(columns);
        if value > best_score {
            best = columns;
            best_score = value;
        }
    }
    if previous > 0 && previous <= limit {
        let current = score(previous);
        // A small dead band prevents one-pixel drags from repeatedly moving cores.
        if current > 0. && best_score <= current * 1.08 {
            return previous;
        }
    }
    // When no arrangement fits vertically, minimize the height and allow scrolling.
    best
}
pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}
/// Match the rule engine's Unicode lowercase comparison for executable names.
pub fn same_executable_name(left: &str, right: &str) -> bool {
    if left.is_ascii() && right.is_ascii() {
        left.eq_ignore_ascii_case(right)
    } else {
        left.to_lowercase() == right.to_lowercase()
    }
}
pub fn boolean(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A whole-machine disk rate is unknown if any present disk lacks counters.
pub fn disk_rate(disks: &[Value]) -> Option<f64> {
    if disks.is_empty() {
        return None;
    }
    disks.iter().try_fold(0., |sum, disk| {
        Some(sum + disk["read"].as_f64()? + disk["write"].as_f64()?)
    })
}

pub fn values(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
/// The priority class a process's base priority stands for. Windows also
/// gives some system processes base priorities between the classes (9 for
/// services.exe, 11 for smss.exe): those match no class.
pub fn priority_class(process: &Value) -> Option<&'static str> {
    let base = process["basePriority"].as_i64()?;
    PRIORITY_CLASSES
        .iter()
        .find(|(value, _)| *value == base)
        .map(|(_, class)| *class)
}

/// A priority class: the base priority it gives, and its name.
pub type PriorityClass = (i64, &'static str);

/// The priority classes by the base priority each gives.
pub const PRIORITY_CLASSES: [PriorityClass; 6] = [
    (4, "idle"),
    (6, "belowNormal"),
    (8, "normal"),
    (10, "aboveNormal"),
    (13, "high"),
    (24, "realtime"),
];

/// The classes either side of a base priority that matches none.
pub fn priority_neighbours(base: i64) -> (Option<PriorityClass>, Option<PriorityClass>) {
    let below = PRIORITY_CLASSES
        .iter()
        .rev()
        .find(|(value, _)| *value < base);
    let above = PRIORITY_CLASSES.iter().find(|(value, _)| *value > base);
    (below.copied(), above.copied())
}

pub fn identity(p: &Value) -> String {
    if let Some(key) = p["instanceKey"].as_str() {
        return key.to_owned();
    }
    format!("{}:{}", p["pid"], p["createTime"])
}

/// The key of one process instance by PID and creation time, independent of
/// an instance key the snapshot may carry. Pins and the watch compare by it.
pub fn process_instance_key(pid: u32, create_time: i64) -> String {
    format!("{pid}:{create_time}")
}

pub fn instance_key(p: &Value) -> String {
    process_instance_key(
        p["pid"].as_u64().unwrap_or(0) as u32,
        p["createTime"].as_i64().unwrap_or(0),
    )
}

pub fn parent_predates(parent: &Value, child: &Value) -> bool {
    if let Some((parent, child)) = parent["sequenceNumber"]
        .as_u64()
        .zip(child["sequenceNumber"].as_u64())
    {
        return parent <= child;
    }
    let a = number(parent, "createTime");
    let b = number(child, "createTime");
    a >= 0. && b >= 0. && a <= b
}

/// Identity and independent GPU/network sources can precede native counters.
pub fn process_metric(process: &Value, key: &str) -> Option<f64> {
    let key = columns::raw_key(key);
    if key == "createTime" && number(process, key) <= 0. {
        return None;
    }
    if boolean(process, "countersPending")
        && !matches!(
            key,
            "pid"
                | "ppid"
                | "createTime"
                | "gpu"
                | "gpuDedicated"
                | "gpuShared"
                | "netSent"
                | "netReceived"
        )
    {
        return None;
    }
    if matches!(key, "netSent" | "netReceived") && number(process, "createTime") < 0. {
        return None;
    }
    process[key].as_f64().or_else(|| {
        process[key]
            .as_bool()
            .map(|value| f64::from(u8::from(value)))
    })
}
thread_local! {
    /// What the parent test needs of each process (PID, parent, start and
    /// sequence), while `process_rows` builds a list that searches with
    /// `under:`; empty otherwise.
    static PARENTS: std::cell::RefCell<HashMap<u64, Value>> = Default::default();
}

/// Holds the parent table for one `process_rows` call, then clears it.
struct ParentScope;

impl ParentScope {
    fn set(processes: &[Value]) -> Self {
        PARENTS.with(|parents| {
            *parents.borrow_mut() = processes
                .iter()
                .filter_map(|p| {
                    Some((
                        p["pid"].as_u64()?,
                        json!({
                            "pid": p["pid"],
                            "ppid": p["ppid"],
                            "createTime": p["createTime"],
                            "sequenceNumber": p["sequenceNumber"],
                        }),
                    ))
                })
                .collect();
        });
        ParentScope
    }
}

impl Drop for ParentScope {
    fn drop(&mut self) {
        PARENTS.with(|parents| parents.borrow_mut().clear());
    }
}

/// The PIDs of a process and of its ancestors, nearest first, linked by the
/// rule the process tree uses (`parent_by`), so `under:` and the tree view
/// agree. A loop or a missing parent ends the chain, and so does a depth no
/// real tree reaches.
fn ancestry(p: &Value, parents: &HashMap<u64, Value>) -> Vec<f64> {
    let Some(pid) = p["pid"].as_u64() else {
        return Vec::new();
    };
    let mut chain = vec![pid];
    let mut current = p;
    for _ in 0..64 {
        let Some(parent) = parent_by(current, |id| parents.get(&id)) else {
            break;
        };
        let Some(id) = parent["pid"].as_u64() else {
            break;
        };
        if chain.contains(&id) {
            break;
        }
        chain.push(id);
        current = parent;
    }
    chain.into_iter().map(|pid| pid as f64).collect()
}

/// The condition keys the process search understands.
pub const PROCESS_QUALIFIERS: &[&str] = &[
    "pid",
    "ppid",
    "threads",
    "handles",
    "cpu",
    "mem",
    "gpu",
    "name",
    "path",
    "company",
    "cmd",
    "elevated",
    "suspended",
    "arch",
    "type",
    "read",
    "write",
    "tread",
    "twrite",
    "net",
    "session",
    "under",
    "ws",
    "virt",
    "peak",
    "gmem",
    "signature",
    "audio",
    "port",
    "image",
];

/// A process's text values for a condition key, lowercase.
fn qualifier_texts(p: &Value, key: &str) -> Vec<String> {
    let lower = |key: &str| vec![text(p, key).to_lowercase()];
    // A fact that could not be read (`null`) is left out, as the table shows it empty.
    let yes_no = |key: &str| match p[key].as_bool() {
        Some(true) => vec![
            "yes".into(),
            "true".into(),
            "on".into(),
            super::theme::label("processes.columns.yes").to_lowercase(),
        ],
        Some(false) => vec![
            "no".into(),
            "false".into(),
            "off".into(),
            super::theme::label("processes.columns.no").to_lowercase(),
        ],
        None => vec![],
    };
    match key {
        "name" => lower("name"),
        "path" => lower("path"),
        "company" => lower("company"),
        "cmd" => lower("commandLine"),
        "arch" => {
            let arch = text(p, "architecture");
            // The column's own wording too (`64비트 (x64)`).
            vec![
                arch.to_lowercase(),
                columns::shown("architecture", arch).to_lowercase(),
            ]
        }
        "elevated" | "suspended" | "audio" => yes_no(key),
        "signature" => super::signatures::qualifier_tokens(p),
        "image" => super::image_flags::qualifier_tokens(p),
        // The category the name sort files it under.
        "type" => {
            let kind = if boolean(p, "appWindow") {
                "app"
            } else if boolean(p, "windowsProcess") {
                "windows"
            } else {
                "background"
            };
            // The section's heading ("Apps"): its key is the plural.
            let section = if kind == "app" { "apps" } else { kind };
            let named = super::theme::label(&format!("processes.section.{section}"));
            vec![kind.into(), named.to_lowercase()]
        }
        _ => vec![],
    }
}

/// A process's numeric values for a condition key; none when unread.
fn qualifier_numbers(p: &Value, key: &str) -> Vec<f64> {
    match key {
        "pid" | "ppid" | "threads" | "handles" | "cpu" | "mem" | "gpu" => {
            process_metric(p, key).into_iter().collect()
        }
        // Disk speeds and totals are in bytes, so `read>1m` is 1 MiB/s.
        "read" => process_metric(p, "diskRead").into_iter().collect(),
        "write" => process_metric(p, "diskWrite").into_iter().collect(),
        "tread" => process_metric(p, "ioReadTotal").into_iter().collect(),
        "twrite" => process_metric(p, "ioWriteTotal").into_iter().collect(),
        "session" => process_metric(p, "sessionId").into_iter().collect(),
        // Memory in bytes: the working set, address space and peak working set.
        "ws" => process_metric(p, "workingSet").into_iter().collect(),
        "virt" => process_metric(p, "virtualSize").into_iter().collect(),
        "peak" => process_metric(p, "peakWorkingSet").into_iter().collect(),
        // Dedicated plus shared GPU memory; unread only when neither is known.
        "gmem" => {
            match (
                process_metric(p, "gpuDedicated"),
                process_metric(p, "gpuShared"),
            ) {
                (None, None) => vec![],
                (a, b) => vec![a.unwrap_or(0.) + b.unwrap_or(0.)],
            }
        }
        // The process and every ancestor of it: `under:1234` keeps what 1234 started.
        "under" => PARENTS.with(|parents| ancestry(p, &parents.borrow())),
        // Sent plus received; unread only when neither is known.
        "net" => {
            let sent = process_metric(p, "netSent");
            let received = process_metric(p, "netReceived");
            match (sent, received) {
                (None, None) => vec![],
                (a, b) => vec![a.unwrap_or(0.) + b.unwrap_or(0.)],
            }
        }
        // Every port the process listens on; `port:8080` or `port:3000..4000`.
        "port" => super::ports::parse(&p["listeningPorts"])
            .iter()
            .map(|entry| f64::from(entry.port))
            .collect(),
        _ => vec![],
    }
}
pub fn shared_host(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "msedgewebview2.exe"
            | "svchost.exe"
            | "dllhost.exe"
            | "rundll32.exe"
            | "conhost.exe"
            | "runtimebroker.exe"
            | "applicationframehost.exe"
            | "taskhostw.exe"
            | "taskhost.exe"
            | "wudfhost.exe"
            | "node.exe"
            | "python.exe"
            | "pythonw.exe"
            | "java.exe"
            | "javaw.exe"
            | "dotnet.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
    )
}
pub fn application_key(p: &Value) -> String {
    if !p["webView"].is_null() {
        return format!(
            "g:webview:{}:{}",
            p["webView"]["browserPid"], p["webView"]["browserCreateTime"]
        );
    }
    let path = text(p, "path");
    if path.is_empty() || shared_host(text(p, "name")) {
        return format!("g:instance:{}", identity(p));
    }
    let path = path.replace('/', "\\").to_lowercase();
    let path = path
        .strip_prefix(r"\\?\unc\")
        .map(|s| format!(r"\\{s}"))
        .unwrap_or_else(|| path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned());
    format!("g:image:{path}")
}
/// "WebView2: <host app>" for a WebView2 process, from the app that hosts it.
fn web_title(p: &Value) -> Option<String> {
    let web = &p["webView"];
    let host = web["hostDescription"]
        .as_str()
        .or_else(|| web["hostName"].as_str())
        .filter(|host| !host.is_empty())?;
    Some(goodgood_core::tr!("processes.webView.host", name = host))
}
/// A process's own title: its WebView2 host, its description, or its name.
pub fn title(p: &Value) -> String {
    web_title(p).unwrap_or_else(|| {
        let description = text(p, "description");
        if description.is_empty() {
            text(p, "name").to_owned()
        } else {
            description.to_owned()
        }
    })
}
fn web_role(p: &Value) -> Option<String> {
    let role = text(&p["webView"], "role");
    (!role.is_empty() && role != "unknown")
        .then(|| goodgood_core::i18n::text(&format!("processes.webView.role.{role}")))
}
/// The text beside a process titled by its executable name or WebView2 host.
fn process_detail(p: &Value) -> String {
    match web_role(p) {
        Some(role) => format!("{} · {role}", text(p, "name")),
        None if web_title(p).is_some() => text(p, "name").to_owned(),
        None => text(p, "description").to_owned(),
    }
}
/// "Service Host: DNS Client" for a service host, which its description does not tell apart.
fn service_title(p: &Value, hosted: &HashMap<u64, Vec<String>>) -> Option<String> {
    if !text(p, "name").eq_ignore_ascii_case("svchost.exe") {
        return None;
    }
    let names = p["pid"]
        .as_u64()
        .and_then(|pid| hosted.get(&pid))
        .filter(|names| !names.is_empty())?;
    Some(goodgood_core::tr!(
        "processes.serviceHost",
        names = summarize_services(names)
    ))
}
#[derive(Clone)]
pub struct Row {
    pub key: String,
    pub raw: Value,
    pub title: String,
    /// The title's collation key; set where process lists are built.
    sort_name: SortKey,
    pub detail: String,
    pub members: Vec<Value>,
    pub depth: usize,
    pub expanded: bool,
    pub expandable: bool,
    pub section: Option<String>,
    pub mark_key: Option<String>,
    /// The user's note and pin from the row marks.
    pub note: Option<String>,
    pub pinned: bool,
    /// The row meets every active quick condition in highlight mode.
    pub highlight: bool,
    visible_members: Option<Vec<Value>>,
    /// An app group's or section's GPU usage, aggregated per physical engine;
    /// a process row reads its own.
    gpu: Option<GpuUsage>,
    /// The listening ports the row's processes hold, as the port column shows
    /// them (`ports::summary`); None when none are listening.
    pub ports: Option<String>,
    /// The heading of a user's group (its `section` is `USER_SECTION`).
    pub user: Option<UserHeading>,
    /// Inside a user's group: drawn one step in from its heading.
    pub nested: bool,
    /// Processes whose readings a collapsed tree row adds up (including its own).
    sum_members: Option<Vec<Value>>,
}
impl Row {
    fn new(raw: Value, depth: usize, title: String, detail: String, sort_name: SortKey) -> Self {
        let ports = super::ports::summary_of_process(&raw);
        Self {
            key: identity(&raw),
            sort_name,
            title,
            detail,
            members: vec![raw.clone()],
            raw,
            depth,
            expanded: false,
            expandable: false,
            section: None,
            mark_key: None,
            note: None,
            pinned: false,
            highlight: false,
            visible_members: None,
            gpu: None,
            ports,
            user: None,
            nested: false,
            sum_members: None,
        }
    }
    /// A row of a service, startup or connection list: no process members.
    pub fn item(raw: Value, key: String, title: String) -> Self {
        Self {
            key,
            raw,
            title,
            sort_name: SortKey::default(),
            detail: String::new(),
            members: Vec::new(),
            depth: 0,
            expanded: false,
            expandable: false,
            section: None,
            mark_key: None,
            note: None,
            pinned: false,
            highlight: false,
            visible_members: None,
            gpu: None,
            ports: None,
            user: None,
            nested: false,
            sum_members: None,
        }
    }
    pub fn process(raw: Value, depth: usize) -> Self {
        let title = title(&raw);
        let detail = if title != text(&raw, "name") {
            text(&raw, "name").into()
        } else {
            String::new()
        };
        Self::new(raw, depth, title, detail, SortKey::default())
    }
    /// A process row of the process list, ordered by `title` when sorted by name.
    fn labeled(raw: Value, depth: usize, title: String, detail: String) -> Self {
        let sort_name = collation::key(&title);
        Self::new(raw, depth, title, detail, sort_name)
    }
    pub fn metric(&self, key: &str) -> Option<f64> {
        self.metric_value(key)
    }

    /// The value is the last successful reading while its source is pending.
    /// Independent GPU/network samples and static identity fields remain current;
    /// of the text columns, only the sampled priority levels wait on it.
    pub fn native_pending(&self, key: &str) -> bool {
        !matches!(
            key,
            "pid"
                | "ppid"
                | "sessionId"
                | "createTime"
                | "elevated"
                | "gpu"
                | "gpuDedicated"
                | "gpuShared"
                | "net"
                | "netSent"
                | "netReceived"
                | "listeningPorts"
        ) && columns::definition(key).is_some_and(|column| {
            !matches!(column.format, columns::Format::Name | columns::Format::Text)
                || columns::rank_levels(key).is_some()
        }) && self.members.iter().any(|member| {
            boolean(member, "stale")
                || boolean(member, "sampleReused")
                || boolean(member, "countersPending")
        })
    }

    /// Whether this collapsed tree row shows the sum of its visible branch.
    pub fn subtree_sum(&self) -> bool {
        self.sum_members.is_some()
    }

    /// Both display and sorting use the last successful counters; null stays unknown.
    fn metric_value(&self, key: &str) -> Option<f64> {
        let members = self.sum_members.as_deref().unwrap_or(&self.members);
        if matches!(key, "gpuDedicated" | "gpuShared") {
            return members.iter().try_fold(0., |sum, member| {
                process_metric(member, key).map(|value| sum + value)
            });
        }
        if columns::definition(key).is_some_and(|column| !column.aggregate) {
            if self.section.is_some() || self.members.len() != 1 {
                return None;
            }
            return process_metric(&self.members[0], key);
        }
        let key = match key {
            "mem" => "privateWs",
            other => other,
        };
        if key == "io" {
            return members
                .iter()
                .filter_map(|p| {
                    if boolean(p, "countersPending") {
                        None
                    } else {
                        Some(number(p, "ioRead") + number(p, "ioWrite") + number(p, "ioOther"))
                    }
                })
                .reduce(|sum, value| sum + value);
        }
        if key == "net" {
            return members
                .iter()
                .filter(|p| number(p, "createTime") >= 0.)
                .filter_map(|p| {
                    let sent = process_metric(p, "netSent");
                    let received = process_metric(p, "netReceived");
                    match (sent, received) {
                        (None, None) => None,
                        (sent, received) => Some(sent.unwrap_or(0.) + received.unwrap_or(0.)),
                    }
                })
                .reduce(|sum, value| sum + value);
        }
        if key == "gpu"
            && let Some(usage) = &self.gpu
        {
            return Some(usage.gpu);
        }
        members
            .iter()
            .filter_map(|p| process_metric(p, key))
            .reduce(|sum, value| sum + value)
    }

    /// Shared identity text is shown for an app group; mixed values stay unknown.
    pub fn column_text(&self, key: &str) -> Option<&str> {
        if self.section.is_some() {
            return None;
        }
        if key == "listeningPorts" {
            return self.ports.as_deref();
        }
        if key == "gpuEngine"
            && let Some(usage) = &self.gpu
        {
            return usage.engine.as_deref();
        }
        let key = columns::raw_key(key);
        let first = self.members.first()?[key]
            .as_str()
            .filter(|value| !value.is_empty())?;
        self.members
            .iter()
            .all(|member| member[key].as_str() == Some(first))
            .then_some(first)
    }
    /// The GPU usage a heading folds in: a group's aggregate or the process's own reading.
    pub fn gpu_usage(&self) -> Cow<'_, GpuUsage> {
        match &self.gpu {
            Some(usage) => Cow::Borrowed(usage),
            None => Cow::Owned(GpuUsage::of_process(&self.raw)),
        }
    }
}
pub struct ProcessOptions<'a> {
    pub mode: &'a str,
    pub query: &'a str,
    pub sort: &'a str,
    pub descending: bool,
    pub expanded: &'a HashSet<String>,
    pub tree_expanded: &'a HashSet<String>,
    /// Rows the user closed explicitly, overriding [`Self::tree_depth`].
    pub tree_folded: &'a HashSet<String>,
    /// Levels that start open when nothing explicit is saved.
    pub tree_depth: usize,
    /// Collapsed tree rows add up their visible branch.
    pub subtree_sums: bool,
    pub sections: &'a HashSet<String>,
    /// Display names of the services each service-hosting process runs, by PID.
    pub hosted: &'a HashMap<u64, Vec<String>>,
    pub visibility: Option<&'a super::visibility::Rules>,
    /// The users to group the list by, outside every other grouping and
    /// order; none leaves the list as it is without them.
    pub users: Option<&'a UserGroups>,
    /// The folded user groups, by `UserGroup::id`.
    pub user_folds: &'a HashSet<String>,
    /// The pin keys of the processes shown at the top of the list.
    pub pinned: &'a HashSet<String>,
    /// Whether only pinned processes are listed.
    pub pinned_only: bool,
    /// Quick conditions that filter or highlight processes.
    pub conditions: Option<&'a super::conditions::Matcher>,
    /// Every group, heading and branch open, whatever the folds: the list as
    /// the automatic column widths measure it.
    pub open: bool,
}

/// Whether `row` stands for a pinned process.
fn pinned_row(row: &Row, pinned: &HashSet<String>) -> bool {
    !row.members.is_empty()
        && row
            .members
            .iter()
            .any(|member| pinned.contains(&instance_key(member)))
}
/// The `section` of a user group's heading.
pub const USER_SECTION: &str = "user";
/// The preference that groups the process list by user (`UserGrouping`).
pub const USER_GROUPING: &str = "groupByUser";
/// The preference listing the folded user groups.
pub const USER_FOLDS: &str = "collapsedUsers";
/// The process tree depth whose branches start open (`off` | `1` | `2` | `3`).
pub const TREE_DEPTH: &str = "treeDepth";
/// Whether collapsed process tree rows show the sum of their visible branch.
pub const TREE_SUBTREE_SUM: &str = "treeSubtreeSum";

/// The number of tree levels that start open; 0 leaves every branch as saved.
pub fn tree_depth(value: &str) -> usize {
    match value {
        "1" => 1,
        "2" => 2,
        "3" => 3,
        // Auto-collapse off: the tree opens fully expanded, as it did before
        // the depth option existed.
        _ => usize::MAX,
    }
}

/// When the process list is grouped by user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserGrouping {
    /// While more than one user is signed in; the choice until one is saved.
    Auto,
    On,
    Off,
}
impl UserGrouping {
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];
    pub fn parse(value: &Value) -> Self {
        match value.as_str() {
            Some("on") => Self::On,
            Some("off") => Self::Off,
            _ => Self::Auto,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
    /// Whether the list is grouped while `users` users are signed in. With no
    /// session known there is nobody to group by.
    pub fn groups(self, users: usize) -> bool {
        match self {
            Self::Auto => users > 1,
            Self::On => users > 0,
            Self::Off => false,
        }
    }
}

/// What a user group's heading shows besides its name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserHeading {
    /// The sessions nobody is signed in to: session 0 with the services, and
    /// a session at the sign-in screen.
    pub system: bool,
    /// The user of the session the interface runs in.
    pub current: bool,
    /// Signed in, with no display or remote client attached to any session.
    pub disconnected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserGroup {
    /// Stable across samples and restarts: `user:<domain>\<name>` in
    /// lowercase, or `system`.
    pub id: String,
    /// The account name, after its domain where another user has the same
    /// name; empty for the system's group.
    pub name: String,
    pub heading: UserHeading,
}

/// The users signed in to the snapshot's sessions, as the groups of the
/// process list: a process belongs to the user of its session, and to the
/// system where nobody is signed in to that session. The user of the
/// interface's own session comes first, the others follow by name, the
/// system's group is last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserGroups {
    groups: Vec<UserGroup>,
    /// The group of each signed-in session: a few entries, searched in order.
    sessions: Vec<(u64, usize)>,
}
impl UserGroups {
    pub fn new(sessions: &[Value]) -> Self {
        struct User<'a> {
            id: String,
            name: &'a str,
            domain: &'a str,
            heading: UserHeading,
            sessions: Vec<u64>,
        }
        let mut users: Vec<User> = Vec::new();
        for session in sessions {
            let (Some(id), name) = (session["id"].as_u64(), text(session, "user")) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let domain = text(session, "domain");
            // Account names compare without case.
            let key = format!("user:{}\\{}", domain.to_lowercase(), name.to_lowercase());
            let index = users
                .iter()
                .position(|user| user.id == key)
                .unwrap_or_else(|| {
                    users.push(User {
                        id: key,
                        name,
                        domain,
                        heading: UserHeading {
                            disconnected: true,
                            ..Default::default()
                        },
                        sessions: Vec::new(),
                    });
                    users.len() - 1
                });
            let user = &mut users[index];
            user.heading.current |= boolean(session, "current");
            user.heading.disconnected &= boolean(session, "disconnected");
            user.sessions.push(id);
        }
        users.sort_by(|a, b| {
            b.heading
                .current
                .cmp(&a.heading.current)
                .then_with(|| collation::compare(a.name, b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut groups = Vec::with_capacity(users.len() + 1);
        let mut by_session = Vec::new();
        for (index, user) in users.iter().enumerate() {
            let shared = users
                .iter()
                .any(|other| other.id != user.id && other.name.eq_ignore_ascii_case(user.name));
            groups.push(UserGroup {
                id: user.id.clone(),
                name: if shared && !user.domain.is_empty() {
                    format!("{}\\{}", user.domain, user.name)
                } else {
                    user.name.to_owned()
                },
                heading: user.heading,
            });
            by_session.extend(user.sessions.iter().map(|session| (*session, index)));
        }
        groups.push(UserGroup {
            id: "system".into(),
            name: String::new(),
            heading: UserHeading {
                system: true,
                ..Default::default()
            },
        });
        Self {
            groups,
            sessions: by_session,
        }
    }
    /// The users to group the list by under `mode`, if it groups the list now.
    pub fn grouping(sessions: &[Value], mode: UserGrouping) -> Option<Self> {
        if mode == UserGrouping::Off {
            return None;
        }
        let users = Self::new(sessions);
        mode.groups(users.users()).then_some(users)
    }
    /// How many users are signed in.
    pub fn users(&self) -> usize {
        self.groups.len() - 1
    }
    fn group_of_session(&self, session: Option<u64>) -> usize {
        session
            .and_then(|session| self.sessions.iter().find(|(id, _)| *id == session))
            .map_or(self.groups.len() - 1, |(_, group)| *group)
    }
    fn group_of(&self, process: &Value) -> usize {
        self.group_of_session(process["sessionId"].as_u64())
    }
    /// The id of the group a process belongs to.
    pub fn id_of(&self, process: &Value) -> &str {
        &self.groups[self.group_of(process)].id
    }
    /// The sessions the user of group `id` is signed in to; none for the
    /// system's group or an unknown one.
    pub fn sessions_of(&self, id: &str) -> Vec<u64> {
        let Some(group) = self.groups.iter().position(|group| group.id == id) else {
            return Vec::new();
        };
        self.sessions
            .iter()
            .filter(|(_, index)| *index == group)
            .map(|(session, _)| *session)
            .collect()
    }
}
/// "DNS Client, DHCP Client and 3 more services": at most two names.
pub fn summarize_services(names: &[String]) -> String {
    let separator = goodgood_core::i18n::text("common.listSeparator");
    if names.len() <= 2 {
        names.join(&separator)
    } else {
        goodgood_core::tr!(
            "processes.servicesSummary",
            names = names[..2].join(&separator),
            count = names.len()
        )
    }
}
/// The Name column prefers the application/file description in every view.
/// Expanded app members retain their executable identities below the app row.
/// Splits `/pattern/` words from a search so the plain text and qualifiers keep
/// using the regular parser. Quoted text is left in the plain part.
pub fn split_regex_query(raw: &str) -> (String, Vec<String>) {
    let mut plain = Vec::new();
    let mut patterns = Vec::new();
    let mut quoted = false;
    for word in raw.split_whitespace() {
        if word.matches('"').count() % 2 == 1 {
            quoted = !quoted;
        }
        if !quoted && word.len() >= 3 && word.starts_with('/') && word.ends_with('/') {
            patterns.push(word[1..word.len() - 1].to_owned());
        } else {
            plain.push(word);
        }
    }
    (plain.join(" "), patterns)
}

/// The first invalid `/pattern/` message in a query, for the search box.
pub fn regex_query_error(raw: &str) -> Option<String> {
    split_regex_query(raw)
        .1
        .iter()
        .find_map(|pattern| super::query::regex::compile(pattern).err())
}

pub fn process_rows(processes: &[Value], options: ProcessOptions<'_>) -> Vec<Row> {
    let _parents = options
        .query
        .to_lowercase()
        .contains("under")
        .then(|| ParentScope::set(processes));
    let filters = options.conditions.is_some_and(|matcher| matcher.filters());
    let filtered: Vec<Value>;
    let processes: &[Value] = if options.pinned_only || filters {
        filtered = processes
            .iter()
            .filter(|process| {
                (!options.pinned_only || options.pinned.contains(&instance_key(process)))
                    && options
                        .conditions
                        .is_none_or(|matcher| !matcher.filters() || matcher.matches(process))
            })
            .cloned()
            .collect();
        &filtered
    } else {
        processes
    };
    let mut rows = match options.users {
        Some(users) => user_rows(processes, users, &options),
        None => group_rows(&processes.iter().collect::<Vec<_>>(), &options, None).rows,
    };
    let highlighting = options.conditions.filter(|matcher| matcher.highlights());
    for row in &mut rows {
        if row.section.is_none() && row.user.is_none() {
            row.pinned = pinned_row(row, options.pinned);
            row.highlight = highlighting.is_some_and(|matcher| {
                !row.members.is_empty() && row.members.iter().any(|m| matcher.matches(m))
            });
        }
    }
    // A service host's description says nothing; the services it runs do. App
    // rows keep their exe name; other hosts list their services as detail.
    if !options.hosted.is_empty() {
        for row in &mut rows {
            if row.section.is_some() || row.members.len() > 1 {
                continue;
            }
            let Some(names) = row.raw["pid"]
                .as_u64()
                .and_then(|pid| options.hosted.get(&pid))
            else {
                continue;
            };
            if !names.is_empty() && text(&row.raw, "name").eq_ignore_ascii_case("svchost.exe") {
                row.detail = text(&row.raw, "name").to_owned();
            } else if !(options.mode == "apps" && row.depth == 0) {
                row.detail = summarize_services(names);
            }
        }
    }
    rows
}
fn pid(row: &Row) -> u64 {
    row.raw["pid"].as_u64().unwrap_or(0)
}
/// The interface's comparator: names collate in the interface language with
/// the PID breaking ties; figures compare at their displayed precision, then
/// by name in ascending order whatever the direction.
fn compare_rows(a: &Row, b: &Row, sort: &str, descending: bool) -> Ordering {
    let direct = |order: Ordering| if descending { order.reverse() } else { order };
    let by_name = || {
        a.sort_name
            .cmp(&b.sort_name)
            .then_with(|| pid(a).cmp(&pid(b)))
    };
    let order = match sort {
        "name" => direct(by_name()),
        "pid" => direct(pid(a).cmp(&pid(b))),
        "signature" => match (
            super::signatures::row_rank(a),
            super::signatures::row_rank(b),
        ) {
            (Some((pa, sa)), Some((pb, sb))) => {
                direct(pa.cmp(&pb).then_with(|| collation::compare(&sa, &sb)))
            }
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
        }
        .then_with(by_name),
        key if columns::definition(key)
            .is_some_and(|column| column.format == columns::Format::Text) =>
        {
            match (a.column_text(key), b.column_text(key)) {
                (Some(a), Some(b)) => {
                    direct(match (columns::rank(key, a), columns::rank(key, b)) {
                        (Some(a), Some(b)) => a.cmp(&b),
                        _ => collation::compare(&columns::shown(key, a), &columns::shown(key, b)),
                    })
                }
                (None, None) => Ordering::Equal,
                (None, _) => Ordering::Greater,
                (_, None) => Ordering::Less,
            }
            .then_with(by_name)
        }
        key => {
            let scale = match key {
                "cpu" | "gpu" => 10.,
                "mem" => 1. / 104858.,
                "io" | "diskRead" | "diskWrite" | "net" => 1. / 1024.,
                _ => 1.,
            };
            // Missing readings (a disk interval not measured yet) sort last either way.
            match (a.metric_value(key), b.metric_value(key)) {
                (Some(a), Some(b)) => direct((a * scale).round().total_cmp(&(b * scale).round())),
                (None, None) => Ordering::Equal,
                (None, _) => Ordering::Greater,
                (_, None) => Ordering::Less,
            }
            .then_with(by_name)
        }
    };
    order.then_with(|| a.key.cmp(&b.key))
}
/// The rows of one list, and, for a user's group, what its heading adds up.
struct Listed {
    rows: Vec<Row>,
    /// Every process the rows stand for, also those folded away.
    members: Vec<Value>,
    gpu: GpuUsage,
}
/// `<key>|<user group>`: the row key of an app group or a category heading
/// inside a user's group. Neither paths nor account names contain the bar.
pub fn scoped_key(key: &str, group: &str) -> String {
    format!("{key}|{group}")
}
/// A row key without its user group, and the group if it has one.
pub fn split_scope(key: &str) -> (&str, Option<&str>) {
    match key.rsplit_once('|') {
        Some((key, group)) => (key, Some(group)),
        None => (key, None),
    }
}
/// The list grouped by user: each group under its heading, built as the whole
/// list is without them. Groups keep their order whatever the sort.
fn user_rows(processes: &[Value], users: &UserGroups, options: &ProcessOptions<'_>) -> Vec<Row> {
    let mut parts: Vec<Vec<&Value>> = vec![Vec::new(); users.groups.len()];
    for process in processes {
        parts[users.group_of(process)].push(process);
    }
    let searching = !options.query.trim().is_empty();
    let mut out = Vec::with_capacity(processes.len() + users.groups.len());
    for (group, part) in users.groups.iter().zip(parts) {
        if part.is_empty() {
            continue;
        }
        let listed = group_rows(&part, options, Some(group));
        // Nothing of this user passes the search or the visibility rules.
        if listed.rows.is_empty() {
            continue;
        }
        let mut heading = Row::process(json!({}), 0);
        heading.key = format!("u:{}", group.id);
        heading.section = Some(USER_SECTION.into());
        heading.user = Some(group.heading);
        heading.title = if group.heading.system {
            goodgood_core::i18n::text("processes.user.system")
        } else {
            group.name.clone()
        };
        heading.raw["entryCount"] = json!(listed.members.len());
        // Beside the name: how many processes, and a user without a display.
        let count = goodgood_core::tr!("processes.total", count = listed.members.len());
        heading.detail = if group.heading.disconnected {
            format!(
                "{count} · {}",
                goodgood_core::i18n::text("processes.user.disconnected")
            )
        } else {
            count
        };
        heading.members = listed.members;
        heading.gpu = Some(listed.gpu);
        heading.expandable = true;
        heading.expanded = options.open || searching || !options.user_folds.contains(&group.id);
        let expanded = heading.expanded;
        out.push(heading);
        if expanded {
            out.extend(listed.rows.into_iter().map(|mut row| {
                row.nested = true;
                row
            }));
        }
    }
    out
}
fn group_rows(
    processes: &[&Value],
    options: &ProcessOptions<'_>,
    user: Option<&UserGroup>,
) -> Listed {
    let visible = |p: &&&Value| {
        options
            .visibility
            .is_none_or(|rules| !rules.hides_process(p))
    };
    // Inside a user's group, keys shared between groups name the group too.
    let scoped = |key: String| match user {
        Some(group) => scoped_key(&key, &group.id),
        None => key,
    };
    // Field conditions (`cpu>50 mem>500m`) and `/pattern/` regular expressions
    // narrow the rows; the rest is the plain search.
    let (plain_query, patterns) = split_regex_query(options.query);
    let parsed = super::query::parse(&plain_query, PROCESS_QUALIFIERS);
    let query = parsed.text.clone();
    let compiled: Vec<_> = patterns
        .iter()
        .map(|pattern| super::query::regex::compile(pattern))
        .collect();
    let regex_error = compiled.iter().any(Result::is_err);
    let regexes: Vec<_> = compiled.into_iter().filter_map(Result::ok).collect();
    let filtering = !query.is_empty() || !parsed.qualifiers.is_empty() || !patterns.is_empty();
    let numeric = !query.is_empty() && query.bytes().all(|b| b.is_ascii_digit());
    let matches = |p: &Value| {
        let text_fields = || {
            let ports = super::ports::summary_of_process(p).unwrap_or_default();
            let mut fields: Vec<String> = vec![
                text(p, "name").to_owned(),
                text(p, "description").to_owned(),
                text(p, "company").to_owned(),
                text(p, "path").to_owned(),
                ports,
                text(&p["webView"], "hostName").to_owned(),
                text(&p["webView"], "hostDescription").to_owned(),
                web_role(p).unwrap_or_default(),
            ];
            if let Some(pid) = p["pid"].as_u64()
                && let Some(names) = options.hosted.get(&pid)
            {
                fields.extend(names.iter().cloned());
            }
            fields
        };
        let regex_ok = !regex_error
            && regexes.iter().all(|regex| {
                let fields = text_fields();
                fields.iter().any(|field| regex.is_match(field))
                    || p["pid"]
                        .as_u64()
                        .is_some_and(|_| regex.is_match(&p["pid"].to_string()))
            });
        let plain_ok = query.is_empty()
            || (numeric && p["pid"].to_string().starts_with(&query))
            || text_fields()
                .iter()
                .any(|field| field.to_lowercase().contains(&query));
        (parsed.qualifiers.is_empty()
            || parsed.passes(
                |key| qualifier_texts(p, key),
                |key| qualifier_numbers(p, key),
            ))
            && regex_ok
            && plain_ok
    };
    let compare = |a: &Row, b: &Row| compare_rows(a, b, options.sort, options.descending);
    let named_process = |p: &Value, depth: usize| {
        let name = text(p, "name");
        let primary = service_title(p, options.hosted).unwrap_or_else(|| title(p));
        let detail = if !p["webView"].is_null() {
            process_detail(p)
        } else if primary != name {
            name.to_owned()
        } else {
            String::new()
        };
        Row::labeled(p.clone(), depth, primary, detail)
    };
    let mut top = Vec::new();
    match options.mode {
        "apps" => {
            let mut order = Vec::new();
            let mut groups: HashMap<String, Vec<&Value>> = HashMap::new();
            for p in processes.iter().filter(visible).copied() {
                let key = application_key(p);
                groups
                    .entry(key)
                    .or_insert_with_key(|key| {
                        order.push(key.clone());
                        Vec::new()
                    })
                    .push(p);
            }
            for key in order {
                let mut members = groups.remove(&key).unwrap_or_default();
                // The earliest-started member stands for the app (the details panel
                // reads the first member too).
                members.sort_by(|a, b| number(a, "createTime").total_cmp(&number(b, "createTime")));
                let Some(&first) = members.first() else {
                    continue;
                };
                let name = text(first, "name");
                let label = service_title(first, options.hosted).unwrap_or_else(|| title(first));
                let detail =
                    if !text(first, "description").is_empty() || !first["webView"].is_null() {
                        name.to_owned()
                    } else {
                        String::new()
                    };
                // A search that names the app shows all of it; otherwise only the matches.
                // A condition on a field always narrows the members.
                let named = (!query.is_empty()
                    && (label.to_lowercase().contains(&query)
                        || name.to_lowercase().contains(&query)))
                    || (!regex_error
                        && regexes
                            .iter()
                            .any(|regex| regex.is_match(&label) || regex.is_match(name)));
                let shown = if filtering && (!parsed.qualifiers.is_empty() || !named) {
                    let shown: Vec<Value> = members
                        .iter()
                        .filter(|p| matches(p))
                        .map(|p| (*p).clone())
                        .collect();
                    if shown.is_empty() {
                        continue;
                    }
                    Some(shown)
                } else {
                    None
                };
                if members.len() == 1 {
                    let detail = if first["webView"].is_null() {
                        detail
                    } else {
                        process_detail(first)
                    };
                    top.push(Row::labeled(first.clone(), 0, label, detail));
                    continue;
                }
                let mut row = Row::labeled(first.clone(), 0, label, detail);
                row.key = scoped(key);
                // Like Windows Task Manager, a group row names how many
                // processes it covers; its measurements are the sum of all.
                row.title = format!("{}({})", row.title, members.len());
                // Every member counts, also those a search leaves out.
                row.gpu = Some(gpu_usage::aggregate(
                    members.iter().map(|p| GpuUsage::of_process(p)),
                ));
                row.members = members.into_iter().cloned().collect();
                row.ports = super::ports::summary(&super::ports::union(&row.members));
                row.expandable = true;
                row.expanded = options.open
                    || options.expanded.contains(&row.key)
                    // A figure that keeps changing must not open and close the group
                    // from one sample to the next: a condition opens it whenever it applies.
                    || shown.as_ref().is_some_and(|items| {
                        !parsed.qualifiers.is_empty() || items.len() < row.members.len()
                    });
                row.visible_members = shown;
                top.push(row);
            }
        }
        "tree" => {
            return tree_rows(
                processes,
                options,
                filtering,
                &matches,
                &named_process,
                user.is_some(),
            );
        }
        _ => {
            top = processes
                .iter()
                .filter(visible)
                .filter(|p| matches(p))
                .map(|p| named_process(p, 0))
                .collect();
        }
    }
    top.sort_by(compare);
    // A user's heading adds up its top-level rows, as a category heading does.
    let (members, gpu) = if user.is_some() {
        (
            top.iter().flat_map(|row| row.members.clone()).collect(),
            gpu_usage::aggregate(top.iter().map(Row::gpu_usage)),
        )
    } else {
        Default::default()
    };
    let mut out = Vec::new();
    // Like Windows Task Manager: sorted by name, apps come first under their
    // own heading. Other sorts keep one list. Pinned processes stay at the
    // very top whatever the sort, including above the category headings.
    if options.sort == "name" {
        let (pinned_top, rest): (Vec<_>, Vec<_>) = top
            .into_iter()
            .partition(|row| pinned_row(row, options.pinned));
        if !pinned_top.is_empty() {
            append_groups(pinned_top, &compare, options.pinned, &mut out);
        }
        for section in ["apps", "background", "windows"] {
            let grouped: Vec<_> = rest
                .iter()
                .filter(|r| {
                    let app = r.members.iter().any(|p| boolean(p, "appWindow"));
                    let system = r.members.iter().all(|p| boolean(p, "windowsProcess"));
                    match section {
                        "apps" => app,
                        "windows" => !app && system,
                        _ => !app && !system,
                    }
                })
                .cloned()
                .collect();
            if grouped.is_empty() {
                continue;
            }
            let mut heading = Row::process(json!({}), 0);
            heading.key = scoped(format!("s:{section}"));
            heading.section = Some(section.into());
            heading.title = goodgood_core::i18n::text(&format!("processes.section.{section}"));
            heading.members = grouped.iter().flat_map(|r| r.members.clone()).collect();
            // Top-level rows only: a group's usage already includes its members.
            heading.gpu = Some(gpu_usage::aggregate(grouped.iter().map(Row::gpu_usage)));
            heading.raw["entryCount"] = json!(grouped.len());
            heading.expandable = true;
            heading.expanded = options.open || !options.sections.contains(section) || filtering;
            let expanded = heading.expanded;
            out.push(heading);
            if expanded {
                append_groups(grouped, &compare, options.pinned, &mut out);
            }
        }
    } else {
        top.sort_by_key(|row| !pinned_row(row, options.pinned));
        append_groups(top, &compare, options.pinned, &mut out);
    }
    Listed {
        rows: out,
        members,
        gpu,
    }
}
fn parent_of<'a>(process: &Value, by_pid: &HashMap<u64, &'a Value>) -> Option<&'a Value> {
    parent_by(process, |pid| by_pid.get(&pid).copied())
}

/// The process that started `process`, found by `find`: its `ppid` unless that
/// is 0, the process itself, or a PID that was reused after `process` started.
fn parent_by<'a>(process: &Value, find: impl Fn(u64) -> Option<&'a Value>) -> Option<&'a Value> {
    process["ppid"]
        .as_u64()
        .filter(|ppid| *ppid != 0)
        .and_then(find)
        .filter(|parent| parent["pid"] != process["pid"] && parent_predates(parent, process))
}

/// Only actual parents are expanded; leaves that later gain children stay folded.
pub fn tree_parents(processes: &[Value]) -> HashSet<String> {
    let by_pid: HashMap<u64, &Value> = processes
        .iter()
        .filter_map(|process| process["pid"].as_u64().map(|pid| (pid, process)))
        .collect();
    processes
        .iter()
        .filter_map(|process| parent_of(process, &by_pid))
        .map(identity)
        .collect()
}

/// Adds every visible descendant under `key` in tree order, once.
fn collect_branch(
    children: &HashMap<String, Vec<&Value>>,
    key: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<Value>,
) {
    for child in children.get(key).into_iter().flatten() {
        let id = identity(child);
        if seen.insert(id.clone()) {
            out.push((*child).clone());
            collect_branch(children, &id, seen, out);
        }
    }
}

/// The process tree: children under the process that started them, each level
/// sorted on its own. While searching, the ancestors of matches stay in place.
fn tree_rows(
    processes: &[&Value],
    options: &ProcessOptions<'_>,
    searching: bool,
    matches: &impl Fn(&Value) -> bool,
    named: &impl Fn(&Value, usize) -> Row,
    totals: bool,
) -> Listed {
    let visible_process = |p: &&&Value| {
        options
            .visibility
            .is_none_or(|rules| !rules.hides_process(p))
    };
    let by_pid: HashMap<u64, &Value> = processes
        .iter()
        .filter(visible_process)
        .filter_map(|p| p["pid"].as_u64().map(|pid| (pid, *p)))
        .collect();
    // A parent must predate its child; otherwise the parent PID was reused.
    let mut children: HashMap<String, Vec<&Value>> = HashMap::new();
    let mut roots = Vec::new();
    for p in processes.iter().filter(visible_process).copied() {
        let parent = parent_of(p, &by_pid);
        // Task Manager keeps apps and the programs the shell started at the
        // top level, and does not nest services under the service manager.
        // Their own children stay below them, so each group adds up as one
        // branch instead of disappearing under Windows Explorer.
        let detached = parent.is_some_and(|parent| {
            (boolean(p, "appWindow") && application_key(parent) != application_key(p))
                || text(parent, "name").eq_ignore_ascii_case("services.exe")
                || text(parent, "name").eq_ignore_ascii_case("explorer.exe")
        });
        match parent {
            Some(parent) if !detached => {
                children.entry(identity(parent)).or_default().push(p);
            }
            _ => roots.push(p),
        }
    }
    let mut visible = HashSet::new();
    if searching {
        for process in processes
            .iter()
            .filter(visible_process)
            .filter(|p| matches(p))
            .copied()
        {
            let mut current = Some(process);
            while let Some(p) = current {
                if !visible.insert(identity(p)) {
                    break;
                }
                current = parent_of(p, &by_pid);
            }
        }
    }
    struct Walk<'a, F> {
        children: &'a HashMap<String, Vec<&'a Value>>,
        visible: &'a HashSet<String>,
        searching: bool,
        open: bool,
        expanded: &'a HashSet<String>,
        folded: &'a HashSet<String>,
        depth_limit: usize,
        subtree_sums: bool,
        pinned: &'a HashSet<String>,
        named: &'a F,
        sort: &'a str,
        descending: bool,
        seen: HashSet<String>,
        out: Vec<Row>,
    }
    impl<F: Fn(&Value, usize) -> Row> Walk<'_, F> {
        fn level(&mut self, list: &[&Value], depth: usize) {
            let mut level: Vec<Row> = list
                .iter()
                .filter(|p| !self.searching || self.visible.contains(&identity(p)))
                .map(|p| {
                    let mut row = (self.named)(p, depth);
                    row.expandable = self.children.get(&row.key).is_some_and(|c| !c.is_empty());
                    let default_open = self.depth_limit > 0
                        && depth < self.depth_limit
                        && !self.folded.contains(&row.key);
                    row.expanded = row.expandable
                        && (self.searching
                            || self.open
                            || self.expanded.contains(&row.key)
                            || default_open);
                    row
                })
                .collect();
            for row in &mut level {
                if !row.expandable {
                    continue;
                }
                let mut members = vec![row.raw.clone()];
                collect_branch(self.children, &row.key, &mut HashSet::new(), &mut members);
                if members.len() > 1 {
                    // The count names the branch, as Windows Task Manager
                    // does for apps and service groups, expanded or folded.
                    row.title = format!("{}({})", row.title, members.len());
                    if self.subtree_sums {
                        row.gpu = Some(gpu_usage::aggregate(
                            members.iter().map(GpuUsage::of_process),
                        ));
                        row.sum_members = Some(members);
                    }
                }
            }
            level.sort_by(|a, b| compare_rows(a, b, self.sort, self.descending));
            level.sort_by_key(|row| !pinned_row(row, self.pinned));
            for row in level {
                if !self.seen.insert(row.key.clone()) {
                    continue;
                }
                let (key, expanded) = (row.key.clone(), row.expanded);
                self.out.push(row);
                if expanded && let Some(list) = self.children.get(&key) {
                    self.level(list, depth + 1);
                }
            }
        }
    }
    let mut walk = Walk {
        children: &children,
        visible: &visible,
        searching,
        open: options.open,
        expanded: options.tree_expanded,
        folded: options.tree_folded,
        depth_limit: options.tree_depth,
        subtree_sums: options.subtree_sums,
        pinned: options.pinned,
        named,
        sort: options.sort,
        descending: options.descending,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    walk.level(&roots, 0);
    // A user's heading adds up the whole tree, folded branches included;
    // while searching, the matches and the ancestors shown with them.
    let (members, gpu) = if totals {
        let shown: Vec<&Value> = processes
            .iter()
            .filter(visible_process)
            .filter(|p| !searching || visible.contains(&identity(p)))
            .copied()
            .collect();
        (
            shown.iter().map(|p| (*p).clone()).collect(),
            gpu_usage::aggregate(shown.iter().map(|p| GpuUsage::of_process(p))),
        )
    } else {
        Default::default()
    };
    Listed {
        rows: walk.out,
        members,
        gpu,
    }
}
fn append_groups(
    rows: Vec<Row>,
    compare: &impl Fn(&Row, &Row) -> Ordering,
    pinned: &HashSet<String>,
    out: &mut Vec<Row>,
) {
    for row in rows {
        let children = if row.expanded && row.expandable {
            let mut children: Vec<_> = row
                .visible_members
                .as_ref()
                .unwrap_or(&row.members)
                .iter()
                .map(|p| {
                    let label = web_role(p).unwrap_or_else(|| text(p, "name").into());
                    let detail = if p["webView"].is_null() {
                        String::new()
                    } else {
                        title(p)
                    };
                    Row::labeled(p.clone(), 1, label, detail)
                })
                .collect();
            children.sort_by(compare);
            children.sort_by_key(|row| !pinned_row(row, pinned));
            children
        } else {
            Vec::new()
        };
        out.push(row);
        out.extend(children);
    }
}

pub const CPU_TEMPERATURE_SERIES: &str = "derived.cpuTemperature";

/// Match the live figure for each sample, before the available source changes.
pub fn cpu_temperature(hw: &Value) -> Option<f64> {
    let sensors = &hw["cpuSensors"];
    sensors["packageCelsius"]
        .as_f64()
        .or_else(|| {
            values(&sensors["coreTemperatures"])
                .iter()
                .filter_map(|core| core["celsius"].as_f64())
                .reduce(f64::max)
        })
        .or_else(|| {
            values(&hw["thermal"])
                .iter()
                .filter_map(|zone| zone["celsius"].as_f64())
                .reduce(f64::max)
        })
}

/// The CPU temperature reading chosen for alerts: the package or mean core
/// temperature for `Average`, or the hottest core for `PeakCore`.
pub fn cpu_temperature_for(
    hw: &Value,
    source: goodgood_core::alerts::TemperatureSource,
) -> Option<f64> {
    let sensors = &hw["cpuSensors"];
    let cores = values(&sensors["coreTemperatures"])
        .iter()
        .filter_map(|core| core["celsius"].as_f64())
        .collect::<Vec<_>>();
    let package = sensors["packageCelsius"].as_f64();
    let thermal = values(&hw["thermal"])
        .iter()
        .filter_map(|zone| zone["celsius"].as_f64())
        .reduce(f64::max);
    match source {
        goodgood_core::alerts::TemperatureSource::Average => {
            if let Some(package) = package {
                Some(package)
            } else if !cores.is_empty() {
                Some(cores.iter().sum::<f64>() / cores.len() as f64)
            } else {
                thermal
            }
        }
        goodgood_core::alerts::TemperatureSource::PeakCore => {
            cores.into_iter().reduce(f64::max).or(package).or(thermal)
        }
    }
}

pub struct Timeline {
    pub samples: HashMap<String, VecDeque<(f64, Option<f64>)>>,
    /// Sample times of the process and app histories, oldest first.
    times: VecDeque<f64>,
    /// CPU and private working set keyed by a stable process lifetime identity.
    processes: HashMap<String, Usage>,
    /// The same per app (group key): totals of whichever members ran at the time.
    groups: HashMap<String, Usage>,
    /// An app that runs for several users at once keeps a history for each of
    /// them too, by `UserGroup::id`, as long as it runs; an app of one user
    /// has its history in `groups`.
    shared: HashMap<String, Vec<(String, Usage)>>,
    /// Counts pushes; usage not updated in the latest one belongs to an exited process.
    tick: u64,
}

/// Rolling CPU and memory of one process or app, aligned with the end of `Timeline::times`.
#[derive(Default)]
struct Usage {
    /// Newest last; NaN marks an unknown sample.
    cpu: VecDeque<f64>,
    mem: VecDeque<f64>,
    /// The app a process belongs to, when it can share an app row with others.
    /// A process without one is checked again in case its path or WebView
    /// details arrive later.
    app: Option<String>,
    origin: (usize, bool),
    tick: u64,
    /// A process's session, which it keeps for life.
    session: Option<u64>,
    /// An app's usage: the user group its members last all belonged to.
    owner: String,
}
impl Usage {
    fn push(&mut self, cpu: f64, mem: f64, keep: usize) {
        self.cpu.push_back(cpu);
        self.mem.push_back(mem);
        while self.cpu.len() > keep {
            self.cpu.pop_front();
            self.mem.pop_front();
        }
    }
}

/// Device histories survive collection reordering and never follow a reused array slot.
pub fn series_key(snapshot: &Value, path: &str) -> String {
    let mut parts = path.split('.');
    if parts.next() != Some("hardware") {
        return path.into();
    }
    let Some(collection) = parts.next() else {
        return path.into();
    };
    if !matches!(collection, "disks" | "nics" | "gpus" | "batteries") {
        return path.into();
    }
    let Some(index) = parts.next().and_then(|p| p.parse::<usize>().ok()) else {
        return path.into();
    };
    let item = &snapshot["hardware"][collection][index];
    let identity = if collection == "disks" {
        item["info"]["index"].to_string()
    } else {
        text(&item["info"], "id").into()
    };
    let remainder = parts.collect::<Vec<_>>().join(".");
    format!("hardware.{collection}.{identity}.{remainder}")
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            samples: HashMap::new(),
            times: VecDeque::new(),
            processes: HashMap::new(),
            groups: HashMap::new(),
            shared: HashMap::new(),
            tick: 0,
        }
    }
    /// A series by key: device metrics, or `process.<identity>.cpu|mem` and
    /// `group.<app key>.cpu|mem`, which every live process and app keeps from
    /// its first sample, so a newly selected row's charts are already full.
    /// `group.<app key>|<user group>` is the app's processes of one user.
    pub fn points(&self, key: &str) -> Option<Vec<(f64, Option<f64>)>> {
        let points = |usage: &Usage, metric: &str| {
            let values = match metric {
                "cpu" => &usage.cpu,
                "mem" => &usage.mem,
                _ => return None,
            };
            let skip = self.times.len().saturating_sub(values.len());
            Some(
                self.times
                    .iter()
                    .skip(skip)
                    .zip(values)
                    .map(|(&at, &value)| (at, (!value.is_nan()).then_some(value)))
                    .collect(),
            )
        };
        if let Some(rest) = key.strip_prefix("process.") {
            // The same lifetime identity used by selection and process rows.
            let (id, metric) = rest.rsplit_once('.')?;
            let usage = self.processes.get(id)?;
            return points(usage, metric);
        }
        if let Some(rest) = key.strip_prefix("group.") {
            let (id, metric) = rest.rsplit_once('.')?;
            let (app, user) = split_scope(id);
            if let Some(user) = user
                && let Some(users) = self.shared.get(app)
            {
                return points(&users.iter().find(|(id, _)| id == user)?.1, metric);
            }
            // An app of one user: all of it is that user's.
            return points(self.groups.get(app)?, metric);
        }
        self.samples
            .get(key)
            .map(|list| list.iter().copied().collect())
    }
    pub fn push(&mut self, snapshot: &Value, interval: f64) {
        let now = number(snapshot, "timestamp");
        if !now.is_finite() {
            return;
        }
        let last = self
            .samples
            .values()
            .find_map(|v| v.back().map(|p| p.0))
            .or_else(|| self.times.back().copied());
        if last == Some(now) {
            return;
        }
        if last.is_some_and(|previous| now < previous) {
            self.samples.clear();
            self.times.clear();
            self.processes.clear();
            self.groups.clear();
            self.shared.clear();
        }
        fn flatten(prefix: &str, value: &Value, out: &mut Vec<(String, Option<f64>)>) {
            match value {
                Value::Number(n) => out.push((prefix.into(), n.as_f64())),
                Value::Null => out.push((prefix.into(), None)),
                Value::Array(a) => {
                    for (i, v) in a.iter().enumerate() {
                        flatten(&format!("{prefix}.{i}"), v, out)
                    }
                }
                Value::Object(o) => {
                    for (k, v) in o {
                        if matches!(k.as_str(), "info" | "threads" | "boardSensors" | "limits")
                            || (prefix == "hardware.cpuSensors" && k == "cores")
                        {
                            continue;
                        }
                        flatten(&format!("{prefix}.{k}"), v, out)
                    }
                }
                _ => {}
            }
        }
        let mut metrics = Vec::with_capacity(128);
        flatten("system", &snapshot["system"], &mut metrics);
        flatten("hardware", &snapshot["hardware"], &mut metrics);
        for (key, _) in &mut metrics {
            *key = series_key(snapshot, key);
        }
        let hardware = &snapshot["hardware"];
        metrics.extend([
            (CPU_TEMPERATURE_SERIES.into(), cpu_temperature(hardware)),
            ("totals.disk".into(), disk_rate(values(&hardware["disks"]))),
            (
                "totals.network".into(),
                Some(
                    values(&hardware["nics"])
                        .iter()
                        .map(|n| number(n, "rx") + number(n, "tx"))
                        .sum(),
                ),
            ),
            (
                "totals.gpu".into(),
                values(&hardware["gpus"])
                    .iter()
                    .filter_map(|g| g["util"].as_f64())
                    .reduce(f64::max),
            ),
        ]);
        let oldest = now - interval * 64. - 250.;
        // Samples further apart than the interval (the slower cadence while the
        // window is minimized or in the tray, a pause, a missed sample) join up,
        // while only an unknown reading breaks a curve.
        let mut record = |key: String, value: Option<f64>| {
            if value.is_some() || self.samples.contains_key(&key) {
                let list = self.samples.entry(key).or_default();
                list.push_back((now, value));
                while list.len() > 2 && list[1].0 < oldest {
                    list.pop_front();
                }
            }
        };
        for (key, value) in metrics {
            record(key, value);
        }
        self.push_usage(snapshot, now, oldest);
        self.samples.retain(|_, list| {
            if list.back().map(|p| p.0) != Some(now) {
                list.push_back((now, None));
                while list.len() > 2 && list[1].0 < oldest {
                    list.pop_front();
                }
            }
            list.iter().any(|(_, v)| v.is_some())
        });
    }
    /// Records every process and app, dropping exited ones.
    fn push_usage(&mut self, snapshot: &Value, now: f64, oldest: f64) {
        // Sparse samples join up here too (see `push`).
        self.times.push_back(now);
        while self.times.len() > 2 && self.times[1] < oldest {
            self.times.pop_front();
        }
        let keep = self.times.len();
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        for p in values(&snapshot["processes"]) {
            if p["pid"].as_u64().is_none() {
                continue;
            }
            let usage = self.processes.entry(identity(p)).or_default();
            if usage.tick == tick {
                continue;
            }
            usage.tick = tick;
            let fresh = usage.cpu.is_empty();
            if fresh {
                usage.session = p["sessionId"].as_u64();
            }
            if fresh || usage.app.is_none() {
                let origin = (text(p, "path").len(), p["webView"].is_null());
                if fresh || usage.origin != origin {
                    let app = application_key(p);
                    usage.app = (!app.starts_with("g:instance:")).then_some(app);
                    usage.origin = origin;
                }
            }
            let reading = |key: &str| {
                if boolean(p, "stale")
                    || boolean(p, "sampleReused")
                    || boolean(p, "countersPending")
                {
                    f64::NAN
                } else {
                    p[key].as_f64().unwrap_or(f64::NAN)
                }
            };
            usage.push(reading("cpu"), reading("privateWs"), keep);
        }
        self.processes.retain(|_, usage| usage.tick == tick);
        // Missing process readings also leave a gap in their app's aggregate.
        let latest = |values: &VecDeque<f64>| values.back().copied().unwrap_or(f64::NAN);
        // Each app's totals, the user group of its first member and whether
        // another member belongs to another group.
        let users = UserGroups::new(values(&snapshot["sessions"]));
        let mut totals: HashMap<&str, (f64, f64, usize, bool)> = HashMap::new();
        for usage in self.processes.values() {
            if let Some(app) = &usage.app {
                let group = users.group_of_session(usage.session);
                let sum = totals.entry(app).or_insert((0., 0., group, false));
                sum.0 += latest(&usage.cpu);
                sum.1 += latest(&usage.mem);
                sum.3 |= sum.2 != group;
            }
        }
        for (app, (cpu, mem, group, several)) in totals {
            if !self.groups.contains_key(app) {
                self.groups.insert(app.to_owned(), Usage::default());
            }
            if let Some(usage) = self.groups.get_mut(app) {
                if several {
                    // Another user started the app: its history so far is
                    // that of the user who ran it alone.
                    if !self.shared.contains_key(app) {
                        let alone = (!usage.owner.is_empty()).then(|| {
                            (
                                usage.owner.clone(),
                                Usage {
                                    cpu: usage.cpu.clone(),
                                    mem: usage.mem.clone(),
                                    ..Default::default()
                                },
                            )
                        });
                        self.shared
                            .insert(app.to_owned(), alone.into_iter().collect());
                    }
                } else if usage.owner != users.groups[group].id {
                    usage.owner.clone_from(&users.groups[group].id);
                }
                usage.tick = tick;
                usage.push(cpu, mem, keep);
            }
        }
        self.groups.retain(|_, usage| usage.tick == tick);
        if self.shared.is_empty() {
            return;
        }
        let mut sums: HashMap<(&str, usize), (f64, f64)> = HashMap::new();
        for usage in self.processes.values() {
            if let Some(app) = usage.app.as_deref()
                && self.shared.contains_key(app)
            {
                let sum = sums
                    .entry((app, users.group_of_session(usage.session)))
                    .or_default();
                sum.0 += latest(&usage.cpu);
                sum.1 += latest(&usage.mem);
            }
        }
        for ((app, group), (cpu, mem)) in sums {
            let Some(list) = self.shared.get_mut(app) else {
                continue;
            };
            let id = &users.groups[group].id;
            let index = list
                .iter()
                .position(|(user, _)| user == id)
                .unwrap_or_else(|| {
                    list.push((id.clone(), Usage::default()));
                    list.len() - 1
                });
            let usage = &mut list[index].1;
            usage.tick = tick;
            usage.push(cpu, mem, keep);
        }
        self.shared.retain(|_, list| {
            list.retain(|(_, usage)| usage.tick == tick);
            !list.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_columns(count: usize, width: f32, height: f32, previous: usize) -> usize {
        core_grid_columns(
            &CoreGrid {
                count,
                width,
                height,
                cell_width: 150.,
                cell_height: 80.,
                header_height: 22.,
                gap: 6.,
            },
            previous,
        )
    }

    #[test]
    fn processor_grid_fills_its_rows_where_a_full_grid_fits() {
        // 32 processors: seven columns give larger plots and three empty
        // slots, eight fill four rows.
        assert_eq!(core_columns(32, 1265., 600., 0), 8);
        assert_eq!(core_columns(32, 1265., 600., 7), 8);
        for (count, columns) in [(20, 5), (24, 6), (16, 4), (12, 4), (8, 4), (4, 2)] {
            assert_eq!(core_columns(count, 1265., 600., 0), columns, "{count}");
        }
        // The full grid of two rows is kept over a larger plot with a gap.
        assert_eq!(core_columns(14, 1265., 600., 0), 7);
    }

    #[test]
    fn processor_grid_leaves_slots_empty_where_no_full_grid_fits() {
        // 22 processors fill 2 × 11 or 11 × 2: too tall and too wide here.
        assert_eq!(core_columns(22, 1265., 600., 0), 6);
        // Eight columns no longer fit, and eight rows would be too flat.
        assert_eq!(core_columns(32, 1200., 600., 0), 7);
        // A prime count fills one row only, which is too wide here.
        assert_eq!(core_columns(13, 1265., 600., 0), 5);
        // Where that row fits, its narrow cards give way to much larger
        // plots in three rows.
        assert_eq!(core_columns(13, 2100., 600., 0), 5);
    }

    #[test]
    fn processor_grid_keeps_its_columns_within_the_dead_band() {
        // Both fill their rows and their plots differ by a few percent.
        let fresh = core_columns(24, 1265., 470., 0);
        let other = if fresh == 6 { 8 } else { 6 };
        assert_eq!(core_columns(24, 1265., 470., other), other);
        // Nothing fits the height: as many columns as the width takes.
        assert_eq!(core_columns(32, 1265., 200., 0), 8);
    }

    #[test]
    fn executable_names_match_case_variants_in_non_ascii_names() {
        for (left, right) in [
            ("EDITOR.EXE", "editor.exe"),
            ("Редактор.exe", "РЕДАКТОР.EXE"),
            ("Éditeur.exe", "éditeur.EXE"),
            ("ΟΣ-1.EXE", "ος-1.exe"),
        ] {
            assert!(same_executable_name(left, right), "{left} != {right}");
        }
        assert!(!same_executable_name("Редактор.exe", "Другой.exe"));
        assert!(!same_executable_name("editor.exe", "editor.exe.bak"));
    }

    #[test]
    fn name_and_image_columns_keep_their_roles_in_every_view() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"zeta.exe","description":"Alpha App","appWindow":true}),
            json!({"pid":2,"createTime":2,"name":"alpha.exe","description":"Zulu App","appWindow":true}),
        ];
        for mode in ["apps", "list", "tree"] {
            let rows = rows_of(&processes, mode, "", "name", false, &HashMap::new());
            assert_eq!(pids(&rows), [1, 2]);
            let first = rows.iter().find(|row| row.section.is_none()).unwrap();
            assert_eq!(first.title, "Alpha App");
            assert_eq!(first.detail, "zeta.exe");
            assert_eq!(first.column_text("imageName"), Some("zeta.exe"));
        }
        let unknown = rows_of(
            &[json!({"pid":3,"createTime":1,"name":"unknown.exe"})],
            "list",
            "",
            "cpu",
            false,
            &HashMap::new(),
        );
        assert_eq!(unknown[0].title, "unknown.exe");
        assert!(unknown[0].detail.is_empty());
    }

    #[test]
    fn priority_columns_sort_by_level_not_by_name() {
        let io = ["normal", "veryLow", "high", "low", "critical"];
        let processes = ["normal", "veryLow", "belowNormal", "low", "medium"]
            .iter()
            .enumerate()
            .map(|(i, level)| {
                json!({"pid":i + 1,"createTime":i + 1,"name":format!("p{i}.exe"),
                    "memoryPriority":level,"ioPriority":io[i]})
            })
            .collect::<Vec<_>>();
        let order = |key: &str, descending| {
            rows_of(&processes, "list", "", key, descending, &HashMap::new())
                .iter()
                .map(|row| row.column_text(key).unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order("memoryPriority", false),
            ["veryLow", "low", "medium", "belowNormal", "normal"]
        );
        assert_eq!(
            order("ioPriority", true),
            ["critical", "high", "normal", "low", "veryLow"]
        );
    }

    #[test]
    fn architecture_sorts_by_the_label_it_shows() {
        let processes = ["x86", "arm64", "x64", "arm"]
            .iter()
            .enumerate()
            .map(|(i, arch)| json!({"pid":i + 1,"createTime":i + 1,"name":format!("p{i}.exe"),"architecture":arch}))
            .collect::<Vec<_>>();
        for descending in [false, true] {
            let shown = rows_of(
                &processes,
                "list",
                "",
                "architecture",
                descending,
                &HashMap::new(),
            )
            .iter()
            .map(|row| {
                columns::shown("architecture", row.column_text("architecture").unwrap())
                    .into_owned()
            })
            .collect::<Vec<_>>();
            let mut expected = shown.clone();
            expected.sort_by(|a, b| collation::compare(a, b));
            if descending {
                expected.reverse();
            }
            assert_eq!(shown, expected);
        }
    }

    #[test]
    fn optional_process_columns_keep_instance_identity_and_group_resource_totals() {
        let processes = vec![
            json!({"pid":1,"ppid":9,"sessionId":1,"basePriority":8,"createTime":100,"name":"sample.exe","path":"C:/sample.exe","company":"Example","version":"1.0","architecture":"x64","elevated":false,"commandLine":"sample.exe --one","workingSet":1000,"cpuUserTime":200,"ioReadTotal":400,"virtualSize":2_199_023_255_552u64,"peakWorkingSet":3000,"gpuDedicated":0,"gpuShared":null}),
            json!({"pid":2,"ppid":9,"sessionId":1,"basePriority":8,"createTime":200,"name":"sample.exe","path":"C:/sample.exe","company":"Example","version":"1.0","architecture":"x64","elevated":true,"commandLine":"sample.exe --two","workingSet":2000,"cpuUserTime":300,"ioReadTotal":600,"virtualSize":2_199_023_255_552u64,"peakWorkingSet":4000,"gpuDedicated":4096,"gpuShared":2048}),
        ];
        let rows = rows_of(&processes, "apps", "", "workingSet", true, &HashMap::new());
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.metric("workingSet"), Some(3000.));
        assert_eq!(row.metric("cpuUserTime"), Some(500.));
        assert_eq!(row.metric("ioReadTotal"), Some(1000.));
        assert_eq!(row.metric("gpuDedicated"), Some(4096.));
        assert_eq!(row.metric("gpuShared"), None);
        for key in [
            "pid",
            "ppid",
            "sessionId",
            "createTime",
            "basePriority",
            "virtualSize",
            "peakWorkingSet",
        ] {
            assert_eq!(row.metric(key), None);
        }
        assert_eq!(row.column_text("path"), Some("C:/sample.exe"));
        assert_eq!(row.column_text("company"), Some("Example"));
        // Shared facts show on the app row; differing ones only on each process.
        assert_eq!(row.column_text("version"), Some("1.0"));
        assert_eq!(row.column_text("architecture"), Some("x64"));
        assert_eq!(row.column_text("commandLine"), None);
        assert_eq!(row.metric("elevated"), None);
        let process = Row::process(processes[0].clone(), 0);
        assert_eq!(process.metric("ppid"), Some(9.));
        assert_eq!(process.metric("basePriority"), Some(8.));
        assert_eq!(process.metric("virtualSize"), Some(2_199_023_255_552.));
        assert_eq!(process.metric("peakWorkingSet"), Some(3000.));
        assert_eq!(process.metric("gpuDedicated"), Some(0.));
        assert_eq!(process.column_text("imageName"), Some("sample.exe"));
        assert_eq!(process.column_text("commandLine"), Some("sample.exe --one"));
        assert_eq!(process.metric("elevated"), Some(0.));
        // A cached per-instance fact isn't waiting on the counter query.
        let mut reused = processes[0].clone();
        reused["sampleReused"] = json!(true);
        let reused = Row::process(reused, 0);
        assert!(!reused.native_pending("elevated"));
        assert!(reused.native_pending("workingSet"));
        // Sampled priority levels wait on the query like the figures; the
        // other text columns don't.
        assert!(reused.native_pending("ioPriority"));
        assert!(reused.native_pending("memoryPriority"));
        assert!(!reused.native_pending("version"));
        assert!(!reused.native_pending("commandLine"));
    }

    #[test]
    fn extra_text_and_numeric_columns_sort_with_missing_values_last() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"one.exe","company":"Team10","workingSet":40}),
            json!({"pid":2,"createTime":2,"name":"two.exe","company":"Team2","workingSet":20}),
            json!({"pid":3,"createTime":3,"name":"three.exe"}),
        ];
        assert_eq!(
            pids(&rows_of(
                &processes,
                "list",
                "",
                "company",
                false,
                &HashMap::new()
            )),
            [2, 1, 3]
        );
        assert_eq!(
            pids(&rows_of(
                &processes,
                "list",
                "",
                "company",
                true,
                &HashMap::new()
            )),
            [1, 2, 3]
        );
        assert_eq!(
            pids(&rows_of(
                &processes,
                "list",
                "",
                "workingSet",
                false,
                &HashMap::new()
            )),
            [2, 1, 3]
        );
        assert_eq!(
            pids(&rows_of(
                &processes,
                "list",
                "",
                "workingSet",
                true,
                &HashMap::new()
            )),
            [1, 2, 3]
        );
    }
    fn rows_of(
        processes: &[Value],
        mode: &str,
        query: &str,
        sort: &str,
        descending: bool,
        hosted: &HashMap<u64, Vec<String>>,
    ) -> Vec<Row> {
        let empty = HashSet::new();
        process_rows(
            processes,
            ProcessOptions {
                mode,
                query,
                sort,
                descending,
                expanded: &empty,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted,
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        )
    }
    #[test]
    fn field_conditions_narrow_the_list_tree_and_app_views() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"a.exe","path":"C:/a/a.exe","company":"Contoso",
                "cpu":80.0,"privateWs":2_147_483_648u64,"threads":9,"elevated":true,"architecture":"x64"}),
            json!({"pid":2,"ppid":1,"createTime":2,"name":"b.exe","path":"C:/b/b.exe",
                "cpu":10.0,"privateWs":1_048_576u64,"elevated":false}),
            json!({"pid":3,"ppid":1,"createTime":3,"name":"b.exe","path":"C:/b/b.exe",
                "cpu":60.0,"privateWs":4096u64,"diskRead":3_145_728u64,"diskWrite":0,
                "ioReadTotal":5_368_709_120u64,"ioWriteTotal":0,"netSent":1024,"netReceived":2048,"sessionId":2}),
        ];
        let found = |mode: &str, query: &str| {
            pids(&rows_of(
                &processes,
                mode,
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(found("list", ""), [1, 2, 3]);
        assert_eq!(found("list", "cpu>50"), [1, 3]);
        assert_eq!(found("list", "mem>1g"), [1]);
        assert_eq!(found("list", "cpu>50 mem<1m"), [3]);
        assert_eq!(found("list", "mem>=1mb mem<2g"), [2]);
        assert_eq!(found("list", "elevated:yes"), [1]);
        // pid 3's `elevated` was never read: neither yes nor no.
        assert_eq!(found("list", "elevated:no"), [2]);
        assert_eq!(found("list", "MEM>1G"), [1]);
        assert_eq!(found("list", "read>2m"), [3]);
        assert_eq!(found("list", "read>2m write=0"), [3]);
        assert_eq!(found("list", "tread>4g"), [3]);
        assert_eq!(found("list", "net=3k"), [3]);
        assert_eq!(found("list", "session:2"), [3]);
        assert_eq!(found("list", "twrite=0"), [3]);
        assert_eq!(found("list", "net<1m"), [3]);
        // Readings that are not there: an unread identity has no network
        // figure, and a pending row has no counters, only its identity.
        let unread = vec![
            json!({"pid":4,"ppid":1,"createTime":-1,"name":"c.exe","netSent":0,"netReceived":0}),
            json!({"pid":5,"ppid":1,"createTime":5,"name":"d.exe","countersPending":true,
                "sessionId":0,"diskRead":0}),
        ];
        // Memory in bytes, and GPU memory as dedicated plus shared.
        let memory = vec![
            json!({"pid":1,"createTime":1,"name":"a.exe","workingSet":2_097_152u64,
                "virtualSize":4_294_967_296u64,"peakWorkingSet":3_145_728u64,
                "gpuDedicated":1_048_576u64,"gpuShared":2_097_152u64}),
            json!({"pid":2,"createTime":2,"name":"b.exe","workingSet":100,"gpuDedicated":null}),
            // Read, small, and zero: a reading of zero is a reading.
            json!({"pid":3,"createTime":3,"name":"c.exe","workingSet":50,"virtualSize":4096,
                "peakWorkingSet":100,"gpuDedicated":0,"gpuShared":0}),
            // One of the two GPU counters read: it is the sum of what is there.
            json!({"pid":4,"createTime":4,"name":"d.exe","workingSet":60,"gpuDedicated":2_097_152u64}),
            // Counters pending: no memory figures yet, but GPU readings stand.
            json!({"pid":5,"createTime":5,"name":"e.exe","countersPending":true,
                "workingSet":0,"virtualSize":0,"peakWorkingSet":0,"gpuDedicated":1_048_576u64,
                "gpuShared":0}),
        ];
        let sized = |query: &str| {
            pids(&rows_of(
                &memory,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(sized("ws>1m"), [1]);
        assert_eq!(sized("ws<1m"), [2, 3, 4]);
        assert_eq!(sized("ws=0"), Vec::<u64>::new());
        assert_eq!(sized("virt>2g"), [1]);
        assert_eq!(sized("virt<2g"), [3]);
        assert_eq!(sized("peak>=3m"), [1]);
        assert_eq!(sized("peak<1m"), [3]);
        assert_eq!(sized("gmem=3m"), [1]);
        assert_eq!(sized("gmem>0"), [1, 4, 5]);
        assert_eq!(sized("gmem=2m"), [4]);
        // A reading of zero matches `=0`; unread GPU memory does not.
        assert_eq!(sized("gmem=0"), [3]);
        assert_eq!(sized("-gmem>0"), [2, 3]);
        let none_read = |query: &str| {
            pids(&rows_of(
                &unread,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert!(none_read("net=0").is_empty());
        assert!(none_read("session:0").is_empty());
        assert!(none_read("read=0").is_empty());
        // Unread values are not "no match" for a negated condition.
        assert_eq!(none_read("-read>1m"), [4, 5]);
        assert_eq!(found("list", "2"), [2]);
        assert_eq!(found("list", "pid>=2 name:b"), [2, 3]);
        assert_eq!(found("list", "company:contoso arch:x64 threads>8"), [1]);
        assert_eq!(found("list", "path:a/a"), [1]);
        assert_eq!(found("list", "-cpu>50"), [2]);
        assert_eq!(found("list", "-name:a.exe cpu>50"), [3]);
        assert_eq!(found("list", "pid:1,3"), [1, 3]);
        // None of these has a window or is a Windows component: all background.
        assert_eq!(found("list", "type:background"), [1, 2, 3]);
        assert_eq!(found("list", "type:app,windows"), Vec::<u64>::new());
        let typed = vec![
            json!({"pid":1,"createTime":1,"name":"a.exe","appWindow":true}),
            json!({"pid":2,"createTime":2,"name":"b.exe","windowsProcess":true}),
            json!({"pid":3,"createTime":3,"name":"c.exe"}),
        ];
        let kind = |query: &str| {
            pids(&rows_of(
                &typed,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(kind("type:app"), [1]);
        assert_eq!(kind("type:windows"), [2]);
        assert_eq!(kind("type:background"), [3]);
        assert_eq!(kind("-type:app"), [2, 3]);

        assert_eq!(found("list", "name:a.exe,b.exe -pid:2"), [1, 3]);
        // A condition and plain text together, and plain text alone as before.
        assert_eq!(found("list", "cpu>50 b.exe"), [3]);
        assert_eq!(found("list", "b.exe"), [2, 3]);
        assert!(found("list", "nonsense:1").is_empty());
        // The tree keeps the parent of a match; apps group the two b.exe.
        assert_eq!(found("tree", "cpu>50"), [1, 3]);
        assert_eq!(found("apps", "cpu>90"), Vec::<u64>::new());
        let apps = rows_of(&processes, "apps", "cpu>50", "pid", false, &HashMap::new());
        // A condition keeps the group open even when every member passes.
        let all = rows_of(&processes, "apps", "cpu>5", "pid", false, &HashMap::new());
        assert!(all.iter().any(|row| row.expanded && row.members.len() == 2));
        // a.exe, the b.exe group (opened while searching) and its one match.
        assert_eq!(apps.iter().filter(|row| row.section.is_none()).count(), 3);
    }
    fn pids(rows: &[Row]) -> Vec<u64> {
        rows.iter()
            .filter(|row| row.section.is_none())
            .map(pid)
            .collect()
    }

    #[test]
    fn the_audio_condition_selects_the_playing_processes() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"music.exe","audio":true}),
            json!({"pid":2,"createTime":2,"name":"quiet.exe","audio":false}),
            json!({"pid":3,"createTime":3,"name":"unknown.exe"}),
        ];
        let found = |query: &str| {
            pids(&rows_of(
                &processes,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(found("audio:yes"), [1]);
        assert_eq!(found("audio:no"), [2]);
        assert_eq!(found("-audio:yes"), [2, 3]);
        assert_eq!(found("-audio:no"), [1, 3]);
    }

    #[test]
    fn visibility_filters_each_view_before_grouping_and_keeps_user_children() {
        let processes = vec![
            json!({"pid":10,"ppid":0,"createTime":1,"name":"svchost.exe","windowsProcess":true,"cpu":50}),
            json!({"pid":20,"ppid":10,"createTime":2,"name":"worker.exe","cpu":3}),
            json!({"pid":30,"ppid":10,"createTime":3,"name":"cmd.exe","windowsProcess":true,"cpu":2}),
            json!({"pid":40,"ppid":0,"createTime":1,"name":"svchost.exe","windowsProcess":false,"cpu":1}),
        ];
        let rules = crate::frontend::visibility::Rules::default();
        let empty = HashSet::new();
        let hosted = HashMap::new();
        for mode in ["apps", "tree", "list"] {
            for query in ["", "svchost"] {
                let rows = process_rows(
                    &processes,
                    ProcessOptions {
                        mode,
                        query,
                        sort: "pid",
                        descending: false,
                        expanded: &empty,
                        tree_expanded: &empty,
                        tree_folded: &empty,
                        tree_depth: 0,
                        subtree_sums: false,
                        sections: &empty,
                        hosted: &hosted,
                        visibility: Some(&rules),
                        users: None,
                        user_folds: &empty,
                        pinned: &empty,
                        pinned_only: false,
                        conditions: None,
                        open: false,
                    },
                );
                assert_eq!(
                    pids(&rows),
                    if query.is_empty() {
                        vec![20, 30, 40]
                    } else {
                        vec![40]
                    }
                );
                assert!(rows.iter().all(|row| row.depth == 0));
            }
        }
        assert_eq!(processes.len(), 4);
        assert_eq!(
            pids(&rows_of(&processes, "list", "", "pid", false, &hosted)),
            [10, 20, 30, 40]
        );
    }
    #[test]
    fn service_hosts_sort_by_the_services_they_run() {
        // Titles come from the interface catalogs, in whatever language is current.
        crate::catalog::register();
        let host = |pid: u64| json!({"pid":pid,"createTime":1,"name":"svchost.exe","description":"Host Process for Windows Services","path":"C:/Windows/System32/svchost.exe"});
        let processes = vec![host(10), host(20)];
        let hosted = HashMap::from([
            (10, vec!["Zeta Service".to_owned()]),
            (20, vec!["Alpha Service".to_owned()]),
        ]);
        for mode in ["apps", "list", "tree"] {
            let rows = rows_of(&processes, mode, "", "name", false, &hosted);
            assert_eq!(pids(&rows), [20, 10], "{mode}");
            let row = rows.iter().find(|row| pid(row) == 20).unwrap();
            assert!(row.title.contains("Alpha Service"), "{mode}");
            assert_eq!(row.detail, "svchost.exe", "{mode}");
        }
    }
    #[test]
    fn equal_names_follow_the_pid_in_the_sort_direction() {
        let processes = vec![
            json!({"pid":5,"createTime":1,"name":"same.exe"}),
            json!({"pid":3,"createTime":1,"name":"same.exe"}),
            json!({"pid":4,"createTime":1,"name":"other.exe"}),
        ];
        let none = HashMap::new();
        assert_eq!(
            pids(&rows_of(&processes, "list", "", "name", false, &none)),
            [4, 3, 5]
        );
        assert_eq!(
            pids(&rows_of(&processes, "list", "", "name", true, &none)),
            [5, 3, 4]
        );
    }
    #[test]
    fn equal_figures_keep_names_ascending_in_either_direction() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"b.exe","cpu":1.0}),
            json!({"pid":2,"createTime":1,"name":"a.exe","cpu":1.02}),
            json!({"pid":3,"createTime":1,"name":"c.exe","cpu":5.0}),
        ];
        let none = HashMap::new();
        assert_eq!(
            pids(&rows_of(&processes, "list", "", "cpu", true, &none)),
            [3, 2, 1]
        );
        assert_eq!(
            pids(&rows_of(&processes, "list", "", "cpu", false, &none)),
            [2, 1, 3]
        );
    }
    #[test]
    fn views_title_processes_by_identity_and_role() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"app.exe","description":"App","path":"C:/app.exe"}),
            json!({"pid":2,"createTime":2,"name":"msedgewebview2.exe","path":"C:/wv/msedgewebview2.exe","webView":{"browserPid":2,"browserCreateTime":2,"hostName":"app.exe","hostDescription":"App","role":"browser"}}),
        ];
        let none = HashMap::new();
        let apps = rows_of(&processes, "apps", "", "pid", false, &none);
        assert_eq!(
            (apps[0].title.as_str(), apps[0].detail.as_str()),
            ("App", "app.exe")
        );
        // A lone WebView2 process names its role beside the executable.
        assert!(apps[1].detail.starts_with("msedgewebview2.exe · "));
        for mode in ["list", "tree"] {
            let rows = rows_of(&processes, mode, "", "pid", false, &none);
            assert_eq!(
                (rows[0].title.as_str(), rows[0].detail.as_str()),
                ("App", "app.exe")
            );
            assert_eq!(rows[1].title, apps[1].title);
            assert_eq!(rows[1].detail, apps[1].detail);
        }
    }
    #[test]
    fn the_tree_starts_folded_and_expands_only_requested_parents() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"root.exe"}),
            json!({"pid":2,"ppid":1,"createTime":2,"name":"child.exe"}),
            json!({"pid":3,"ppid":2,"createTime":3,"name":"leaf.exe"}),
            // Its parent PID was reused by a newer process: a root of its own.
            json!({"pid":4,"ppid":5,"createTime":4,"name":"orphan.exe"}),
            json!({"pid":5,"ppid":0,"createTime":9,"name":"newer.exe"}),
        ];
        let none = HashMap::new();
        let rows = rows_of(&processes, "tree", "", "name", false, &none);
        assert_eq!(pids(&rows), [5, 4, 1]);
        assert!(rows[2].expandable && !rows[2].expanded);
        let empty = HashSet::new();
        let parents = tree_parents(&processes);
        assert_eq!(
            parents,
            HashSet::from([identity(&processes[0]), identity(&processes[1])])
        );
        let expanded = |opened: &HashSet<String>| {
            process_rows(
                &processes,
                ProcessOptions {
                    mode: "tree",
                    query: "",
                    sort: "name",
                    descending: false,
                    expanded: &empty,
                    tree_expanded: opened,
                    tree_folded: &empty,
                    tree_depth: 0,
                    subtree_sums: false,
                    sections: &empty,
                    hosted: &none,
                    visibility: None,
                    users: None,
                    user_folds: &empty,
                    pinned: &empty,
                    pinned_only: false,
                    conditions: None,
                    open: false,
                },
            )
        };
        assert_eq!(
            pids(&expanded(&HashSet::from([identity(&processes[0])]))),
            [5, 4, 1, 2]
        );
        let rows = expanded(&parents);
        assert_eq!(pids(&rows), [5, 4, 1, 2, 3]);
        assert_eq!(
            rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            [0, 0, 0, 1, 2]
        );
        assert!(rows[2].expandable && rows[2].expanded);
        assert!(!rows[4].expandable && !rows[4].expanded);
        let found = rows_of(&processes, "tree", "leaf", "name", false, &none);
        assert_eq!(pids(&found), [1, 2, 3]);
        assert_eq!(
            pids(&rows_of(&processes, "tree", "", "name", false, &none)),
            [5, 4, 1]
        );
    }

    #[test]
    fn a_reused_pid_does_not_inherit_the_previous_tree_expansion() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":99,"name":"root.exe"}),
            json!({"pid":2,"ppid":1,"createTime":100,"name":"child.exe"}),
        ];
        let empty = HashSet::new();
        let old = HashSet::from(["1:1".into()]);
        let rows = process_rows(
            &processes,
            ProcessOptions {
                mode: "tree",
                query: "",
                sort: "pid",
                descending: false,
                expanded: &empty,
                tree_expanded: &old,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &HashMap::new(),
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        );
        assert_eq!(pids(&rows), [1]);
        assert!(!rows[0].expanded);
    }

    #[test]
    fn unavailable_disk_counters_do_not_become_zero_or_a_complete_total() {
        let known = json!({"read":1024,"write":2048});
        let missing = json!({"read":null,"write":null});
        assert_eq!(super::disk_rate(&[]), None);
        assert_eq!(super::disk_rate(std::slice::from_ref(&known)), Some(3072.));
        assert_eq!(super::disk_rate(&[known, missing]), None);
        assert_eq!(super::disk_rate(&[json!({"read":0,"write":0})]), Some(0.));
    }

    #[test]
    fn parent_zero_keeps_roots_outside_the_idle_process() {
        let processes = vec![
            json!({"pid":0,"ppid":0,"createTime":0,"name":"idle"}),
            json!({"pid":4,"ppid":0,"createTime":1,"name":"system"}),
            json!({"pid":8,"ppid":4,"createTime":2,"name":"worker"}),
        ];
        let rows = rows_of(&processes, "tree", "", "pid", false, &HashMap::new());
        assert_eq!(pids(&rows), [0, 4]);
        assert!(!rows[0].expandable);
        assert!(rows[1].expandable);
        assert_eq!(tree_parents(&processes), HashSet::from(["4:1".into()]));
    }
    #[test]
    fn expanded_members_sort_by_their_displayed_names() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"zeta.exe","description":"Product","path":"C:/App.exe"}),
            json!({"pid":2,"createTime":2,"name":"alpha.exe","description":"Product","path":"C:/App.exe"}),
        ];
        let empty = HashSet::new();
        let expanded = HashSet::from([application_key(&processes[0])]);
        let rows = process_rows(
            &processes,
            ProcessOptions {
                mode: "apps",
                query: "",
                sort: "name",
                descending: false,
                expanded: &expanded,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &HashMap::new(),
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        );
        let members = rows.iter().filter(|row| row.depth == 1).collect::<Vec<_>>();
        assert_eq!(members.len(), 2);
        assert!(
            members
                .windows(2)
                .all(|pair| pair[0].title.to_lowercase() <= pair[1].title.to_lowercase())
        );
    }
    #[test]
    fn expanded_apps_distinguish_members_and_bound_gpu_totals() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"app.exe","description":"Product","path":"C:/app.exe","gpu":70,"gpuEngine":"GPU 0 - 3D","gpuEngines":[{"id":"1:0:0","name":"GPU 0 - 3D","util":70}]}),
            json!({"pid":2,"createTime":2,"name":"app.exe","description":"Product","path":"C:/app.exe","gpu":50,"gpuEngine":"GPU 0 - 3D","gpuEngines":[{"id":"1:0:0","name":"GPU 0 - 3D","util":50}]}),
        ];
        let empty = HashSet::new();
        let expanded = HashSet::from([application_key(&processes[0])]);
        let rows = process_rows(
            &processes,
            ProcessOptions {
                mode: "apps",
                query: "",
                sort: "cpu",
                descending: true,
                expanded: &expanded,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &HashMap::new(),
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].metric("gpu"), Some(100.));
        assert_eq!(rows[1].title, text(&rows[1].raw, "name"));
        assert!(rows[1].detail.is_empty());
        assert_eq!(rows[1].depth, 1);
        assert_ne!(rows[1].key, rows[2].key);
    }
    #[test]
    fn app_groups_and_headings_take_the_busiest_physical_engine() {
        let process = |pid: u64, path: &str, engines: Value| {
            json!({"pid":pid,"createTime":pid,"name":"app.exe","description":"Product","path":path,
                "gpu":values(&engines).iter().map(|e| number(e, "util")).fold(0., f64::max),
                "gpuEngines":engines})
        };
        let processes = vec![
            process(
                1,
                "C:/a.exe",
                json!([{"id":"1:0:0","name":"GPU 0 - 3D","util":40}]),
            ),
            process(
                2,
                "C:/a.exe",
                json!([{"id":"2:0:3","name":"GPU 1 - Video Decode","util":35}]),
            ),
            process(
                3,
                "C:/b.exe",
                json!([{"id":"1:0:0","name":"GPU 0 - 3D","util":30}]),
            ),
        ];
        let rows = rows_of(&processes, "apps", "", "name", false, &HashMap::new());
        let group = rows.iter().find(|row| row.members.len() == 2).unwrap();
        assert_eq!(group.metric("gpu"), Some(40.));
        assert_eq!(group.column_text("gpuEngine"), Some("GPU 0 - 3D"));
        // The heading folds the group in by engine: 40% + 30% on one 3D node.
        assert_eq!(rows[0].section.as_deref(), Some("background"));
        assert_eq!(rows[0].metric("gpu"), Some(70.));
        // Rows labelled with one busy engine add up on it, as the interface's heading does.
        let labeled = |pid: u64, gpu: f64| json!({"pid":pid,"createTime":1,"name":format!("{pid}.exe"),"gpu":gpu,"gpuEngine":"GPU 0 - 3D"});
        let rows = rows_of(
            &[labeled(1, 40.), labeled(2, 40.), labeled(3, 30.)],
            "list",
            "",
            "name",
            false,
            &HashMap::new(),
        );
        assert_eq!(rows[0].metric("gpu"), Some(100.));
    }
    #[test]
    fn shared_hosts_never_merge_unrelated_instances() {
        let a = json!({"pid":1,"createTime":1,"name":"node.exe","path":"C:/node.exe"});
        let b = json!({"pid":2,"createTime":1,"name":"node.exe","path":"C:/node.exe"});
        assert_ne!(application_key(&a), application_key(&b));
    }
    #[test]
    fn browser_processes_share_the_recorded_browser_identity() {
        let a = json!({"pid":1,"createTime":2,"webView":{"browserPid":10,"browserCreateTime":100}});
        let b = json!({"pid":2,"createTime":3,"webView":{"browserPid":10,"browserCreateTime":100}});
        assert_eq!(application_key(&a), application_key(&b));
    }
    #[test]
    fn extended_unc_paths_share_one_application_identity() {
        let a =
            json!({"pid":1,"createTime":1,"name":"app.exe","path":r"\\?\UNC\server\share\app.exe"});
        let b = json!({"pid":2,"createTime":1,"name":"app.exe","path":r"\\server\share\app.exe"});
        assert_eq!(application_key(&a), application_key(&b));
    }
    #[test]
    fn searching_a_group_member_reveals_the_matching_instance() {
        let processes = vec![
            json!({"pid":10,"createTime":1,"name":"app.exe","path":"C:/app.exe"}),
            json!({"pid":42,"createTime":2,"name":"app.exe","path":"C:/app.exe"}),
        ];
        let empty = HashSet::new();
        let rows = process_rows(
            &processes,
            ProcessOptions {
                mode: "apps",
                query: "42",
                sort: "cpu",
                descending: true,
                expanded: &empty,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &HashMap::new(),
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].members.len(), 2);
        assert_eq!(rows[1].raw["pid"], 42);
    }
    #[test]
    fn identity_only_rows_keep_selection_and_history_when_counters_arrive() {
        let pending = json!({"pid":42,"ppid":5,"createTime":-1,"sequenceNumber":100,"instanceKey":"42:seq:100","name":"new.exe","cpu":0,"privateWs":0,"ioRead":0,"countersPending":true});
        let mut ready = pending.clone();
        ready["createTime"] = json!(1234);
        ready["cpu"] = json!(30);
        ready["privateWs"] = json!(4096);
        ready["countersPending"] = json!(false);
        let row = Row::process(pending.clone(), 0);
        assert_eq!(row.metric("pid"), Some(42.));
        assert_eq!(row.metric("cpu"), None);
        assert_eq!(row.metric("mem"), None);
        assert_eq!(row.metric("io"), None);
        assert_eq!(row.metric("createTime"), None);
        assert_eq!(identity(&pending), identity(&ready));
        let mut timeline = Timeline::new();
        timeline.push(&json!({"timestamp":0,"processes":[pending]}), 1000.);
        timeline.push(&json!({"timestamp":1000,"processes":[ready]}), 1000.);
        assert_eq!(
            timeline.points("process.42:seq:100.cpu").unwrap(),
            vec![(0., None), (1000., Some(30.))]
        );
        let parent = json!({"pid":5,"sequenceNumber":90,"createTime":-1});
        let child = json!({"pid":42,"sequenceNumber":100,"createTime":-1});
        assert!(parent_predates(&parent, &child));
        assert!(!parent_predates(&child, &parent));
    }

    #[test]
    fn a_process_query_outage_keeps_the_last_numeric_order() {
        let mut processes = vec![
            json!({"pid":1,"createTime":1,"name":"z.exe","cpu":80,"privateWs":2000}),
            json!({"pid":2,"createTime":1,"name":"a.exe","cpu":10,"privateWs":1000}),
        ];
        let before = rows_of(&processes, "list", "", "cpu", true, &HashMap::new());
        for process in &mut processes {
            process["stale"] = json!(true);
        }
        let after = rows_of(&processes, "list", "", "cpu", true, &HashMap::new());
        assert_eq!(pids(&before), [1, 2]);
        assert_eq!(pids(&after), pids(&before));
        assert_eq!(
            after
                .iter()
                .map(|row| row.metric("cpu"))
                .collect::<Vec<_>>(),
            [Some(80.), Some(10.)]
        );
    }

    #[test]
    fn pending_refresh_keeps_values_visible_without_repeating_the_graph() {
        let mut timeline = Timeline::new();
        for (index, reused) in [false, true, false].into_iter().enumerate() {
            let process = json!({"pid":1,"createTime":1,"name":"app.exe","path":"C:/app.exe","cpu":30,"privateWs":1000,"stale":false,"sampleReused":reused});
            let row = Row::process(process.clone(), 0);
            assert_eq!(row.metric("cpu"), Some(30.));
            assert_eq!(row.metric("mem"), Some(1000.));
            timeline.push(
                &json!({"timestamp":index*1000,"system":{"cpu":12},"processes":[process]}),
                1000.,
            );
        }
        for key in ["process.1:1.cpu", "group.g:image:c:\\app.exe.cpu"] {
            assert_eq!(
                timeline.points(key).unwrap(),
                vec![(0., Some(30.)), (1000., None), (2000., Some(30.))]
            );
        }
    }

    #[test]
    fn stale_process_readings_keep_identity_and_independent_counters() {
        let processes = vec![
            json!({"pid":1,"ppid":9,"createTime":1,"name":"app.exe","path":"C:/app.exe","cpu":30,"privateWs":1000,"ioRead":100,"gpu":20,"netReceived":1000,"stale":true}),
            json!({"pid":2,"ppid":9,"createTime":2,"name":"app.exe","path":"C:/app.exe","cpu":10,"privateWs":500,"ioRead":200,"gpu":5,"netReceived":500}),
        ];
        let row = Row::process(processes[0].clone(), 0);
        assert_eq!(row.metric("pid"), Some(1.));
        assert_eq!(row.metric("cpu"), Some(30.));
        assert_eq!(row.metric("mem"), Some(1000.));
        assert_eq!(row.metric("io"), Some(100.));
        assert!(row.native_pending("cpu"));
        assert!(!row.native_pending("pid"));
        assert!(!row.native_pending("gpu"));
        assert!(!row.native_pending("net"));
        assert_eq!(row.metric("diskRead"), None);
        assert_eq!(row.metric("gpu"), Some(20.));
        assert_eq!(row.metric("net"), Some(1000.));
        let rows = rows_of(&processes, "apps", "", "cpu", true, &HashMap::new());
        assert_eq!(rows[0].metric("cpu"), Some(40.));
        assert_eq!(rows[0].metric("mem"), Some(1500.));
        assert_eq!(rows[0].metric("net"), Some(1500.));
        // A missing network reading is not zero, including for a single row.
        let unmeasured = vec![
            json!({"pid":3,"ppid":9,"createTime":3,"name":"app.exe","netSent":null,"netReceived":null}),
        ];
        let row = Row::process(unmeasured[0].clone(), 0);
        assert_eq!(row.metric("net"), None);
        let rows = rows_of(&unmeasured, "apps", "", "cpu", true, &HashMap::new());
        assert_eq!(rows[0].metric("net"), None);

        let mut timeline = Timeline::new();
        for (index, stale) in [false, true, false].into_iter().enumerate() {
            let mut process = processes[0].clone();
            process["stale"] = json!(stale);
            timeline.push(
                &json!({"timestamp":index*1000,"system":{"cpu":12},"processes":[process]}),
                1000.,
            );
        }
        for key in ["process.1:1.cpu", "group.g:image:c:\\app.exe.cpu"] {
            let points = timeline.points(key).unwrap();
            assert_eq!(
                points,
                vec![(0., Some(30.)), (1000., None), (2000., Some(30.))]
            );
        }
        assert!(
            timeline
                .points("system.cpu")
                .unwrap()
                .iter()
                .all(|(_, value)| *value == Some(12.))
        );
    }

    #[test]
    fn every_process_and_app_keeps_history_from_its_first_sample() {
        let mut timeline = Timeline::new();
        let process = |pid: u64, cpu: f64| json!({"pid":pid,"createTime":1,"name":"app.exe","path":"C:/app.exe","cpu":cpu,"privateWs":1000});
        for index in 0..6u64 {
            let mut processes = vec![process(1, index as f64)];
            if index < 2 {
                processes.push(process(2, 1.));
            }
            // Two samples are missed: the histories join the samples around
            // them, across longer intervals (a minimized window samples less often).
            if !matches!(index, 3 | 4) {
                timeline.push(
                    &json!({"timestamp":index*1000,"system":{"cpu":1},"processes":processes}),
                    1000.,
                );
            }
        }
        let cpu = timeline.points("process.1:1.cpu").unwrap();
        assert_eq!(cpu.first(), Some(&(0., Some(0.))));
        assert_eq!(cpu.last(), Some(&(5000., Some(5.))));
        assert_eq!(cpu[3], (5000., Some(5.)));
        assert!(cpu.iter().all(|(_, value)| value.is_some()));
        let total = timeline.points("system.cpu").unwrap();
        assert_eq!(total.len(), 4);
        assert!(total.iter().all(|(_, value)| value.is_some()));
        // An exited process is dropped; its app adds up whichever members ran.
        assert!(timeline.points("process.2:1.cpu").is_none());
        let app = timeline.points("group.g:image:c:\\app.exe.cpu").unwrap();
        assert_eq!(app[1], (1000., Some(2.)));
        assert_eq!(app[2], (2000., Some(2.)));
        assert_eq!(
            timeline.points("group.g:image:c:\\app.exe.mem").unwrap()[0],
            (0., Some(2000.))
        );
    }
    #[test]
    fn dense_samples_preserve_the_displayed_time_window() {
        let mut timeline = Timeline::new();
        for index in 0..700 {
            timeline.push(
                &json!({"timestamp":index*100,"system":{"cpu":index},"processes":[]}),
                1000.,
            );
        }
        assert!(timeline.samples["system.cpu"].front().unwrap().0 <= 6000.);
        assert!(timeline.samples["system.cpu"].len() > 600);
    }

    #[test]
    fn cpu_temperature_history_survives_source_and_hottest_core_changes() {
        let mut timeline = Timeline::new();
        let readings = [
            json!({"cpuSensors":{"packageCelsius":68},"thermal":[{"celsius":55}]}),
            json!({"cpuSensors":{"state":"pending"},"thermal":[{"celsius":56}]}),
            json!({"cpuSensors":{"coreTemperatures":[{"celsius":67},{"celsius":65}]}}),
            json!({"cpuSensors":{"coreTemperatures":[{"celsius":66},{"celsius":71}]}}),
            json!({"cpuSensors":{"packageCelsius":69}}),
            json!({"cpuSensors":{"state":"noData"},"thermal":[]}),
        ];
        for (index, hardware) in readings.into_iter().enumerate() {
            timeline.push(&json!({"timestamp":index*1000,"hardware":hardware}), 1000.);
        }
        let points = timeline.points(CPU_TEMPERATURE_SERIES).unwrap();
        assert_eq!(
            points,
            vec![
                (0., Some(68.)),
                (1000., Some(56.)),
                (2000., Some(67.)),
                (3000., Some(71.)),
                (4000., Some(69.)),
                (5000., None),
            ]
        );
    }
    #[test]
    fn a_stopped_gpu_fan_is_recorded_as_zero_and_an_unknown_fan_keeps_its_gap() {
        let mut timeline = Timeline::new();
        for (index, fan) in [json!(0), json!(null), json!(900)].into_iter().enumerate() {
            timeline.push(
                &json!({
                    "timestamp": (index + 1) * 1000,
                    "hardware": {"gpus": [{"info": {"id": "gpu-1"}, "fanRpm": fan}]}
                }),
                1000.,
            );
        }
        let points = timeline.points("hardware.gpus.gpu-1.fanRpm").unwrap();
        assert_eq!(
            points.iter().map(|point| point.1).collect::<Vec<_>>(),
            [Some(0.), None, Some(900.)]
        );
    }
    /// A two-user machine: alice (the interface's user) in session 1, bob
    /// disconnected in session 2, the services in session 0.
    fn two_users() -> Vec<Value> {
        vec![
            json!({"id":2,"user":"bob","domain":"PC","current":false,"disconnected":true}),
            json!({"id":1,"user":"Alice","domain":"PC","current":true,"disconnected":false}),
        ]
    }
    /// Megabytes, which the memory column tells apart.
    const MB: u64 = 1 << 20;
    fn user_processes() -> Vec<Value> {
        vec![
            json!({"pid":4,"ppid":0,"sessionId":0,"createTime":1,"name":"System","windowsProcess":true,"cpu":1,"privateWs":100 * MB}),
            json!({"pid":10,"ppid":4,"sessionId":0,"createTime":2,"name":"service.exe","path":"C:/svc/service.exe","cpu":2,"privateWs":200 * MB}),
            json!({"pid":20,"ppid":10,"sessionId":1,"createTime":3,"name":"editor.exe","path":"C:/app/editor.exe","appWindow":true,"cpu":30,"privateWs":3000 * MB}),
            json!({"pid":21,"ppid":20,"sessionId":1,"createTime":4,"name":"editor.exe","path":"C:/app/editor.exe","cpu":5,"privateWs":500 * MB}),
            json!({"pid":22,"ppid":10,"sessionId":1,"createTime":5,"name":"zeta.exe","path":"C:/app/zeta.exe","cpu":0,"privateWs":50 * MB}),
            json!({"pid":30,"ppid":10,"sessionId":2,"createTime":6,"name":"editor.exe","path":"C:/app/editor.exe","appWindow":true,"cpu":7,"privateWs":700 * MB}),
            json!({"pid":31,"ppid":30,"sessionId":2,"createTime":7,"name":"editor.exe","path":"C:/app/editor.exe","cpu":8,"privateWs":800 * MB}),
            // No session is known for it, and nobody is signed in to session 3.
            json!({"pid":40,"ppid":0,"createTime":8,"name":"unknown.exe","cpu":0.5,"privateWs":30 * MB}),
            json!({"pid":41,"ppid":0,"sessionId":3,"createTime":9,"name":"logon.exe","cpu":0.25,"privateWs":10 * MB}),
        ]
    }
    struct Grouped<'a> {
        mode: &'a str,
        query: &'a str,
        sort: &'a str,
        descending: bool,
        folds: &'a [&'a str],
        sections: &'a [&'a str],
        visibility: bool,
        open: bool,
    }
    impl Default for Grouped<'_> {
        fn default() -> Self {
            Self {
                mode: "list",
                query: "",
                sort: "cpu",
                descending: true,
                folds: &[],
                sections: &[],
                visibility: false,
                open: false,
            }
        }
    }
    fn grouped_rows(processes: &[Value], sessions: &[Value], view: Grouped<'_>) -> Vec<Row> {
        let empty = HashSet::new();
        let users = UserGroups::new(sessions);
        let folds = view.folds.iter().map(|id| (*id).to_owned()).collect();
        let sections = view.sections.iter().map(|id| (*id).to_owned()).collect();
        let rules = crate::frontend::visibility::Rules::default();
        process_rows(
            processes,
            ProcessOptions {
                mode: view.mode,
                query: view.query,
                sort: view.sort,
                descending: view.descending,
                expanded: &empty,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &sections,
                hosted: &HashMap::new(),
                visibility: view.visibility.then_some(&rules),
                users: Some(&users),
                user_folds: &folds,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: view.open,
            },
        )
    }
    /// Each user heading's key with the PIDs listed under it, in order.
    fn by_user(rows: &[Row]) -> Vec<(String, Vec<u64>)> {
        let mut groups: Vec<(String, Vec<u64>)> = Vec::new();
        for row in rows {
            if row.user.is_some() {
                groups.push((row.key.clone(), Vec::new()));
            } else if row.section.is_none() {
                assert!(row.nested, "{} is outside every user group", row.key);
                groups.last_mut().expect("a heading first").1.push(pid(row));
            }
        }
        groups
    }

    #[test]
    fn the_grouping_follows_the_signed_in_users_until_a_choice_is_saved() {
        assert_eq!(UserGrouping::parse(&Value::Null), UserGrouping::Auto);
        assert_eq!(UserGrouping::parse(&json!(true)), UserGrouping::Auto);
        assert_eq!(UserGrouping::parse(&json!("sometimes")), UserGrouping::Auto);
        for mode in UserGrouping::ALL {
            assert_eq!(UserGrouping::parse(&json!(mode.key())), mode);
        }
        // Unsaved: only while several users are signed in.
        assert!(!UserGrouping::Auto.groups(0));
        assert!(!UserGrouping::Auto.groups(1));
        assert!(UserGrouping::Auto.groups(2));
        // A saved choice wins either way; without a known session there is
        // nobody to group by.
        assert!(!UserGrouping::On.groups(0));
        assert!(UserGrouping::On.groups(1));
        assert!(UserGrouping::On.groups(3));
        for users in 0..4 {
            assert!(!UserGrouping::Off.groups(users));
        }
        let one = [json!({"id":1,"user":"alice","domain":"PC","current":true})];
        assert!(UserGroups::grouping(&one, UserGrouping::Auto).is_none());
        assert!(UserGroups::grouping(&one, UserGrouping::On).is_some());
        assert!(UserGroups::grouping(&two_users(), UserGrouping::Auto).is_some());
        assert!(UserGroups::grouping(&two_users(), UserGrouping::Off).is_none());
        assert!(UserGroups::grouping(&[], UserGrouping::On).is_none());
    }

    #[test]
    fn sessions_of_one_user_are_one_group_and_one_signed_in_user() {
        // The same account at the console and over a remote connection, the
        // name in another case; a session at the sign-in screen has no user.
        let sessions = [
            json!({"id":1,"user":"Alice","domain":"PC","current":true,"disconnected":false}),
            json!({"id":4,"user":"alice","domain":"pc","current":false,"disconnected":true}),
            json!({"id":5,"user":"","domain":"","current":false,"disconnected":false}),
            json!({"user":"ghost","domain":"PC"}),
        ];
        let users = UserGroups::new(&sessions);
        assert_eq!(users.users(), 1);
        assert_eq!(users.groups.len(), 2);
        assert_eq!(users.groups[0].id, "user:pc\\alice");
        assert_eq!(users.groups[0].name, "Alice");
        // Connected in one of the sessions: not disconnected.
        assert_eq!(
            users.groups[0].heading,
            UserHeading {
                system: false,
                current: true,
                disconnected: false
            }
        );
        assert!(users.groups[1].heading.system);
        assert!(!UserGrouping::Auto.groups(users.users()));
        let session = |id: u64| json!({"pid":1,"sessionId":id});
        assert_eq!(users.id_of(&session(1)), "user:pc\\alice");
        assert_eq!(users.id_of(&session(4)), "user:pc\\alice");
        for other in [0, 3, 5] {
            assert_eq!(users.id_of(&session(other)), "system");
        }
        assert_eq!(users.id_of(&json!({"pid":1})), "system");
    }

    #[test]
    fn user_groups_keep_their_order_and_tell_equal_names_apart() {
        let sessions = [
            json!({"id":7,"user":"zoe","domain":"PC","current":false,"disconnected":true}),
            json!({"id":3,"user":"sam","domain":"CORP","current":false,"disconnected":false}),
            json!({"id":2,"user":"Sam","domain":"PC","current":true,"disconnected":false}),
            json!({"id":5,"user":"adam","domain":"PC","current":false,"disconnected":false}),
        ];
        let users = UserGroups::new(&sessions);
        assert_eq!(users.users(), 4);
        // The interface's user, the others by name, then the system.
        assert_eq!(
            users
                .groups
                .iter()
                .map(|group| group.name.as_str())
                .collect::<Vec<_>>(),
            ["PC\\Sam", "adam", "CORP\\sam", "zoe", ""]
        );
        assert!(users.groups[0].heading.current);
        assert!(users.groups[3].heading.disconnected);
        assert!(!users.groups[2].heading.disconnected);
        assert_eq!(users.groups[4].id, "system");
    }

    #[test]
    fn a_user_group_knows_the_sessions_its_user_is_signed_in_to() {
        let sessions = [
            json!({"id":7,"user":"Sam","domain":"PC","current":false,"disconnected":true}),
            json!({"id":3,"user":"sam","domain":"CORP","current":false,"disconnected":false}),
            json!({"id":2,"user":"sam","domain":"pc","current":true,"disconnected":false}),
        ];
        let users = UserGroups::new(&sessions);
        // One user in two sessions, apart from the same name in another domain.
        assert_eq!(users.sessions_of("user:pc\\sam"), [7, 2]);
        assert_eq!(users.sessions_of("user:corp\\sam"), [3]);
        assert!(users.sessions_of("system").is_empty());
        assert!(users.sessions_of("user:pc\\zoe").is_empty());
    }

    #[test]
    fn every_view_lists_each_users_processes_under_one_heading() {
        let processes = user_processes();
        for mode in ["apps", "tree", "list"] {
            let rows = grouped_rows(
                &processes,
                &two_users(),
                Grouped {
                    mode,
                    sort: "pid",
                    descending: false,
                    ..Default::default()
                },
            );
            let groups = by_user(&rows);
            assert_eq!(
                groups
                    .iter()
                    .map(|group| group.0.as_str())
                    .collect::<Vec<_>>(),
                ["u:user:pc\\alice", "u:user:pc\\bob", "u:system"],
                "{mode}"
            );
            // A process whose parent belongs to another user is a root of its
            // own user's tree; folded branches and app members stay folded.
            let expected: [&[u64]; 3] = match mode {
                "list" => [&[20, 21, 22], &[30, 31], &[4, 10, 40, 41]],
                "apps" => [&[20, 22], &[30], &[4, 10, 40, 41]],
                _ => [&[20, 22], &[30], &[4, 40, 41]],
            };
            for (group, expected) in groups.iter().zip(expected) {
                assert_eq!(group.1, expected, "{mode} {}", group.0);
            }
            // A heading counts and adds up all of its user's processes.
            let headings: Vec<&Row> = rows.iter().filter(|row| row.user.is_some()).collect();
            assert_eq!(
                headings
                    .iter()
                    .map(|row| (row.members.len(), row.metric("cpu"), row.metric("mem")))
                    .collect::<Vec<_>>(),
                [
                    (3, Some(35.), Some((3550 * MB) as f64)),
                    (2, Some(15.), Some((1500 * MB) as f64)),
                    (4, Some(3.75), Some((340 * MB) as f64)),
                ],
                "{mode}"
            );
            for heading in headings {
                assert_eq!(heading.section.as_deref(), Some(USER_SECTION));
                assert!(heading.expandable && heading.expanded && !heading.nested);
                assert_eq!(heading.raw["entryCount"], heading.members.len());
                assert_eq!(heading.metric("pid"), None);
            }
        }
    }

    #[test]
    fn the_same_app_of_two_users_is_two_rows_with_their_own_keys() {
        let processes = user_processes();
        let rows = grouped_rows(
            &processes,
            &two_users(),
            Grouped {
                mode: "apps",
                ..Default::default()
            },
        );
        let apps: Vec<&Row> = rows
            .iter()
            .filter(|row| row.section.is_none() && row.members.len() == 2)
            .collect();
        let app = application_key(&processes[2]);
        assert_eq!(
            apps.iter().map(|row| row.key.clone()).collect::<Vec<_>>(),
            [
                scoped_key(&app, "user:pc\\alice"),
                scoped_key(&app, "user:pc\\bob")
            ]
        );
        assert_eq!(apps[0].metric("cpu"), Some(35.));
        assert_eq!(apps[1].metric("cpu"), Some(15.));
        assert_eq!(
            split_scope(&apps[1].key),
            (app.as_str(), Some("user:pc\\bob"))
        );
        assert_eq!(split_scope(&app), (app.as_str(), None));
        let mut keys: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), rows.len());
        // Unfolding one user's app leaves the other user's folded.
        let empty = HashSet::new();
        let users = UserGroups::new(&two_users());
        let expanded = HashSet::from([apps[1].key.clone()]);
        let rows = process_rows(
            &processes,
            ProcessOptions {
                mode: "apps",
                query: "",
                sort: "cpu",
                descending: true,
                expanded: &expanded,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &HashMap::new(),
                visibility: None,
                users: Some(&users),
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        );
        assert_eq!(
            by_user(&rows),
            [
                ("u:user:pc\\alice".to_owned(), vec![20, 22]),
                ("u:user:pc\\bob".to_owned(), vec![30, 31, 30]),
                ("u:system".to_owned(), vec![10, 4, 40, 41]),
            ]
        );
    }

    #[test]
    fn sorting_categories_search_and_visibility_work_inside_each_user() {
        let processes = user_processes();
        let ordered = |sort: &str, descending: bool| {
            by_user(&grouped_rows(
                &processes,
                &two_users(),
                Grouped {
                    sort,
                    descending,
                    ..Default::default()
                },
            ))
            .into_iter()
            .map(|group| group.1)
            .collect::<Vec<_>>()
        };
        // The order inside a group follows the column; the groups stay put.
        assert_eq!(
            ordered("cpu", true),
            [vec![20, 21, 22], vec![31, 30], vec![10, 4, 40, 41]]
        );
        assert_eq!(
            ordered("cpu", false),
            [vec![22, 21, 20], vec![30, 31], vec![41, 40, 4, 10]]
        );
        assert_eq!(
            ordered("mem", true),
            [vec![20, 21, 22], vec![31, 30], vec![10, 4, 40, 41]]
        );
        // Sorted by name, every user has their own categories; folding a
        // category folds it for every user, and the rows stay unique.
        let named = |sections: &[&str]| {
            grouped_rows(
                &processes,
                &two_users(),
                Grouped {
                    mode: "apps",
                    sort: "name",
                    descending: false,
                    sections,
                    ..Default::default()
                },
            )
        };
        let headings = |rows: &[Row]| {
            rows.iter()
                .filter(|row| row.section.is_some())
                .map(|row| (row.key.clone(), row.nested, row.expanded))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            headings(&named(&[])),
            [
                ("u:user:pc\\alice".to_owned(), false, true),
                ("s:apps|user:pc\\alice".to_owned(), true, true),
                ("s:background|user:pc\\alice".to_owned(), true, true),
                ("u:user:pc\\bob".to_owned(), false, true),
                ("s:apps|user:pc\\bob".to_owned(), true, true),
                ("u:system".to_owned(), false, true),
                ("s:background|system".to_owned(), true, true),
                ("s:windows|system".to_owned(), true, true),
            ]
        );
        let folded = named(&["apps"]);
        assert!(
            headings(&folded)
                .iter()
                .all(|(key, _, expanded)| *expanded != key.starts_with("s:apps|"))
        );
        assert_eq!(
            by_user(&folded),
            [
                ("u:user:pc\\alice".to_owned(), vec![22]),
                ("u:user:pc\\bob".to_owned(), vec![]),
                ("u:system".to_owned(), vec![41, 10, 40, 4]),
            ]
        );
        // A search keeps the groups with a match, unfolded; a heading adds up
        // what it lists.
        let found = grouped_rows(
            &processes,
            &two_users(),
            Grouped {
                query: "editor",
                folds: &["user:pc\\bob", "system"],
                ..Default::default()
            },
        );
        assert_eq!(
            by_user(&found),
            [
                ("u:user:pc\\alice".to_owned(), vec![20, 21]),
                ("u:user:pc\\bob".to_owned(), vec![31, 30]),
            ]
        );
        assert_eq!(found[0].members.len(), 2);
        assert_eq!(found[0].metric("cpu"), Some(35.));
        // The visibility rules hide Windows components before the grouping.
        let hidden = grouped_rows(
            &processes,
            &two_users(),
            Grouped {
                visibility: true,
                ..Default::default()
            },
        );
        let system = hidden.iter().find(|row| row.key == "u:system").unwrap();
        assert_eq!(system.members.len(), 3);
        assert_eq!(by_user(&hidden)[2].1, [10, 40, 41]);
    }

    #[test]
    fn the_open_list_shows_every_row_whatever_is_folded() {
        let processes = user_processes();
        let every = processes
            .iter()
            .filter_map(|p| p["pid"].as_u64())
            .collect::<HashSet<_>>();
        for (mode, sort) in [
            ("apps", "name"),
            ("apps", "pid"),
            ("tree", "pid"),
            ("list", "name"),
        ] {
            // Every user, category, app and branch folded.
            let view = |open| Grouped {
                mode,
                sort,
                descending: false,
                folds: &["user:pc\\alice", "user:pc\\bob", "system"],
                sections: &["apps", "background", "windows"],
                open,
                ..Default::default()
            };
            let folded = grouped_rows(&processes, &two_users(), view(false));
            let open = grouped_rows(&processes, &two_users(), view(true));
            assert!(folded.iter().all(|row| row.user.is_some()), "{mode} {sort}");
            assert_eq!(
                pids(&open).into_iter().collect::<HashSet<_>>(),
                every,
                "{mode} {sort}"
            );
            assert!(open.iter().all(|row| !row.expandable || row.expanded));
        }
        // The app's members are listed below it.
        let apps = grouped_rows(
            &processes,
            &two_users(),
            Grouped {
                mode: "apps",
                sort: "pid",
                descending: false,
                open: true,
                ..Default::default()
            },
        );
        assert!(apps.iter().any(|row| row.depth == 1 && pid(row) == 21));
    }

    #[test]
    fn a_folded_user_shows_only_a_heading_with_its_totals() {
        let processes = user_processes();
        for mode in ["apps", "tree", "list"] {
            let rows = grouped_rows(
                &processes,
                &two_users(),
                Grouped {
                    mode,
                    folds: &["user:pc\\alice", "nobody"],
                    ..Default::default()
                },
            );
            assert_eq!(rows[0].key, "u:user:pc\\alice", "{mode}");
            assert!(rows[0].expandable && !rows[0].expanded);
            assert_eq!(rows[0].members.len(), 3);
            assert_eq!(rows[0].metric("cpu"), Some(35.));
            assert_eq!(rows[1].key, "u:user:pc\\bob", "{mode}");
            assert!(rows[1].expanded);
        }
    }

    #[test]
    fn one_signed_in_user_and_the_system_are_two_groups_when_always_grouped() {
        let processes = user_processes();
        let sessions = [json!({"id":1,"user":"alice","domain":"PC","current":true})];
        let users = UserGroups::grouping(&sessions, UserGrouping::On).unwrap();
        let empty = HashSet::new();
        let hosted = HashMap::new();
        let options = |users| ProcessOptions {
            mode: "list",
            query: "",
            sort: "pid",
            descending: false,
            expanded: &empty,
            tree_expanded: &empty,
            tree_folded: &empty,
            tree_depth: 0,
            subtree_sums: false,
            sections: &empty,
            hosted: &hosted,
            visibility: None,
            users,
            user_folds: &empty,
            pinned: &empty,
            pinned_only: false,
            conditions: None,
            open: false,
        };
        let rows = process_rows(&processes, options(Some(&users)));
        // Session 2 has no signed-in user here: its processes are the system's.
        assert_eq!(
            by_user(&rows),
            [
                ("u:user:pc\\alice".to_owned(), vec![20, 21, 22]),
                ("u:system".to_owned(), vec![4, 10, 30, 31, 40, 41]),
            ]
        );
        // Not grouped, the list is what it was: no heading, nothing nested,
        // the keys without a user.
        let plain = process_rows(&processes, options(None));
        assert_eq!(pids(&plain), [4, 10, 20, 21, 22, 30, 31, 40, 41]);
        assert!(plain.iter().all(|row| row.user.is_none() && !row.nested));
        assert!(plain.iter().all(|row| split_scope(&row.key).1.is_none()));
    }

    #[test]
    fn an_app_two_users_run_keeps_a_history_for_each_of_them() {
        let process = |pid: u64, session: u64, cpu: f64| json!({"pid":pid,"sessionId":session,"createTime":1,"name":"app.exe","path":"C:/app.exe","cpu":cpu,"privateWs":cpu * 100.});
        let app = "g:image:c:\\app.exe";
        let (alice, bob) = ("user:pc\\alice", "user:pc\\bob");
        let cpu = |timeline: &Timeline, scope: Option<&str>| {
            let id = scope.map_or(app.to_owned(), |user| scoped_key(app, user));
            timeline
                .points(&format!("group.{id}.cpu"))
                .map(|points| points.into_iter().map(|point| point.1).collect::<Vec<_>>())
        };
        let mut timeline = Timeline::new();
        let mut at = 0;
        let mut push = |timeline: &mut Timeline, processes: Vec<Value>| {
            timeline.push(
                &json!({"timestamp":at,"sessions":two_users(),"processes":processes}),
                1000.,
            );
            at += 1000;
        };
        // Alice alone: her history is the app's.
        push(&mut timeline, vec![process(1, 1, 10.), process(2, 1, 5.)]);
        push(&mut timeline, vec![process(1, 1, 20.), process(2, 1, 5.)]);
        assert_eq!(cpu(&timeline, None), Some(vec![Some(15.), Some(25.)]));
        assert_eq!(cpu(&timeline, Some(alice)), cpu(&timeline, None));
        // Bob starts it too: each keeps their own from here on, Alice with
        // what she ran before.
        push(
            &mut timeline,
            vec![process(1, 1, 30.), process(2, 1, 5.), process(3, 2, 40.)],
        );
        assert_eq!(
            cpu(&timeline, None),
            Some(vec![Some(15.), Some(25.), Some(75.)])
        );
        assert_eq!(
            cpu(&timeline, Some(alice)),
            Some(vec![Some(15.), Some(25.), Some(35.)])
        );
        assert_eq!(cpu(&timeline, Some(bob)), Some(vec![Some(40.)]));
        assert_eq!(
            timeline
                .points(&format!("group.{}.mem", scoped_key(app, bob)))
                .unwrap()
                .last(),
            Some(&(2000., Some(4000.)))
        );
        // Alice quits: Bob's history goes on, hers ends.
        push(&mut timeline, vec![process(3, 2, 50.)]);
        assert_eq!(cpu(&timeline, Some(bob)), Some(vec![Some(40.), Some(50.)]));
        assert_eq!(cpu(&timeline, Some(alice)), None);
        // The app gone, nothing is kept.
        push(&mut timeline, vec![]);
        assert_eq!(cpu(&timeline, None), None);
        assert_eq!(cpu(&timeline, Some(bob)), None);
        assert!(timeline.shared.is_empty());
    }

    #[test]
    fn base_priorities_name_only_the_classes() {
        let class = |base: i64| priority_class(&json!({ "basePriority": base }));
        assert_eq!(class(4), Some("idle"));
        assert_eq!(class(8), Some("normal"));
        assert_eq!(class(13), Some("high"));
        assert_eq!(class(24), Some("realtime"));
        // services.exe and smss.exe sit between the classes.
        assert_eq!(class(9), None);
        assert_eq!(class(11), None);
        assert_eq!(priority_class(&json!({})), None);
        assert_eq!(
            priority_neighbours(9),
            (Some((8, "normal")), Some((10, "aboveNormal")))
        );
        assert_eq!(
            priority_neighbours(11),
            (Some((10, "aboveNormal")), Some((13, "high")))
        );
        assert_eq!(priority_neighbours(2), (None, Some((4, "idle"))));
    }

    #[test]
    fn the_process_type_condition_names_headings_that_exist() {
        // `type:` reads the section headings by key; a missing key would put
        // the key text itself into the values. Checked in the file, since the
        // wording a test sees depends on which locale is loaded.
        let file: Value =
            serde_json::from_str(include_str!("../../../locales/ko-KR/processes.json")).unwrap();
        for section in ["apps", "background", "windows"] {
            assert!(
                file["section"][section].is_string(),
                "processes.section.{section}"
            );
        }
    }

    #[test]
    fn under_keeps_a_process_and_everything_it_started() {
        let proc = |pid: u64, ppid: u64, started: u64| json!({"pid":pid,"ppid":ppid,"createTime":started,"name":"p.exe"});
        let processes = vec![
            proc(1, 0, 10),
            proc(2, 1, 20),
            proc(3, 2, 30),
            proc(4, 1, 40),
            // Started before the "parent" 3 did: that PID was reused, so no link.
            proc(5, 3, 5),
            // Its own parent, and two that name each other.
            proc(6, 6, 50),
            proc(7, 8, 60),
            proc(8, 7, 70),
        ];
        let found = |query: &str| {
            pids(&rows_of(
                &processes,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(found("under:2"), [2, 3]);
        assert_eq!(found("under:1"), [1, 2, 3, 4]);
        assert_eq!(found("under:1,4"), [1, 2, 3, 4]);
        assert_eq!(found("under:3"), [3]);
        assert_eq!(found("-under:1"), [5, 6, 7, 8]);
        assert_eq!(found("under:6"), [6]);
        assert_eq!(found("under:7"), [7, 8]);
        // The tree's own rule: a row still being read has no start time, so it
        // has no parent; the sequence number decides when both have one.
        let pending = vec![
            json!({"pid":10,"ppid":0,"createTime":10,"sequenceNumber":1,"name":"p.exe"}),
            json!({"pid":11,"ppid":10,"createTime":-1,"name":"p.exe","countersPending":true}),
            json!({"pid":12,"ppid":10,"createTime":99,"sequenceNumber":2,"name":"p.exe"}),
            json!({"pid":13,"ppid":10,"createTime":1,"sequenceNumber":0,"name":"p.exe"}),
        ];
        let seq = |query: &str| {
            pids(&rows_of(
                &pending,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(seq("under:10"), [10, 12]);
        assert_eq!(seq("under:0"), Vec::<u64>::new());
        // With a plain word, and in the tree where parents show above matches.
        assert_eq!(found("under:2 p.exe"), [2, 3]);
        assert!(found("under:99").is_empty());
        let tree = rows_of(&processes, "tree", "under:2", "pid", false, &HashMap::new());
        assert_eq!(pids(&tree), [1, 2, 3]);
        // A search without it builds no parent table, and nothing is left over.
        assert_eq!(found("").len(), 8);
        super::PARENTS.with(|parents| assert!(parents.borrow().is_empty()));
    }

    #[test]
    fn listening_ports_merge_in_app_groups_and_are_searchable() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"srv.exe","path":"C:\\a\\srv.exe",
                "listeningPorts":[{"protocol":"tcp","ipv6":false,"address":"0.0.0.0","port":3000}]}),
            json!({"pid":2,"createTime":2,"name":"srv.exe","path":"C:\\a\\srv.exe",
                "listeningPorts":[{"protocol":"tcp","ipv6":false,"address":"0.0.0.0","port":3000},
                    {"protocol":"udp","ipv6":false,"address":"0.0.0.0","port":8080}]}),
            json!({"pid":3,"createTime":3,"name":"other.exe","path":"C:\\a\\other.exe"}),
        ];
        let grouped = rows_of(&processes, "apps", "", "name", false, &HashMap::new());
        let group = grouped
            .iter()
            .find(|row| row.members.len() == 2)
            .expect("app group");
        assert_eq!(group.column_text("listeningPorts"), Some("3000, 8080"));
        let by_port = rows_of(
            &processes,
            "list",
            "port:8080",
            "pid",
            false,
            &HashMap::new(),
        );
        assert_eq!(pids(&by_port), [2]);
        let by_text = rows_of(&processes, "list", "3000", "pid", false, &HashMap::new());
        assert_eq!(pids(&by_text), [1, 2]);
        let none = rows_of(
            &processes,
            "list",
            "port:443",
            "pid",
            false,
            &HashMap::new(),
        );
        assert!(none.is_empty());
    }

    #[test]
    fn image_file_state_is_searchable_through_its_qualifier() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"gone.exe","imageOnDisk":false}),
            json!({"pid":2,"createTime":2,"name":"tool.exe","imageInTemp":true,
                "signature":{"state":"unsigned"}}),
            json!({"pid":3,"createTime":3,"name":"plain.exe","imageInTemp":true,
                "signature":{"state":"embedded"}}),
        ];
        let matching = |query: &str| {
            pids(&rows_of(
                &processes,
                "list",
                query,
                "pid",
                false,
                &HashMap::new(),
            ))
        };
        assert_eq!(matching("image:missing"), [1]);
        assert_eq!(matching("image:offline"), [1]);
        assert_eq!(matching("image:tempunsigned"), [2]);
        assert_eq!(matching("image:temp"), [2, 3]);
        assert_eq!(matching("-image:missing"), [2, 3]);
        assert!(matching("image:present").is_empty());
    }

    #[test]
    fn pinned_processes_lead_every_sort_and_pinned_only_hides_the_rest() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"alpha.exe","cpu":90.0}),
            json!({"pid":2,"ppid":1,"createTime":2,"name":"beta.exe","cpu":10.0}),
            json!({"pid":3,"ppid":0,"createTime":3,"name":"gamma.exe","cpu":50.0}),
        ];
        let pinned: HashSet<String> = [instance_key(&processes[1])].into_iter().collect();
        let empty = HashSet::new();
        let tree_open: HashSet<String> = [identity(&processes[0])].into_iter().collect();
        let hosted = HashMap::new();
        let rows = |mode: &str, sort: &str, pinned_only: bool| {
            process_rows(
                &processes,
                ProcessOptions {
                    mode,
                    query: "",
                    sort,
                    descending: sort == "cpu",
                    expanded: &empty,
                    tree_expanded: if mode == "tree" { &tree_open } else { &empty },
                    tree_folded: &empty,
                    tree_depth: 0,
                    subtree_sums: false,
                    sections: &empty,
                    hosted: &hosted,
                    visibility: None,
                    users: None,
                    user_folds: &empty,
                    pinned: &pinned,
                    pinned_only,
                    conditions: None,
                    open: false,
                },
            )
        };
        for mode in ["list", "apps"] {
            for sort in ["name", "cpu", "pid"] {
                let found = rows(mode, sort, false);
                assert_eq!(pid(&found[0]), 2, "{mode} {sort}");
                assert!(found[0].pinned, "{mode} {sort}");
                assert!(
                    found
                        .iter()
                        .filter(|row| row.section.is_none())
                        .all(|row| !row.pinned || pid(row) == 2)
                );
            }
        }
        // In the tree the pinned child leads its level beneath its parent.
        let tree = rows("tree", "cpu", false);
        assert_eq!(pids(&tree), [1, 2, 3]);
        assert_eq!(pid(&tree[0]), 1);
        assert!(tree.iter().find(|row| pid(row) == 2).unwrap().pinned);
        // Pinned only keeps the pinned process and its leading position.
        let only = rows("list", "cpu", true);
        assert_eq!(pids(&only), [2]);
        assert!(only.iter().all(|row| row.pinned));
        // A reused or exited instance is not matched by the old pin key.
        let exited: HashSet<String> = [process_instance_key(2, 99)].into_iter().collect();
        let other = process_rows(
            &processes,
            ProcessOptions {
                mode: "list",
                query: "",
                sort: "cpu",
                descending: true,
                expanded: &empty,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &hosted,
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &exited,
                pinned_only: true,
                conditions: None,
                open: false,
            },
        );
        assert!(other.is_empty());
    }

    #[test]
    fn quick_conditions_filter_or_highlight_matching_processes() {
        let processes = vec![
            json!({"pid":1,"createTime":1,"name":"admin.exe","elevated":true}),
            json!({"pid":2,"createTime":2,"name":"orphan.exe","signature":{"state":"unsigned"}}),
            json!({"pid":3,"createTime":3,"name":"chat.exe","netSent":2048}),
            json!({"pid":4,"createTime":4,"name":"plain.exe"}),
        ];
        let empty = HashSet::new();
        let hosted = HashMap::new();
        let mut conditions = crate::frontend::conditions::Conditions::parse(&json!({
            "active": ["network"],
            "mode": "hide"
        }));
        let rows = |conditions: &crate::frontend::conditions::Conditions| {
            let matcher = crate::frontend::conditions::Matcher::new(conditions, Vec::new());
            process_rows(
                &processes,
                ProcessOptions {
                    mode: "list",
                    query: "",
                    sort: "pid",
                    descending: false,
                    expanded: &empty,
                    tree_expanded: &empty,
                    tree_folded: &empty,
                    tree_depth: 0,
                    subtree_sums: false,
                    sections: &empty,
                    hosted: &hosted,
                    visibility: None,
                    users: None,
                    user_folds: &empty,
                    pinned: &empty,
                    pinned_only: false,
                    conditions: Some(&matcher),
                    open: false,
                },
            )
        };
        let filtered = rows(&conditions);
        assert_eq!(pids(&filtered), [3]);
        assert!(!filtered[0].highlight);
        conditions.mode = crate::frontend::conditions::ConditionMode::Highlight;
        let highlighted = rows(&conditions);
        assert_eq!(pids(&highlighted), [1, 2, 3, 4]);
        assert_eq!(
            highlighted
                .iter()
                .filter(|row| row.highlight)
                .map(pid)
                .collect::<Vec<_>>(),
            [3]
        );
        // App groups highlight when any member meets the conditions.
        let app_processes = vec![
            json!({"pid":10,"createTime":10,"name":"app.exe","path":"C:\\app\\app.exe","appWindow":true}),
            json!({"pid":11,"createTime":11,"name":"app.exe","path":"C:\\app\\app.exe","netReceived":512}),
        ];
        let matcher = crate::frontend::conditions::Matcher::new(&conditions, Vec::new());
        let apps = process_rows(
            &app_processes,
            ProcessOptions {
                mode: "apps",
                query: "",
                sort: "pid",
                descending: false,
                expanded: &empty,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: false,
                sections: &empty,
                hosted: &hosted,
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: Some(&matcher),
                open: false,
            },
        );
        assert!(
            apps.iter()
                .any(|row| row.members.len() == 2 && row.highlight)
        );
    }

    #[test]
    fn cpu_temperature_source_picks_the_mean_or_the_hottest_core() {
        use goodgood_core::alerts::TemperatureSource;
        let hardware = json!({
            "cpuSensors": {"coreTemperatures": [{"celsius": 60}, {"celsius": 80}]},
            "thermal": [{"celsius": 50}]
        });
        assert_eq!(
            cpu_temperature_for(&hardware, TemperatureSource::Average),
            Some(70.)
        );
        assert_eq!(
            cpu_temperature_for(&hardware, TemperatureSource::PeakCore),
            Some(80.)
        );
        let package = json!({
            "cpuSensors": {"packageCelsius": 65, "coreTemperatures": [{"celsius": 60}, {"celsius": 80}]}
        });
        assert_eq!(
            cpu_temperature_for(&package, TemperatureSource::Average),
            Some(65.)
        );
        assert_eq!(
            cpu_temperature_for(&package, TemperatureSource::PeakCore),
            Some(80.)
        );
    }

    #[test]
    fn tree_depth_opens_shallow_levels_and_respects_explicit_folds() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"root.exe"}),
            json!({"pid":2,"ppid":1,"createTime":2,"name":"child.exe"}),
            json!({"pid":3,"ppid":2,"createTime":3,"name":"leaf.exe"}),
        ];
        let empty = HashSet::new();
        let hosted = HashMap::new();
        fn rows<'a>(
            processes: &'a [Value],
            empty: &'a HashSet<String>,
            hosted: &'a HashMap<u64, Vec<String>>,
            depth: usize,
            expanded: &'a HashSet<String>,
            folded: &'a HashSet<String>,
        ) -> Vec<Row> {
            process_rows(
                processes,
                ProcessOptions {
                    mode: "tree",
                    query: "",
                    sort: "pid",
                    descending: false,
                    expanded: empty,
                    tree_expanded: expanded,
                    tree_folded: folded,
                    tree_depth: depth,
                    subtree_sums: false,
                    sections: empty,
                    hosted,
                    visibility: None,
                    users: None,
                    user_folds: empty,
                    pinned: empty,
                    pinned_only: false,
                    conditions: None,
                    open: false,
                },
            )
        }
        let rows =
            |depth, expanded, folded| rows(&processes, &empty, &hosted, depth, expanded, folded);
        assert_eq!(pids(&rows(0, &empty, &empty)), [1]);
        assert_eq!(pids(&rows(1, &empty, &empty)), [1, 2]);
        assert_eq!(pids(&rows(2, &empty, &empty)), [1, 2, 3]);
        assert_eq!(
            pids(&rows(tree_depth("off"), &empty, &empty)),
            [1, 2, 3],
            "auto-collapse off opens every level"
        );
        let root = identity(&processes[0]);
        let child = identity(&processes[1]);
        let folded_root = HashSet::from([root.clone()]);
        assert_eq!(pids(&rows(2, &empty, &folded_root)), [1]);
        let both_open = HashSet::from([root, child]);
        assert_eq!(pids(&rows(0, &both_open, &empty)), [1, 2, 3]);
    }

    #[test]
    fn quoted_qualifiers_and_slash_patterns_narrow_the_process_list() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"chrome.exe","path":"C:/apps/chrome.exe"}),
            json!({"pid":2,"ppid":0,"createTime":2,"name":"chromedriver.exe","path":"C:/tools/chromedriver.exe"}),
            json!({"pid":3,"ppid":0,"createTime":3,"name":"msedge.exe","path":"C:/apps/msedge.exe"}),
        ];
        let none = HashMap::new();
        let exact = rows_of(
            &processes,
            "list",
            "name:\"chrome.exe\"",
            "pid",
            false,
            &none,
        );
        assert_eq!(pids(&exact), [1]);
        let pattern = rows_of(&processes, "list", "/^chrome/", "pid", false, &none);
        assert_eq!(pids(&pattern), [1, 2]);
        assert!(regex_query_error("/[abc/").is_some());
        assert!(regex_query_error("/^chrome/").is_none());
        let (plain, patterns) = split_regex_query("edge /^ms/ name:\"a b\"");
        assert_eq!(plain, "edge name:\"a b\"");
        assert_eq!(patterns, vec!["^ms".to_string()]);
    }

    #[test]
    fn collapsed_tree_rows_add_up_their_visible_branch() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"root.exe","cpu":2.0,"privateWs":100}),
            json!({"pid":2,"ppid":1,"createTime":2,"name":"child.exe","cpu":5.0,"privateWs":200}),
            json!({"pid":3,"ppid":2,"createTime":3,"name":"leaf.exe","cpu":7.0,"privateWs":300}),
        ];
        let empty = HashSet::new();
        let hosted = HashMap::new();
        fn options<'a>(
            subtree_sums: bool,
            tree_expanded: &'a HashSet<String>,
            empty: &'a HashSet<String>,
            hosted: &'a HashMap<u64, Vec<String>>,
        ) -> ProcessOptions<'a> {
            ProcessOptions {
                mode: "tree",
                query: "",
                sort: "pid",
                descending: false,
                expanded: empty,
                tree_expanded,
                tree_folded: empty,
                tree_depth: 0,
                subtree_sums,
                sections: empty,
                hosted,
                visibility: None,
                users: None,
                user_folds: empty,
                pinned: empty,
                pinned_only: false,
                conditions: None,
                open: false,
            }
        }
        let rows = process_rows(&processes, options(true, &empty, &empty, &hosted));
        assert_eq!(pids(&rows), [1]);
        assert!(rows[0].subtree_sum());
        assert_eq!(rows[0].title, "root.exe(3)");
        assert_eq!(rows[0].metric("cpu"), Some(14.));
        assert_eq!(rows[0].metric("mem"), Some(600.));
        let off = process_rows(&processes, options(false, &empty, &empty, &hosted));
        assert_eq!(off[0].title, "root.exe(3)");
        assert_eq!(off[0].metric("cpu"), Some(2.));
        let opened: HashSet<String> = [identity(&processes[0])].into_iter().collect();
        let expanded = process_rows(&processes, options(true, &opened, &empty, &hosted));
        assert_eq!(pids(&expanded), [1, 2]);
        assert!(expanded[0].subtree_sum());
        assert_eq!(expanded[0].title, "root.exe(3)");
        assert_eq!(expanded[0].metric("cpu"), Some(14.));
        assert!(expanded[1].subtree_sum());
        assert_eq!(expanded[1].title, "child.exe(2)");
        assert_eq!(expanded[1].metric("cpu"), Some(12.));
    }

    #[test]
    fn tree_groups_apps_and_services_as_separate_branches() {
        let processes = vec![
            json!({"pid":1,"ppid":0,"createTime":1,"name":"explorer.exe","path":"C:/Windows/explorer.exe","appWindow":true,"cpu":1.0,"privateWs":10}),
            json!({"pid":2,"ppid":1,"createTime":2,"name":"msedge.exe","description":"Microsoft Edge","path":"C:/Edge/msedge.exe","appWindow":true,"cpu":2.0,"privateWs":100}),
            json!({"pid":3,"ppid":2,"createTime":3,"name":"msedge.exe","description":"Microsoft Edge","path":"C:/Edge/msedge.exe","cpu":3.0,"privateWs":200}),
            json!({"pid":4,"ppid":0,"createTime":1,"name":"services.exe","path":"C:/Windows/services.exe","windowsProcess":true,"cpu":0.1,"privateWs":5}),
            json!({"pid":5,"ppid":4,"createTime":2,"name":"vmcompute.exe","description":"Hyper-V 호스트 계산 서비스","path":"C:/Windows/vmcompute.exe","cpu":4.0,"privateWs":300}),
            json!({"pid":6,"ppid":5,"createTime":3,"name":"vmwp.exe","path":"C:/Windows/vmwp.exe","cpu":5.0,"privateWs":400}),
            json!({"pid":7,"ppid":6,"createTime":4,"name":"vmmemWSL","path":"","cpu":6.0,"privateWs":500}),
            json!({"pid":8,"ppid":1,"createTime":2,"name":"trayhelper.exe","path":"C:/Tools/trayhelper.exe","cpu":0.5,"privateWs":50}),
        ];
        let empty = HashSet::new();
        let hosted = HashMap::new();
        let options = ProcessOptions {
            mode: "tree",
            query: "",
            sort: "pid",
            descending: false,
            expanded: &empty,
            tree_expanded: &empty,
            tree_folded: &empty,
            tree_depth: 0,
            subtree_sums: true,
            sections: &empty,
            hosted: &hosted,
            visibility: None,
            users: None,
            user_folds: &empty,
            pinned: &empty,
            pinned_only: false,
            conditions: None,
            open: true,
        };
        let rows = process_rows(&processes, options);
        assert_eq!(pids(&rows), [1, 2, 3, 4, 5, 6, 7, 8]);
        let find = |title: &str| {
            rows.iter()
                .find(|row| row.title.starts_with(title))
                .unwrap()
        };
        let explorer = find("explorer.exe");
        assert!(!explorer.expandable);
        assert_eq!(explorer.metric("cpu"), Some(1.));
        let helper = find("trayhelper.exe");
        assert_eq!(helper.depth, 0);
        assert!(!helper.expandable);
        let edge = find("Microsoft Edge");
        assert_eq!(edge.title, "Microsoft Edge(2)");
        assert_eq!(edge.metric("cpu"), Some(5.));
        assert_eq!(edge.metric("mem"), Some(300.));
        let services = find("services.exe");
        assert!(!services.expandable);
        let hyper_v = find("Hyper-V 호스트 계산 서비스");
        assert_eq!(hyper_v.title, "Hyper-V 호스트 계산 서비스(3)");
        assert_eq!(hyper_v.metric("cpu"), Some(15.));
        assert_eq!(hyper_v.metric("mem"), Some(1200.));
    }

    #[test]
    fn app_groups_name_their_process_count() {
        let processes = vec![
            json!({"pid":2,"ppid":1,"createTime":2,"name":"msedge.exe","description":"Microsoft Edge","path":"C:/Edge/msedge.exe","cpu":2.0,"privateWs":100}),
            json!({"pid":3,"ppid":2,"createTime":3,"name":"msedge.exe","description":"Microsoft Edge","path":"C:/Edge/msedge.exe","cpu":3.0,"privateWs":200}),
        ];
        let empty = HashSet::new();
        let hosted = HashMap::new();
        let rows = process_rows(
            &processes,
            ProcessOptions {
                mode: "apps",
                query: "",
                sort: "pid",
                descending: false,
                expanded: &empty,
                tree_expanded: &empty,
                tree_folded: &empty,
                tree_depth: 0,
                subtree_sums: true,
                sections: &empty,
                hosted: &hosted,
                visibility: None,
                users: None,
                user_folds: &empty,
                pinned: &empty,
                pinned_only: false,
                conditions: None,
                open: false,
            },
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Microsoft Edge(2)");
        assert_eq!(rows[0].metric("cpu"), Some(5.));
        assert_eq!(rows[0].metric("mem"), Some(300.));
    }

    #[test]
    fn detail_charts_keep_pid_reuse_and_missing_readings_apart() {
        let mut timeline = Timeline::new();
        let sample = |timestamp: u64, pid: u64, created: i64, cpu: Option<f64>| {
            let mut process = json!({
                "pid": pid,
                "createTime": created,
                "name": "app.exe",
                "path": "C:/app.exe",
                "privateWs": 1000,
            });
            if let Some(cpu) = cpu {
                process["cpu"] = json!(cpu);
            }
            json!({"timestamp": timestamp, "system": {"cpu": 1}, "processes": [process]})
        };
        timeline.push(&sample(0, 1, 1, Some(2.)), 1000.);
        timeline.push(&sample(1000, 1, 1, None), 1000.);
        let old = timeline.points("process.1:1.cpu").unwrap();
        assert_eq!(old, vec![(0., Some(2.)), (1000., None)]);
        timeline.push(&sample(2000, 1, 2, Some(7.)), 1000.);
        // The exited instance is gone, and the reused PID starts clean.
        assert!(timeline.points("process.1:1.cpu").is_none());
        let new = timeline.points("process.1:2.cpu").unwrap();
        assert_eq!(new, vec![(2000., Some(7.))]);
        // The details chart reads the same process and group keys.
        assert_eq!(timeline.points("process.1:2.mem").unwrap().len(), 1);
        assert!(timeline.points("group.g:image:c:\\app.exe.cpu").is_some());
    }
}
