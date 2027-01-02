//! Rows of the service, startup, connection and container lists.
//!
//! A list is built from its source (the page's last read) and what the page
//! shows it with (`ListSpec`), all owned: the connection list, thousands of
//! rows that change with every read and name their owners from every sample,
//! is built off the UI thread, and the UI thread only installs the result
//! (`Desktop::refresh_connections`).
use super::collation::{self, SortKey};
use super::model::{Row, boolean, text, values};
use super::theme::label;
use super::*;
use goodgood_core::i18n::Locale;
use std::cmp::Ordering;

/// What a connection row shows of the process that owns it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Owner {
    pub name: String,
    pub description: String,
    pub icon: Value,
    pub windows: bool,
}

/// Connection owners by PID.
pub(super) type Owners = HashMap<u64, Owner>;

/// The owners of `connections` in a snapshot's process list.
pub(super) fn owners(processes: &[Value], connections: &[Value]) -> Owners {
    let owning: HashSet<u64> = connections
        .iter()
        .filter_map(|c| c["pid"].as_u64())
        .collect();
    owners_of(processes, &owning)
}

/// The owners whose process IDs are in `owning`.
pub(super) fn owners_of(processes: &[Value], owning: &HashSet<u64>) -> Owners {
    processes
        .iter()
        .filter_map(|p| {
            let pid = p["pid"].as_u64().filter(|pid| owning.contains(pid))?;
            Some((
                pid,
                Owner {
                    name: text(p, "name").to_owned(),
                    description: text(p, "description").to_owned(),
                    icon: p["icon"].clone(),
                    windows: boolean(p, "windowsProcess"),
                },
            ))
        })
        .collect()
}

/// What a list page shows its source with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ListSpec {
    pub page: String,
    /// The first column's key: it sorts by title (connections: by owner).
    pub first: &'static str,
    pub query: String,
    /// The column filters that narrow the list, as (column, choice).
    pub filters: Vec<(&'static str, String)>,
    pub sort: String,
    pub descending: bool,
    /// The page's row marks (notes and pins), by mark key.
    pub marks: Value,
    /// Titles and the collation order follow the interface language.
    pub locale: Locale,
    pub visibility: Option<visibility::Rules>,
    /// Connections are grouped by owning program, or containers by Compose
    /// project.
    pub grouped: bool,
    /// Folded group keys of the grouped list, sorted by key.
    pub collapsed_groups: Vec<String>,
}

/// Prefix of the heading rows of the grouped containers view.
const CONTAINER_GROUP_PREFIX: &str = "cg:";

fn container_group(raw: &Value) -> (String, String) {
    match raw["project"]
        .as_str()
        .map(str::trim)
        .filter(|project| !project.is_empty())
    {
        Some(project) => (format!("project:{project}"), project.to_owned()),
        None => ("standalone".into(), label("containers.grouping.standalone")),
    }
}

/// Wraps the filtered, ordered container rows into Compose project groups.
/// Containers without a project follow in their own group. While searching,
/// every group opens.
fn group_container_rows(rows: Vec<Row>, collapsed: &[String], unlocked: bool) -> Vec<Row> {
    if rows.is_empty() {
        return rows;
    }
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (String, Vec<Row>)> = HashMap::new();
    for row in rows {
        let (key, title) = container_group(&row.raw);
        if !groups.contains_key(&key) {
            order.push(key.clone());
            groups.insert(key.clone(), (title, Vec::new()));
        }
        if let Some((_, children)) = groups.get_mut(&key) {
            children.push(row);
        }
    }
    let mut entries: Vec<(String, String, Vec<Row>)> = order
        .into_iter()
        .filter_map(|key| {
            let (title, children) = groups.remove(&key)?;
            Some((key, title, children))
        })
        .collect();
    entries.sort_by(|a, b| {
        (a.0 == "standalone")
            .cmp(&(b.0 == "standalone"))
            .then_with(|| collation::key(&a.1).cmp(&collation::key(&b.1)))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut out = Vec::new();
    for (key, title, children) in entries {
        let total = children.len();
        let running = children
            .iter()
            .filter(|row| text(&row.raw, "state") == "running")
            .count();
        let expanded = unlocked || !collapsed.iter().any(|collapsed_key| collapsed_key == &key);
        let mut heading = Row::item(
            serde_json::json!({"entryCount": total.to_string()}),
            format!("{CONTAINER_GROUP_PREFIX}{key}"),
            title,
        );
        heading.section = Some("container".into());
        heading.expanded = expanded;
        heading.detail = tr!("containers.groupSummary", running = running, total = total);
        out.push(heading);
        if expanded {
            for mut child in children {
                child.nested = true;
                out.push(child);
            }
        }
    }
    out
}

/// How long a newly opened connection keeps its pale highlight.
pub(super) const RECENT_CONNECTION_HIGHLIGHT: std::time::Duration =
    std::time::Duration::from_millis(2500);
/// Prefix of the heading rows of the grouped connections view.
const NETWORK_GROUP_PREFIX: &str = "ng:";

/// The keys in `current` that were not in `previous`. The first read has no
/// previous keys, so opening the page does not highlight every connection.
pub(super) fn new_connection_keys(
    previous: Option<&HashSet<String>>,
    current: &HashSet<String>,
) -> Vec<String> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    let mut added: Vec<String> = current.difference(previous).cloned().collect();
    added.sort();
    added
}

/// The owning-program group of a connection: its program name, unowned, or
/// exited. The title is the program description or name shown in the heading.
fn connection_group(raw: &Value, owner: Option<&Owner>) -> (String, String) {
    if raw["pid"].as_u64() == Some(0) {
        return ("unowned".into(), label("connections.unowned"));
    }
    match owner {
        Some(owner) if !owner.name.is_empty() => (
            format!("proc:{}", owner.name.to_lowercase()),
            if owner.description.is_empty() {
                owner.name.clone()
            } else {
                owner.description.clone()
            },
        ),
        Some(owner) if !owner.description.is_empty() => (
            format!("desc:{}", owner.description.to_lowercase()),
            owner.description.clone(),
        ),
        _ => ("exited".into(), label("connections.exited")),
    }
}

/// The group key used to close every connection of one app group.
pub(super) fn connection_group_key(raw: &Value, owner: Option<&Owner>) -> String {
    connection_group(raw, owner).0
}

/// Wraps the filtered, ordered connection rows into app groups. Pinned
/// connections stay pinned and lead their group; groups with pinned rows come
/// first, the rest follow by title. While searching, every group opens.
fn group_connection_rows(
    mut rows: Vec<Row>,
    owners: &Owners,
    collapsed: &[String],
    unlocked: bool,
) -> Vec<Row> {
    if rows.is_empty() {
        return rows;
    }
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (String, Vec<Row>)> = HashMap::new();
    for row in rows.drain(..) {
        let owner = row.raw["pid"]
            .as_u64()
            .filter(|pid| *pid != 0)
            .and_then(|pid| owners.get(&pid));
        let (key, title) = connection_group(&row.raw, owner);
        if !groups.contains_key(&key) {
            order.push(key.clone());
            groups.insert(key.clone(), (title, Vec::new()));
        }
        if let Some((_, children)) = groups.get_mut(&key) {
            children.push(row);
        }
    }
    let mut entries: Vec<(String, String, Vec<Row>)> = order
        .into_iter()
        .filter_map(|key| {
            let (title, children) = groups.remove(&key)?;
            Some((key, title, children))
        })
        .collect();
    entries.sort_by(|a, b| {
        let pinned_a = a.2.iter().any(|row| row.pinned);
        let pinned_b = b.2.iter().any(|row| row.pinned);
        pinned_b
            .cmp(&pinned_a)
            .then_with(|| collation::key(&a.1).cmp(&collation::key(&b.1)))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut out = Vec::new();
    for (key, title, mut children) in entries {
        let total = children.len();
        let listen = children
            .iter()
            .filter(|row| text(&row.raw, "state") == "listen")
            .count();
        let established = children
            .iter()
            .filter(|row| text(&row.raw, "state") == "established")
            .count();
        let expanded = unlocked || !collapsed.iter().any(|collapsed_key| collapsed_key == &key);
        let mut heading = Row::item(
            serde_json::json!({"entryCount": total.to_string()}),
            format!("{NETWORK_GROUP_PREFIX}{key}"),
            title,
        );
        heading.section = Some("network".into());
        heading.expanded = expanded;
        heading.members = children.iter().map(|child| child.raw.clone()).collect();
        heading.detail = tr!(
            "connections.groupSummary",
            listen = listen,
            established = established
        );
        out.push(heading);
        if expanded {
            children.sort_by_key(|row| !row.pinned);
            for mut child in children {
                child.nested = true;
                out.push(child);
            }
        }
    }
    out
}

/// The qualifier keys a list page's search understands.
fn qualifier_keys(page: &str) -> &'static [&'static str] {
    match page {
        "network" => &[
            "proto",
            "state",
            "port",
            "pid",
            "remote",
            "local",
            "process",
            "direction",
            "scope",
            "service",
        ],
        "services" => &["state", "start", "pid", "name", "desc"],
        "startup" => &["publisher", "status", "command", "name", "location"],
        "containers" => &["state", "image", "name", "id"],
        _ => &[],
    }
}

/// A row's text values for a qualifier key, lowercase.
fn qualifier_texts(page: &str, key: &str, raw: &Value, owner: Option<&Owner>) -> Vec<String> {
    let lower = |value: &str| value.to_lowercase();
    match (page, key) {
        // `tcp` is both stacks, `tcp6` only IPv6.
        ("network", "proto") => {
            let protocol = text(raw, "protocol");
            let mut found = vec![lower(protocol)];
            if boolean(raw, "ipv6") {
                found.push(lower(&format!("{protocol}6")));
                // The column's own spelling.
                found.push(lower(&format!("{protocol}v6")));
            }
            found
        }
        ("network", "state") => {
            let state = text(raw, "state");
            if state.is_empty() {
                vec![]
            } else {
                vec![
                    lower(state),
                    lower(&label(&format!("connections.state.{state}"))),
                ]
            }
        }
        ("network", "remote") => vec![lower(text(raw, "remoteAddress"))],
        ("network", "local") => vec![lower(text(raw, "localAddress"))],
        ("network", "process") => owner
            .map(|p| vec![lower(&p.name), lower(&p.description)])
            .unwrap_or_default(),
        ("network", "direction") => connection_label_texts("direction", raw),
        ("network", "scope") => connection_label_texts("scope", raw),
        ("network", "service") => {
            let service = text(raw, "service");
            if service.is_empty() {
                Vec::new()
            } else {
                vec![lower(service)]
            }
        }
        ("services", "state") => vec![
            lower(text(raw, "state")),
            lower(&label(&format!("services.state.{}", text(raw, "state")))),
        ],
        ("services", "start") => vec![
            lower(text(raw, "startType")),
            lower(&label(&format!(
                "services.startType.{}",
                text(raw, "startType")
            ))),
        ],
        ("services", "desc") => vec![lower(text(raw, "description"))],
        ("services", "name") => vec![lower(text(raw, "name")), lower(text(raw, "displayName"))],
        ("startup", "publisher") => vec![lower(text(raw, "publisher"))],
        ("startup", "command") => vec![lower(text(raw, "command"))],
        ("startup", "name") => vec![lower(text(raw, "name")), lower(text(raw, "entry"))],
        ("startup", "location") => vec![
            lower(text(raw, "location")),
            lower(&label(&format!(
                "startup.location.{}",
                text(raw, "location")
            ))),
        ],
        ("startup", "status") => {
            if boolean(raw, "enabled") {
                vec!["on".into(), "enabled".into()]
            } else {
                vec!["off".into(), "disabled".into()]
            }
        }
        ("containers", "state") => vec![
            lower(text(raw, "state")),
            lower(&label(&format!("containers.state.{}", text(raw, "state")))),
        ],
        ("containers", "image") => vec![lower(text(raw, "image"))],
        ("containers", "name") => vec![lower(text(raw, "name"))],
        ("containers", "id") => vec![lower(text(raw, "id")), lower(text(raw, "fullId"))],
        _ => vec![],
    }
}

/// The stable key of a connection row.
pub(super) fn connection_key(raw: &Value) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}",
        text(raw, "protocol"),
        boolean(raw, "ipv6"),
        raw["pid"],
        text(raw, "localAddress"),
        raw["localPort"],
        text(raw, "remoteAddress"),
        raw["remotePort"]
    )
}

/// Short localized trigger descriptions for a startup row's trigger column.
pub(super) fn startup_trigger_texts(raw: &Value) -> Vec<String> {
    values(&raw["triggers"])
        .iter()
        .filter_map(startup_trigger_text)
        .collect()
}

fn startup_trigger_text(trigger: &Value) -> Option<String> {
    let (kind, time) = match trigger {
        Value::String(kind) => (kind.as_str(), None),
        _ => (text(trigger, "kind"), trigger["time"].as_str()),
    };
    let time = time.filter(|time| !time.is_empty());
    match kind {
        "boot" => Some(label("startup.trigger.boot")),
        "logon" => Some(label("startup.trigger.logon")),
        "time" => Some(match time {
            Some(time) => tr!("startup.trigger.time", time = time),
            None => label("startup.trigger.timePlain"),
        }),
        "daily" => Some(match time {
            Some(time) => tr!("startup.trigger.daily", time = time),
            None => label("startup.trigger.dailyPlain"),
        }),
        "weekly" => Some(match time {
            Some(time) => tr!("startup.trigger.weekly", time = time),
            None => label("startup.trigger.weeklyPlain"),
        }),
        "monthly" => Some(match time {
            Some(time) => tr!("startup.trigger.monthly", time = time),
            None => label("startup.trigger.monthlyPlain"),
        }),
        _ => None,
    }
}

/// Maps a startup location key to its user-agnostic source kind for the
/// location column filter.
fn startup_location_group(location: &str) -> &'static str {
    match location {
        "hkcuRun" | "hklmRun" | "hklmRun32" => "registry",
        "userFolder" | "commonFolder" => "folder",
        "package" => "package",
        "userTask" | "commonTask" | "systemTask" | "otherTask" => "task",
        "hkcuRunOnce" | "hklmRunOnce" | "hklmRunOnce32" | "hklmWinlogon" | "hkcuWinlogon"
        | "appInit64" | "appInit32" | "ifeoDebugger" | "bootExecute" | "lsaPackages"
        | "shellExecuteHooks" | "shellIconOverlay" | "browserHelpers" => "advanced",
        _ => "",
    }
}

/// Whether an advanced startup entry is read-only and therefore cannot be
/// toggled or deleted from the page.
pub(super) fn startup_editable(raw: &Value) -> bool {
    !boolean(raw, "advanced") && raw["blocked"].is_null()
}

/// Whether a service row is a driver rather than a Win32 service.
pub(super) fn service_is_driver(raw: &Value) -> bool {
    let kind = text(raw, "kind");
    kind == "kernelDriver" || kind == "fileSystemDriver"
}

/// Whether a service kind filter choice needs drivers enumerated at all.
fn services_kind_wants_drivers(choice: Option<&str>) -> bool {
    matches!(choice, Some("drivers" | "all"))
}

fn service_kind_of(raw: &Value) -> &str {
    let kind = text(raw, "kind");
    if kind.is_empty() { "service" } else { kind }
}

/// A derived network label and its localized spelling, for search and sorting.
fn connection_label_texts(kind: &str, raw: &Value) -> Vec<String> {
    let value = text(raw, kind);
    if value.is_empty() {
        return Vec::new();
    }
    vec![
        value.to_lowercase(),
        label(&format!("connections.{kind}.{value}")).to_lowercase(),
    ]
}

/// A state column choice covers one TCP state or a group of them.
fn connection_state_matches(state: &str, choice: &str) -> bool {
    match choice {
        "syn" => matches!(state, "synSent" | "synReceived"),
        "closing" => matches!(
            state,
            "finWait1" | "finWait2" | "closeWait" | "closing" | "lastAck"
        ),
        _ => state == choice,
    }
}

/// A row's numeric values for a qualifier key.
fn qualifier_numbers(page: &str, key: &str, raw: &Value) -> Vec<f64> {
    let numbers = |keys: &[&str]| {
        keys.iter()
            .filter_map(|key| raw[*key].as_f64())
            .collect::<Vec<_>>()
    };
    match (page, key) {
        ("network", "port") => numbers(&["localPort", "remotePort"]),
        ("network" | "services", "pid") => numbers(&["pid"]),
        _ => vec![],
    }
}

/// How a row compares in the chosen order, computed once per row.
enum Order {
    Key(SortKey),
    Protocol(SortKey, bool),
    Bool(bool),
    Number(f64),
}
impl Order {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Order::Key(a), Order::Key(b)) => a.cmp(b),
            (Order::Protocol(a, a6), Order::Protocol(b, b6)) => a.cmp(b).then_with(|| a6.cmp(b6)),
            (Order::Bool(a), Order::Bool(b)) => a.cmp(b),
            (Order::Number(a), Order::Number(b)) => a.total_cmp(b),
            // One column gives every row the same kind, except a mix of
            // values compared as text.
            _ => Ordering::Equal,
        }
    }
}

/// Where a container state sorts: running first.
fn state_rank(state: &str) -> u8 {
    match state {
        "running" => 0,
        "restarting" => 1,
        "paused" => 2,
        "created" => 3,
        "removing" => 4,
        "exited" => 5,
        "dead" => 6,
        _ => 7,
    }
}

/// The rows of a service, startup, connection, container or audit list, in the page's order with
/// pinned rows first, as the tables show them.
pub(super) fn list_rows(spec: &ListSpec, source: &[Value], owners: &Owners) -> Vec<Row> {
    let page = spec.page.as_str();
    let network = page == "network";
    // Field qualifiers (`state:listen`) narrow the rows; what is left is the plain search.
    let parsed = query::parse(&spec.query, qualifier_keys(page));
    let query = parsed.text.clone();
    let marks = &spec.marks;
    // Listening sockets by owner and port: a connection on such a port is local.
    let listening: HashSet<(Option<u64>, Option<u64>)> = if network {
        source
            .iter()
            .filter(|c| text(c, "state") == "listen")
            .map(|c| (c["pid"].as_u64(), c["localPort"].as_u64()))
            .collect()
    } else {
        HashSet::new()
    };
    // A number is almost always a port or PID: match it exactly, so 80 does not find 8080.
    let number_query = query.parse::<u64>().ok();
    let contains = |value: &str| value.to_lowercase().contains(&query);
    let exited = network.then(|| label("connections.exited"));
    let owner = |raw: &Value| {
        raw["pid"]
            .as_u64()
            .filter(|pid| *pid != 0)
            .and_then(|pid| owners.get(&pid))
    };
    let advanced_startup = spec
        .filters
        .iter()
        .any(|(column, choice)| *column == "location" && choice == "advanced");
    let mut rows: Vec<Row> = source
        .iter()
        .filter(|raw| {
            !network
                || spec.visibility.as_ref().is_none_or(|rules| {
                    raw["pid"].as_u64() != Some(0)
                        && owner(raw).is_none_or(|p| !rules.hides(&p.name, p.windows))
                })
        })
        .filter(|raw| page != "startup" || advanced_startup || !boolean(raw, "advanced"))
        .filter(|raw| {
            spec.filters.iter().all(|(column, choice)| match *column {
                // "tcp6" is TCP over IPv6, "tcp" over IPv4.
                "protocol" => {
                    let (protocol, ipv6) = choice
                        .strip_suffix('6')
                        .map_or((choice.as_str(), false), |protocol| (protocol, true));
                    text(raw, "protocol") == protocol && boolean(raw, "ipv6") == ipv6
                }
                "state" if network => connection_state_matches(text(raw, "state"), choice),
                "kind" if page == "services" => match choice.as_str() {
                    "services" => service_kind_of(raw) == "service",
                    "drivers" => service_is_driver(raw),
                    _ => service_kind_of(raw) == choice,
                },
                "location" if page == "startup" => {
                    let advanced = boolean(raw, "advanced");
                    if choice == "advanced" {
                        advanced
                    } else {
                        !advanced && startup_location_group(text(raw, "location")) == choice
                    }
                }
                column if page == "devices" => {
                    super::devices::DeviceState::filter_matches(raw, column, choice)
                }
                column => text(raw, column) == choice,
            })
        })
        .filter_map(|raw| {
            // Keys, titles and marks come from the source entry; only the rows
            // shown are copied.
            let (key, title, mark_key) = match page {
                "services" => {
                    let key = text(raw, "name").to_owned();
                    // Service names are case-insensitive.
                    let mark = key.to_lowercase();
                    (key, text(raw, "displayName").to_owned(), Some(mark))
                }
                "startup" => {
                    let key = text(raw, "id").to_owned();
                    (key.clone(), text(raw, "name").to_owned(), Some(key))
                }
                // A container is its full identifier; the name is the title.
                "containers" => (
                    text(raw, "fullId").to_owned(),
                    text(raw, "name").to_owned(),
                    None,
                ),
                // An audit item is its number.
                "audit" => {
                    let id = text(raw, "id").to_owned();
                    (id.clone(), id, None)
                }
                // A device row is one physical device, keyed by its group.
                "devices" => (
                    text(raw, "key").to_owned(),
                    text(raw, "name").to_owned(),
                    None,
                ),
                "network" => {
                    let key = connection_key(raw);
                    let process = owner(raw);
                    let title = match process {
                        Some(p) if p.description.is_empty() => p.name.clone(),
                        Some(p) => p.description.clone(),
                        None if raw["pid"].as_u64() == Some(0) => label("connections.unowned"),
                        None => exited.clone().unwrap_or_default(),
                    };
                    let mark = process.map(|process| {
                        let name = process.name.to_lowercase();
                        let protocol = text(raw, "protocol");
                        let local = raw["remoteAddress"].is_null()
                            || listening
                                .contains(&(raw["pid"].as_u64(), raw["localPort"].as_u64()));
                        if local {
                            format!("{protocol}|{name}|local|{}", raw["localPort"])
                        } else {
                            format!(
                                "{protocol}|{name}|remote|{}|{}",
                                text(raw, "remoteAddress"),
                                raw["remotePort"]
                                    .as_u64()
                                    .map(|p| p.to_string())
                                    .unwrap_or_default()
                            )
                        }
                    });
                    (key, title, mark)
                }
                _ => return None,
            };
            let mark = mark_key.as_ref().map(|key| &marks[key]);
            let note = mark.and_then(|m| m["note"].as_str()).map(str::to_owned);
            let pinned = mark.is_some_and(|m| boolean(m, "pinned"));
            if !parsed.qualifiers.is_empty()
                && !parsed.passes(
                    |key| qualifier_texts(page, key, raw, owner(raw)),
                    |key| qualifier_numbers(page, key, raw),
                )
            {
                return None;
            }
            if !query.is_empty() {
                let found_note = note.as_deref().is_some_and(contains);
                let found = match page {
                    "services" => {
                        number_query.is_some_and(|n| raw["pid"].as_u64() == Some(n))
                            || contains(text(raw, "name"))
                            || contains(text(raw, "displayName"))
                            || contains(text(raw, "description"))
                            || found_note
                    }
                    "containers" => {
                        contains(text(raw, "name"))
                            || contains(text(raw, "image"))
                            || contains(text(raw, "id"))
                            || contains(&label(&format!("containers.state.{}", text(raw, "state"))))
                    }
                    "audit" => contains(text(raw, "id")) || contains(text(raw, "title")),
                    "devices" => {
                        let category =
                            label(&format!("devicesPage.category.{}", text(raw, "kindKey")));
                        let connection =
                            label(&format!("devicesPage.connection.{}", text(raw, "busKey")));
                        let status =
                            label(&format!("devicesPage.status.{}", text(raw, "statusKey")));
                        number_query
                            .is_some_and(|number| raw["problemCode"].as_u64() == Some(number))
                            || contains(text(raw, "name"))
                            || contains(text(raw, "description"))
                            || contains(text(raw, "manufacturer"))
                            || contains(text(raw, "hardwareId"))
                            || contains(&category)
                            || contains(&connection)
                            || contains(&status)
                    }
                    "startup" => {
                        contains(text(raw, "name"))
                            || contains(text(raw, "entry"))
                            || contains(text(raw, "publisher"))
                            || contains(text(raw, "command"))
                            || found_note
                    }
                    _ => match number_query {
                        Some(n) => {
                            raw["localPort"].as_u64() == Some(n)
                                || raw["remotePort"].as_u64() == Some(n)
                                || raw["pid"].as_u64() == Some(n)
                        }
                        None => {
                            contains(&title)
                                || text(raw, "localAddress").contains(&query)
                                || text(raw, "remoteAddress").contains(&query)
                                || contains(text(raw, "service"))
                                || connection_label_texts("direction", raw)
                                    .iter()
                                    .any(|value| contains(value))
                                || connection_label_texts("scope", raw)
                                    .iter()
                                    .any(|value| contains(value))
                                || owner(raw)
                                    .is_some_and(|p| contains(&p.name) || contains(&p.description))
                                || found_note
                        }
                    },
                };
                if !found {
                    return None;
                }
            }
            let mut raw = raw.clone();
            if network && let Some(process) = owner(&raw) {
                raw["icon"] = process.icon.clone();
            }
            let mut row = Row::item(raw, key, title);
            row.mark_key = mark_key;
            row.note = note;
            row.pinned = pinned;
            Some(row)
        })
        .collect();
    // The interface's table order: text collates as names do, numbers compare
    // by value, and equal rows keep the source order.
    let key = spec.sort.as_str();
    let mut ordered: Vec<(Order, Row)> = rows
        .drain(..)
        .map(|row| {
            let order = if key == spec.first && network {
                // Owners sort by executable name.
                Order::Key(collation::key(
                    owner(&row.raw).map_or("", |p| p.name.as_str()),
                ))
            } else if key == spec.first {
                Order::Key(collation::key(&row.title))
            } else if page == "containers" && key == "state" {
                // Running containers first, then in the order a container's
                // life goes.
                Order::Number(f64::from(state_rank(text(&row.raw, "state"))))
            } else if key == "protocol" {
                Order::Protocol(
                    collation::key(text(&row.raw, key)),
                    boolean(&row.raw, "ipv6"),
                )
            } else if network && matches!(key, "direction" | "scope") {
                let value = text(&row.raw, key);
                let shown = if value.is_empty() {
                    String::new()
                } else {
                    label(&format!("connections.{key}.{value}"))
                };
                Order::Key(collation::key(&shown))
            } else if page == "startup" && key == "trigger" {
                let shown = startup_trigger_texts(&row.raw).join(" · ");
                Order::Key(collation::key(&shown))
            } else {
                match &row.raw[key] {
                    Value::Bool(value) => Order::Bool(*value),
                    // A missing port compares as 0 next to numbers.
                    Value::Number(value) => Order::Number(value.as_f64().unwrap_or(0.)),
                    Value::Null => Order::Number(f64::NAN),
                    value => Order::Key(collation::key(value.as_str().unwrap_or(""))),
                }
            };
            (order, row)
        })
        .collect();
    // A column of numbers and missing values: the missing ones compare as 0;
    // a column without numbers compares them as empty text.
    let numbers = ordered
        .iter()
        .any(|(order, _)| matches!(order, Order::Number(n) if !n.is_nan()));
    for (order, _) in &mut ordered {
        if let Order::Number(n) = order
            && n.is_nan()
        {
            *order = if numbers {
                Order::Number(0.)
            } else {
                Order::Key(collation::key(""))
            };
        }
    }
    ordered.sort_by(|(a, _), (b, _)| {
        let order = a.cmp(b);
        if spec.descending {
            order.reverse()
        } else {
            order
        }
    });
    let mut rows: Vec<Row> = ordered.into_iter().map(|(_, row)| row).collect();
    // Problem devices stay at the top whatever the chosen column sorts by.
    if page == "devices" {
        rows.sort_by_key(|row| !boolean(&row.raw, "problem"));
    }
    rows.sort_by_key(|row| !row.pinned);
    if network && spec.grouped {
        let unlocked = !query.is_empty() || !parsed.qualifiers.is_empty();
        rows = group_connection_rows(rows, owners, &spec.collapsed_groups, unlocked);
    } else if page == "containers" && spec.grouped {
        let unlocked = !query.is_empty() || !parsed.qualifiers.is_empty();
        rows = group_container_rows(rows, &spec.collapsed_groups, unlocked);
    }
    rows
}

/// The connection list's inputs, to tell whether rows built from them are current.
#[derive(Clone, PartialEq)]
pub(super) struct ConnectionInputs {
    /// Which read of the list (`Desktop::connections_read`).
    pub read: u64,
    /// Which owners (`Desktop::owners_read`).
    pub owners: u64,
    pub spec: ListSpec,
}

/// Connection rows built for the network page, shown or not.
pub(super) struct ConnectionRows {
    pub inputs: ConnectionInputs,
    pub rows: Arc<Vec<Row>>,
}

impl Desktop {
    /// Moves a connection list given as data (a fixture, a test control) to
    /// where the network page reads it.
    pub(in crate::frontend) fn take_connections(&mut self) {
        if let Some(list) = self.data.remove("connections") {
            self.set_connections(list);
        }
    }
    /// Keeps a new read of the connection list; returns whether it or the
    /// recently closed history changed.
    pub(in crate::frontend) fn set_connections(&mut self, list: Value) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let current = list.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let history_changed = self.connection_history.observe(current, now);
        if self.connections.as_deref() == Some(&list) && !history_changed {
            return false;
        }
        self.connections = Some(Arc::new(list));
        self.connections_read = self.connections_read.wrapping_add(1);
        true
    }
    /// Notes which connections appeared since the previous read so that the
    /// list can highlight them briefly.
    pub(in crate::frontend) fn note_new_connections(&mut self, cx: &mut Context<Self>) {
        let current: HashSet<String> = self
            .connections
            .as_deref()
            .map(values)
            .unwrap_or_default()
            .iter()
            .map(connection_key)
            .collect();
        let now = Instant::now();
        let added = new_connection_keys(self.connection_keys.as_ref(), &current);
        if !added.is_empty() {
            for key in added {
                self.recent_connections.insert(key, now);
            }
            self.schedule_recent_clear(cx);
        }
        self.connection_keys = Some(current);
        self.recent_connections
            .retain(|_, at| now.saturating_duration_since(*at) < RECENT_CONNECTION_HIGHLIGHT);
    }
    fn schedule_recent_clear(&mut self, cx: &mut Context<Self>) {
        if self.recent_clear_pending {
            return;
        }
        self.recent_clear_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(RECENT_CONNECTION_HIGHLIGHT)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.recent_clear_pending = false;
                let now = Instant::now();
                this.recent_connections.retain(|_, at| {
                    now.saturating_duration_since(*at) < RECENT_CONNECTION_HIGHLIGHT
                });
                if !this.recent_connections.is_empty() {
                    this.schedule_recent_clear(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Whether the services page's kind filter asks for drivers, which are
    /// enumerated only then.
    pub(in crate::frontend) fn services_show_drivers(&self) -> bool {
        services_kind_wants_drivers(self.filters.get("services.kindFilter").map(String::as_str))
    }
    /// What a list page's rows are shown with.
    pub(in crate::frontend) fn list_spec(&self, page: &str, first: &'static str) -> ListSpec {
        ListSpec {
            page: page.to_owned(),
            first,
            query: if page == self.page {
                self.query.clone()
            } else {
                self.queries.get(page).cloned().unwrap_or_default()
            },
            // The audit page's filters are its own, not in column headers.
            filters: match page {
                "audit" => self.audit.filters.list(),
                "devices" => self.devices.filters(),
                _ => super::tables::column_filters(page)
                    .iter()
                    .filter_map(|filter| {
                        let choice = self
                            .filters
                            .get(filter.preference)
                            .map(String::as_str)
                            .unwrap_or(filter.default_choice);
                        (choice != "all").then(|| (filter.column, choice.to_owned()))
                    })
                    .collect(),
            },
            sort: if page == self.page {
                self.sort.clone()
            } else {
                self.sorts
                    .get(page)
                    .map(|sort| sort.0.clone())
                    .unwrap_or_else(|| super::tables::saved_sort(page, &self.prefs).0)
            },
            descending: if page == self.page {
                self.descending
            } else {
                self.sorts
                    .get(page)
                    .map(|sort| sort.1)
                    .unwrap_or_else(|| super::tables::saved_sort(page, &self.prefs).1)
            },
            marks: self.marks_of(page),
            locale: goodgood_core::i18n::locale(),
            visibility: self.visibility_rules(page),
            grouped: (page == "network" && self.network_grouped)
                || (page == "containers" && self.containers_grouped),
            collapsed_groups: if page == "network" && self.network_grouped {
                let mut collapsed: Vec<String> = self.network_collapsed.iter().cloned().collect();
                collapsed.sort();
                collapsed
            } else if page == "containers" && self.containers_grouped {
                let mut collapsed: Vec<String> =
                    self.containers_collapsed.iter().cloned().collect();
                collapsed.sort();
                collapsed
            } else {
                Vec::new()
            },
        }
    }
    /// The connections' owners in the current snapshot, read again only for
    /// a new sample or list, and replaced only when a connection's title,
    /// icon, mark or order could change: other processes come and go all the time.
    fn sync_owners(&mut self) {
        let at = (self.sequence, self.connections_read);
        if self.owners_sequence == Some(at) {
            return;
        }
        self.owners_sequence = Some(at);
        let owners = if self.connection_history.len() == 0 {
            owners(
                values(&self.snapshot["processes"]),
                self.connections.as_deref().map(values).unwrap_or_default(),
            )
        } else {
            let mut owning: HashSet<u64> = self
                .connections
                .as_deref()
                .map(values)
                .unwrap_or_default()
                .iter()
                .filter_map(|connection| connection["pid"].as_u64())
                .collect();
            owning.extend(
                self.connection_history
                    .values()
                    .iter()
                    .filter_map(|connection| connection["pid"].as_u64()),
            );
            owners_of(values(&self.snapshot["processes"]), &owning)
        };
        if *self.owners != owners {
            self.owners = Arc::new(owners);
            self.owners_read = self.owners_read.wrapping_add(1);
        }
    }
    fn connection_inputs(&mut self) -> ConnectionInputs {
        self.sync_owners();
        ConnectionInputs {
            read: self.connections_read,
            owners: self.owners_read,
            spec: self.list_spec("network", super::tables::first_column("network")),
        }
    }
    /// The connections and owners for a build on the UI thread. The closed
    /// tab reads the bounded history instead of the live socket table.
    pub(in crate::frontend) fn connection_source(&mut self) -> (Option<Arc<Value>>, Arc<Owners>) {
        self.sync_owners();
        let source = if self.connection_tab == "closed" {
            self.connections
                .as_ref()
                .map(|_| Arc::new(Value::Array(self.connection_history.values())))
        } else {
            self.connections.clone()
        };
        (source, self.owners.clone())
    }
    /// Records rows the UI thread built for the network page, so that the
    /// page can show them again without building them.
    pub(in crate::frontend) fn keep_connection_rows(&mut self, rows: Arc<Vec<Row>>) {
        let inputs = self.connection_inputs();
        // A build still running started earlier: these rows are newer.
        self.connection_build = self.connection_build.wrapping_add(1);
        self.connection_building = None;
        self.connection_rows = Some(ConnectionRows { inputs, rows });
    }
    /// Shows the network page's last rows if they were built for what the page
    /// shows now (perhaps from an earlier read or sample, which a build off the
    /// UI thread then replaces). Returns whether it did.
    pub(in crate::frontend) fn show_kept_connections(&mut self, cx: &mut Context<Self>) -> bool {
        let spec = self.list_spec("network", super::tables::first_column("network"));
        let Some(rows) = self
            .connection_rows
            .as_ref()
            .filter(|kept| kept.inputs.spec == spec)
            .map(|kept| kept.rows.clone())
        else {
            return false;
        };
        self.install_rows(rows, cx);
        self.refresh_connections(cx);
        true
    }
    /// Builds the connection rows off the UI thread when the list, its owners
    /// or how the page shows it changed since the rows last built, and installs
    /// them if the network page is shown; after its entrance if it is entering.
    pub(in crate::frontend) fn refresh_connections(&mut self, cx: &mut Context<Self>) {
        let (source, _) = self.connection_source();
        let Some(source) = source else {
            return;
        };
        let inputs = self.connection_inputs();
        let current = self
            .connection_rows
            .as_ref()
            .is_some_and(|kept| kept.inputs == inputs);
        if current || self.connection_building.as_ref() == Some(&inputs) {
            if current && self.page == "network" {
                self.install_kept_connections(cx);
            }
            return;
        }
        self.connection_build = self.connection_build.wrapping_add(1);
        let build = self.connection_build;
        self.connection_building = Some(inputs.clone());
        let owners = self.owners.clone();
        let spec = inputs.spec.clone();
        let task = cx.background_executor().spawn(async move {
            let started = Instant::now();
            let rows = list_rows(&spec, values(&source), &owners);
            (rows, started.elapsed().as_micros() as u64)
        });
        cx.spawn(async move |this, cx| {
            let (rows, us) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.connection_build != build {
                    return;
                }
                this.connection_building = None;
                this.work.background_list_us += us;
                this.connection_rows = Some(ConnectionRows {
                    inputs,
                    rows: Arc::new(rows),
                });
                if this.page == "network" {
                    this.install_kept_connections(cx);
                }
            });
        })
        .detach();
    }
    /// Installs the kept connection rows on the shown network page, unless
    /// they are already shown. While the page enters it replays its first
    /// frame moved and faded: new rows would draw the whole table again in the
    /// middle of it, so they wait for its end.
    fn install_kept_connections(&mut self, cx: &mut Context<Self>) {
        let Some(rows) = self.connection_rows.as_ref().map(|kept| kept.rows.clone()) else {
            return;
        };
        if Arc::ptr_eq(&rows, &self.rows) {
            return;
        }
        if self.list_page_entering(cx) {
            self.after_entrance(cx);
            return;
        }
        let started = Instant::now();
        self.install_rows(rows, cx);
        super::trace_work(
            "rows",
            Some(&format!("network {} installed", self.rows.len())),
            started,
        );
        // The page's summary counts the list the rows came from.
        cx.notify();
    }
    /// Whether a service, startup or connection list is entering. It replays
    /// its first frame at the animated offset; drawing it again (new rows, or a sample,
    /// which changes nothing there but the status bar) would stall the entrance
    /// for as long as the whole table takes to draw.
    pub(in crate::frontend) fn list_page_entering(&self, cx: &App) -> bool {
        matches!(self.page.as_str(), "services" | "startup" | "network")
            && (self.page_enter_pending || self.page_entering(cx))
    }
    /// Draws the desktop again (and installs the connection rows built
    /// meanwhile) once the page's entrance is over.
    pub(in crate::frontend) fn after_entrance(&mut self, cx: &mut Context<Self>) {
        if self.entrance_queued {
            return;
        }
        self.entrance_queued = true;
        // Before its first frame the entrance has not started.
        let remaining = if self.page_enter_pending {
            widgets::PAGE_ENTER
        } else {
            widgets::PAGE_ENTER.saturating_sub(self.page_switched.elapsed())
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(remaining).await;
            let _ = this.update(cx, |this, cx| {
                this.entrance_queued = false;
                if this.list_page_entering(cx) {
                    // Another page change: wait for its entrance instead.
                    this.after_entrance(cx);
                    return;
                }
                if this.page == "network" {
                    this.install_kept_connections(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    // Not the glob: the frontend's imports bring GPUI's own `test` attribute.
    use super::{
        ListSpec, Row, list_rows, new_connection_keys, owners, service_is_driver,
        services_kind_wants_drivers, startup_editable,
    };
    use serde_json::{Value, json};
    use std::collections::{HashMap, HashSet};

    fn spec(sort: &str, descending: bool, query: &str, marks: Value) -> ListSpec {
        ListSpec {
            page: "network".into(),
            first: "name",
            query: query.into(),
            filters: Vec::new(),
            sort: sort.into(),
            descending,
            marks,
            locale: goodgood_core::i18n::locale(),
            visibility: None,
            grouped: false,
            collapsed_groups: Vec::new(),
        }
    }
    fn connections() -> Vec<Value> {
        vec![
            json!({"protocol":"tcp","ipv6":false,"localAddress":"0.0.0.0","localPort":8080,"remoteAddress":null,"remotePort":null,"state":"listen","pid":10,"direction":"listen","scope":"any","service":"HTTP-alt"}),
            json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":50000,"remoteAddress":"1.1.1.1","remotePort":443,"state":"established","pid":20,"direction":"outbound","scope":"public","service":"HTTPS"}),
            json!({"protocol":"udp","ipv6":false,"localAddress":"0.0.0.0","localPort":80,"remoteAddress":null,"remotePort":null,"state":null,"pid":10,"direction":"bound","scope":"any","service":null}),
            json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":8080,"remoteAddress":"10.0.0.3","remotePort":51000,"state":"established","pid":10,"direction":"inbound","scope":"private","service":"HTTP-alt"}),
        ]
    }
    fn processes() -> Vec<Value> {
        vec![
            json!({"pid":10,"name":"server.exe","description":"","icon":1}),
            json!({"pid":20,"name":"browser.exe","description":"Browser","icon":2}),
            json!({"pid":30,"name":"idle.exe","description":"","icon":3}),
        ]
    }
    fn ports(rows: &[Row]) -> Vec<(u64, Option<u64>)> {
        rows.iter()
            .map(|row| {
                (
                    row.raw["localPort"].as_u64().unwrap_or(0),
                    row.raw["remotePort"].as_u64(),
                )
            })
            .collect()
    }

    fn container_spec(sort: &str, descending: bool, query: &str) -> ListSpec {
        ListSpec {
            page: "containers".into(),
            ..spec(sort, descending, query, Value::Null)
        }
    }
    fn containers() -> Vec<Value> {
        vec![
            json!({"fullId":"aaa111","id":"aaa","name":"web","image":"nginx:1","state":"running","cpu":5.0,"created":300}),
            json!({"fullId":"bbb222","id":"bbb","name":"db","image":"postgres:16","state":"exited","cpu":null,"created":100}),
            json!({"fullId":"ccc333","id":"ccc","name":"Cache","image":"redis","state":"paused","cpu":0.5,"created":200}),
        ]
    }
    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.title.as_str()).collect()
    }

    #[test]
    fn containers_are_keyed_by_their_full_identifier_and_found_by_name_image_or_id() {
        let source = containers();
        let all = list_rows(&container_spec("name", false, ""), &source, &HashMap::new());
        assert_eq!(names(&all), ["Cache", "db", "web"]);
        assert_eq!(
            all.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
            ["ccc333", "bbb222", "aaa111"]
        );
        // Nothing to pin or note on.
        assert!(all.iter().all(|row| row.mark_key.is_none() && !row.pinned));
        let found = |query: &str| {
            let rows = list_rows(
                &container_spec("name", false, query),
                &source,
                &HashMap::new(),
            );
            rows.iter().map(|row| row.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(found("WEB"), ["web"]);
        assert_eq!(found("postgres"), ["db"]);
        assert_eq!(found("ccc"), ["Cache"]);
        // The state's word in the interface's language, not the engine's.
        assert_eq!(
            found(&crate::frontend::theme::label("containers.state.paused")),
            ["Cache"]
        );
        assert!(found("nothing like it").is_empty());
    }

    #[test]
    fn containers_sort_running_first_and_figures_by_value() {
        let source = containers();
        let order = |sort: &str, descending: bool| {
            let rows = list_rows(
                &container_spec(sort, descending, ""),
                &source,
                &HashMap::new(),
            );
            names(&rows)
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(order("state", false), ["web", "Cache", "db"]);
        assert_eq!(order("state", true), ["db", "Cache", "web"]);
        // A container without a figure (stopped) sorts as the least.
        assert_eq!(order("cpu", true), ["web", "Cache", "db"]);
        assert_eq!(order("cpu", false), ["db", "Cache", "web"]);
        assert_eq!(order("created", true), ["web", "Cache", "db"]);
    }

    #[test]
    fn a_container_list_of_many_rows_keeps_every_row_and_long_names_whole() {
        let long = "n".repeat(255);
        let source: Vec<Value> = (0..600)
            .map(|i| json!({"fullId":format!("{i:064}"),"id":format!("{i:012}"),"name":if i == 7 { long.clone() } else { format!("c{i}") },"image":"img","state":"running","cpu":i as f64}))
            .collect();
        let rows = list_rows(&container_spec("cpu", true, ""), &source, &HashMap::new());
        assert_eq!(rows.len(), 600);
        assert_eq!(rows[0].raw["cpu"], 599.0);
        // The text is cut by the table when it is drawn (an ellipsis), not here.
        assert_eq!(
            rows.iter()
                .find(|r| r.key.ends_with('7') && r.title.len() > 200)
                .map(|r| r.title.len()),
            Some(255)
        );
    }

    #[test]
    fn owners_cover_only_processes_with_connections() {
        let owners = owners(&processes(), &connections());
        assert_eq!(owners.len(), 2);
        assert!(!owners.contains_key(&30));
    }

    #[test]
    fn visibility_filters_system_and_unowned_connections_without_hiding_unknown_owners() {
        let source = [0,10,20,30,40].map(|pid|json!({"protocol":"tcp","pid":pid,"localPort":pid+1000,"state":if pid==0{"timeWait"}else{"established"}}));
        let processes = vec![
            json!({"pid":10,"name":"svchost.exe","windowsProcess":true}),
            json!({"pid":20,"name":"cmd.exe","windowsProcess":true}),
            json!({"pid":30,"name":"msedge.exe","windowsProcess":false}),
        ];
        let owners = owners(&processes, &source);
        let mut spec = spec("pid", false, "", Value::Null);
        assert_eq!(list_rows(&spec, &source, &owners).len(), 5);
        spec.visibility = Some(crate::frontend::visibility::Rules::default());
        let rows = list_rows(&spec, &source, &owners);
        assert_eq!(
            rows.iter()
                .map(|r| r.raw["pid"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [20, 30, 40]
        );
        spec.query = "0".into();
        assert!(list_rows(&spec, &source, &owners).is_empty());
        spec.visibility = None;
        assert_eq!(list_rows(&spec, &source, &owners).len(), 1);
    }

    #[test]
    fn connections_take_titles_icons_and_marks_from_their_owners() {
        let source = connections();
        let owners = owners(&processes(), &source);
        let rows = list_rows(&spec("localPort", false, "", json!({})), &source, &owners);
        let browser = rows.iter().find(|row| row.raw["pid"] == 20).unwrap();
        assert_eq!(browser.title, "Browser");
        assert_eq!(browser.raw["icon"], 2);
        assert_eq!(
            browser.mark_key.as_deref(),
            Some("tcp|browser.exe|remote|1.1.1.1|443")
        );
        // A connection to a port its owner listens on is local.
        let served = rows
            .iter()
            .find(|row| row.raw["remotePort"] == 51000)
            .unwrap();
        assert_eq!(served.title, "server.exe");
        assert_eq!(
            served.mark_key.as_deref(),
            Some("tcp|server.exe|local|8080")
        );
    }

    #[test]
    fn missing_ports_sort_as_zero_and_equal_rows_keep_their_order() {
        let source = connections();
        let owners = owners(&processes(), &source);
        let rows = list_rows(&spec("remotePort", false, "", json!({})), &source, &owners);
        assert_eq!(
            ports(&rows),
            vec![
                (8080, None),
                (80, None),
                (50000, Some(443)),
                (8080, Some(51000))
            ]
        );
        let rows = list_rows(&spec("localPort", true, "", json!({})), &source, &owners);
        assert_eq!(
            ports(&rows),
            vec![
                (50000, Some(443)),
                (8080, None),
                (8080, Some(51000)),
                (80, None)
            ]
        );
    }

    #[test]
    fn a_number_finds_ports_and_pids_exactly_and_pinned_rows_lead() {
        let source = connections();
        let owners = owners(&processes(), &source);
        let rows = list_rows(&spec("localPort", false, "80", json!({})), &source, &owners);
        assert_eq!(ports(&rows), vec![(80, None)]);
        let rows = list_rows(&spec("localPort", false, "20", json!({})), &source, &owners);
        assert_eq!(ports(&rows), vec![(50000, Some(443))]);
        let marks = json!({"tcp|browser.exe|remote|1.1.1.1|443":{"pinned":true,"note":"vpn"}});
        let rows = list_rows(
            &spec("localPort", false, "", marks.clone()),
            &source,
            &owners,
        );
        assert_eq!(rows[0].raw["pid"], 20);
        assert!(rows[0].pinned);
        // Notes are searched too.
        let rows = list_rows(&spec("localPort", false, "vpn", marks), &source, &owners);
        assert_eq!(ports(&rows), vec![(50000, Some(443))]);
    }
    #[test]
    fn protocol_and_state_filters_narrow_together() {
        let mut source = connections();
        source.push(json!({"protocol":"tcp","ipv6":true,"localAddress":"::","localPort":8080,"remoteAddress":null,"remotePort":null,"state":"listen","pid":10}));
        source.push(json!({"protocol":"udp","ipv6":true,"localAddress":"::","localPort":5353,"remoteAddress":null,"remotePort":null,"state":null,"pid":10}));
        let owners = owners(&processes(), &source);
        let shown = |filters: &[(&'static str, &str)]| {
            let mut spec = spec("localPort", false, "", json!({}));
            spec.filters = filters.iter().map(|(c, v)| (*c, (*v).to_owned())).collect();
            list_rows(&spec, &source, &owners)
                .iter()
                .map(|row| {
                    (
                        row.raw["localPort"].as_u64().unwrap(),
                        row.raw["ipv6"] == true,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&[("protocol", "udp")]), [(80, false)]);
        assert_eq!(shown(&[("protocol", "udp6")]), [(5353, true)]);
        assert_eq!(shown(&[("protocol", "tcp6")]), [(8080, true)]);
        assert_eq!(shown(&[("protocol", "tcp")]).len(), 3);
        assert_eq!(
            shown(&[("protocol", "tcp"), ("state", "listen")]),
            [(8080, false)]
        );
        assert!(shown(&[("protocol", "udp"), ("state", "listen")]).is_empty());
    }

    #[test]
    fn field_qualifiers_narrow_every_list_page_and_plain_text_still_searches() {
        let owners = owners(&processes(), &connections());
        let spec = |page: &str, query: &str| ListSpec {
            page: page.into(),
            ..spec("name", false, query, Value::Null)
        };
        // Connections: the port is exact, the owner and the state are substrings.
        let rows = |query: &str| list_rows(&spec("network", query), &connections(), &owners);
        assert_eq!(rows("port:80").len(), 1);
        assert_eq!(rows("port:8080").len(), 2);
        assert!(rows("port:8").is_empty());
        assert_eq!(rows("state:established process:server").len(), 1);
        assert_eq!(rows("proto:udp").len(), 1);
        assert_eq!(rows("direction:inbound").len(), 1);
        assert_eq!(rows("scope:private").len(), 1);
        assert_eq!(rows("service:https").len(), 1);
        assert_eq!(rows("https").len(), 1);
        assert_eq!(rows("outbound").len(), 1);
        assert_eq!(rows("pid>=20").len(), 1);
        assert_eq!(rows("pid>=20 browser").len(), 1);
        assert_eq!(rows("pid>=20 server").len(), 0);
        assert_eq!(rows("port>=8000 port<9000").len(), 2);
        // 50000 and 443: neither port of the row is in the range.
        assert_eq!(rows("port>=1024 port<2000").len(), 0);
        // An unknown key searches as text, as before.
        assert!(rows("nonsense:1").is_empty());
        // Services, startup items and containers.
        let services = vec![
            json!({"name":"Spooler","displayName":"Print Spooler","state":"running","startType":"auto","pid":7}),
            json!({"name":"Fax","displayName":"Fax","state":"stopped","startType":"manual","pid":0}),
        ];
        let found = |page: &str, source: &[Value], query: &str| {
            list_rows(&spec(page, query), source, &HashMap::new()).len()
        };
        assert_eq!(found("services", &services, "state:running"), 1);
        assert_eq!(found("services", &services, "start:manual pid:0"), 1);
        assert_eq!(found("services", &services, "start:auto fax"), 0);
        let startup = vec![
            json!({"id":"a|x","name":"X","entry":"x","publisher":"Contoso","command":"x.exe","enabled":true}),
            json!({"id":"b|y","name":"Y","entry":"y","publisher":"Fabrikam","command":"y.exe","enabled":false}),
        ];
        assert_eq!(found("startup", &startup, "status:off"), 1);
        assert_eq!(found("startup", &startup, "publisher:contoso status:on"), 1);
        assert_eq!(found("startup", &startup, "name:y"), 1);
        assert_eq!(found("startup", &startup, "-publisher:contoso"), 1);
        assert_eq!(found("services", &services, "-state:running"), 1);
        assert_eq!(found("services", &services, "state:running,stopped"), 2);
        let described = vec![
            json!({"name":"Spooler","displayName":"Print Spooler","description":"Loads files to memory for later printing","state":"running","startType":"auto","pid":7}),
        ];
        assert_eq!(found("services", &described, "desc:printing"), 1);
        assert_eq!(found("services", &described, "desc:\"later printing\""), 1);
        assert_eq!(found("services", &described, "-desc:printing"), 0);
        let located = vec![
            json!({"id":"a|x","name":"X","entry":"x","publisher":"","command":"x.exe","enabled":true,"location":"hkcuRun"}),
            json!({"id":"b|y","name":"Y","entry":"y","publisher":"","command":"y.exe","enabled":true,"location":"userFolder"}),
        ];
        assert_eq!(found("startup", &located, "location:hkcurun"), 1);
        assert_eq!(found("startup", &located, "location:hkcurun,userfolder"), 2);
        assert_eq!(found("startup", &located, "-location:userfolder"), 1);
        assert_eq!(rows("state:listen,established").len(), 3);
        assert_eq!(rows("-state:listen proto:tcp").len(), 2);
        let filtered = |choice: &str| {
            let spec = ListSpec {
                page: "network".into(),
                first: "name",
                query: String::new(),
                filters: vec![("state", choice.into())],
                sort: "localPort".into(),
                descending: false,
                marks: Value::Null,
                locale: goodgood_core::i18n::locale(),
                visibility: None,
                grouped: false,
                collapsed_groups: Vec::new(),
            };
            list_rows(
                &spec,
                &[
                    json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":1,"remoteAddress":"10.0.0.3","remotePort":2,"state":"synSent","pid":1,"direction":"outbound","scope":"private"}),
                    json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":2,"remoteAddress":"10.0.0.3","remotePort":2,"state":"finWait1","pid":1,"direction":"outbound","scope":"private"}),
                    json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":3,"remoteAddress":"10.0.0.3","remotePort":2,"state":"closeWait","pid":1,"direction":"outbound","scope":"private"}),
                    json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":4,"remoteAddress":"10.0.0.3","remotePort":2,"state":"timeWait","pid":1,"direction":"outbound","scope":"private"}),
                    json!({"protocol":"tcp","ipv6":false,"localAddress":"10.0.0.2","localPort":5,"remoteAddress":"10.0.0.3","remotePort":2,"state":"closed","pid":1,"direction":"outbound","scope":"private"}),
                ],
                &owners,
            )
            .len()
        };
        assert_eq!(filtered("syn"), 1);
        assert_eq!(filtered("closing"), 2);
        assert_eq!(filtered("timeWait"), 1);
        assert_eq!(filtered("closed"), 1);
        let direction = ListSpec {
            page: "network".into(),
            first: "name",
            query: String::new(),
            filters: vec![("direction", "inbound".into()), ("scope", "private".into())],
            sort: "localPort".into(),
            descending: false,
            marks: Value::Null,
            locale: goodgood_core::i18n::locale(),
            visibility: None,
            grouped: false,
            collapsed_groups: Vec::new(),
        };
        assert_eq!(list_rows(&direction, &connections(), &owners).len(), 1);
        assert_eq!(
            found("containers", &containers(), "image:postgres state:exited"),
            1
        );
        assert_eq!(
            found("containers", &containers(), "name:web state:exited"),
            0
        );
    }

    #[test]
    fn startup_location_filter_groups_sources_without_splitting_by_user() {
        let source = vec![
            json!({"id":"hkcuRun|OneDrive","name":"OneDrive","location":"hkcuRun"}),
            json!({"id":"hklmRun|Driver","name":"Driver","location":"hklmRun"}),
            json!({"id":"hklmRun32|Updater","name":"Updater","location":"hklmRun32"}),
            json!({"id":"userFolder|Note.lnk","name":"Note","location":"userFolder"}),
            json!({"id":"commonFolder|Kiosk.lnk","name":"Kiosk","location":"commonFolder"}),
            json!({"id":"package|Contoso!Start","name":"Contoso","location":"package"}),
            json!({"id":"userTask|\\Sync","name":"Sync","location":"userTask"}),
            json!({"id":"commonTask|\\AllLogon","name":"AllLogon","location":"commonTask"}),
            json!({"id":"systemTask|\\Agent","name":"Agent","location":"systemTask"}),
            json!({"id":"otherTask|\\Guest","name":"Guest","location":"otherTask"}),
        ];
        let shown = |choice: &str| {
            let mut list = spec("name", false, "", json!({}));
            list.page = "startup".into();
            list.filters = vec![("location", choice.into())];
            let mut names: Vec<_> = list_rows(&list, &source, &HashMap::new())
                .into_iter()
                .map(|row| row.title)
                .collect();
            names.sort();
            names
        };
        assert_eq!(shown("registry"), ["Driver", "OneDrive", "Updater"]);
        assert_eq!(shown("folder"), ["Kiosk", "Note"]);
        assert_eq!(shown("package"), ["Contoso"]);
        assert_eq!(shown("task"), ["Agent", "AllLogon", "Guest", "Sync"]);
    }

    #[test]
    fn service_kind_filter_shows_services_by_default_and_drivers_only_when_asked() {
        let source = vec![
            json!({"name":"Spooler","displayName":"Print Spooler","kind":"service","state":"running"}),
            json!({"name":"Legacy","displayName":"Legacy service","state":"running"}),
            json!({"name":"disk","displayName":"Disk Driver","kind":"kernelDriver","state":"running"}),
            json!({"name":"ntfs","displayName":"NTFS","kind":"fileSystemDriver","state":"running"}),
        ];
        let shown = |page: &str, filters: &[(&'static str, &str)]| {
            let mut list = spec("name", false, "", json!({}));
            list.page = page.into();
            list.filters = filters
                .iter()
                .map(|(column, choice)| (*column, (*choice).to_owned()))
                .collect();
            let mut names: Vec<_> = list_rows(&list, &source, &HashMap::new())
                .into_iter()
                .map(|row| row.title)
                .collect();
            names.sort();
            names
        };
        assert_eq!(
            shown("services", &[("kind", "services")]),
            ["Legacy service", "Print Spooler"]
        );
        assert_eq!(
            shown("services", &[("kind", "drivers")]),
            ["Disk Driver", "NTFS"]
        );
        assert!(service_is_driver(&source[2]) && service_is_driver(&source[3]));
        assert!(!service_is_driver(&source[0]) && !service_is_driver(&source[1]));
        assert!(!services_kind_wants_drivers(None));
        assert!(!services_kind_wants_drivers(Some("services")));
        assert!(services_kind_wants_drivers(Some("drivers")));
        assert!(services_kind_wants_drivers(Some("all")));
    }

    #[test]
    fn advanced_startup_locations_are_hidden_until_the_advanced_filter() {
        let source = vec![
            json!({"id":"hkcuRun|Run","name":"Run","location":"hkcuRun","advanced":false}),
            json!({"id":"hklmWinlogon|Shell","name":"Shell","location":"hklmWinlogon","advanced":true}),
            json!({"id":"ifeoDebugger|taskmgr.exe","name":"GoodGood","location":"ifeoDebugger","advanced":true}),
        ];
        let shown = |filters: &[(&'static str, &str)]| {
            let mut list = spec("name", false, "", json!({}));
            list.page = "startup".into();
            list.filters = filters
                .iter()
                .map(|(column, choice)| (*column, (*choice).to_owned()))
                .collect();
            let mut names: Vec<_> = list_rows(&list, &source, &HashMap::new())
                .into_iter()
                .map(|row| row.title)
                .collect();
            names.sort();
            names
        };
        assert_eq!(shown(&[]), ["Run"]);
        assert_eq!(shown(&[("location", "registry")]), ["Run"]);
        assert_eq!(shown(&[("location", "advanced")]), ["GoodGood", "Shell"]);
        assert!(startup_editable(&source[0]));
        assert!(!startup_editable(&source[1]));
        assert!(!startup_editable(&source[2]));
        assert!(!startup_editable(&json!({"blocked":"managed"})));
    }

    #[test]
    fn grouped_connections_collapse_by_program_and_keep_search_and_pins() {
        let owners = owners(&processes(), &connections());
        let source = connections();
        let mut grouped = spec("name", false, "", json!({}));
        grouped.grouped = true;
        let rows = list_rows(&grouped, &source, &owners);
        let headings: Vec<&Row> = rows.iter().filter(|row| row.section.is_some()).collect();
        assert_eq!(headings.len(), 2);
        let browser = headings
            .iter()
            .find(|row| row.key == "ng:proc:browser.exe")
            .unwrap();
        let server = headings
            .iter()
            .find(|row| row.key == "ng:proc:server.exe")
            .unwrap();
        assert_eq!(browser.title, "Browser");
        assert_eq!(server.title, "server.exe");
        assert_eq!(browser.raw["entryCount"], "1");
        assert_eq!(server.raw["entryCount"], "3");
        assert_eq!(
            server.detail,
            crate::frontend::tr!("connections.groupSummary", listen = 1, established = 1)
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row.section.is_none() && row.nested)
                .count(),
            4
        );
        // Folding a group hides its connections but keeps its summary line.
        grouped.collapsed_groups = vec!["proc:server.exe".into()];
        let rows = list_rows(&grouped, &source, &owners);
        let server = rows
            .iter()
            .find(|row| row.key == "ng:proc:server.exe")
            .unwrap();
        assert!(!server.expanded);
        assert_eq!(server.raw["entryCount"], "3");
        assert!(
            !rows
                .iter()
                .any(|row| row.section.is_none() && row.raw["pid"] == 10)
        );
        assert!(
            rows.iter()
                .any(|row| row.section.is_none() && row.raw["pid"] == 20)
        );
        // Searching opens every group and narrows each summary.
        let mut searched = grouped.clone();
        searched.query = "state:established".into();
        let rows = list_rows(&searched, &source, &owners);
        let server = rows
            .iter()
            .find(|row| row.key == "ng:proc:server.exe")
            .unwrap();
        assert!(server.expanded);
        assert_eq!(server.raw["entryCount"], "1");
        assert_eq!(
            rows.iter()
                .filter(|row| row.section.is_none() && row.raw["pid"] == 10)
                .count(),
            1
        );
        // A pinned connection stays pinned, leads its group, and brings its
        // group first.
        let mut pinned = spec("name", false, "", json!({}));
        pinned.grouped = true;
        pinned.marks = json!({"tcp|server.exe|local|8080": {"pinned": true}});
        let rows = list_rows(&pinned, &source, &owners);
        let first_heading = rows.iter().find(|row| row.section.is_some()).unwrap();
        assert_eq!(first_heading.key, "ng:proc:server.exe");
        let first_child = rows.iter().find(|row| row.section.is_none()).unwrap();
        assert!(first_child.pinned);
        assert_eq!(first_child.raw["localPort"], 8080);
    }

    #[test]
    fn grouped_connections_keep_unowned_and_exited_groups() {
        let source = vec![
            json!({"protocol":"tcp","ipv6":false,"localAddress":"0.0.0.0","localPort":80,"state":"listen","pid":0,"direction":"listen"}),
            json!({"protocol":"tcp","ipv6":false,"localAddress":"0.0.0.0","localPort":81,"state":"listen","pid":99,"direction":"listen"}),
        ];
        let mut grouped = spec("name", false, "", json!({}));
        grouped.grouped = true;
        let rows = list_rows(&grouped, &source, &HashMap::new());
        let keys: Vec<&str> = rows
            .iter()
            .filter(|row| row.section.is_some())
            .map(|row| row.key.as_str())
            .collect();
        assert!(keys.contains(&"ng:unowned"));
        assert!(keys.contains(&"ng:exited"));
    }

    #[test]
    fn grouped_containers_collapse_by_compose_project() {
        let source = vec![
            json!({"fullId":"aaa111","id":"aaa","name":"web","image":"nginx","state":"running","project":"shop"}),
            json!({"fullId":"bbb222","id":"bbb","name":"db","image":"postgres","state":"exited","project":"shop"}),
            json!({"fullId":"ccc333","id":"ccc","name":"cache","image":"redis","state":"running"}),
        ];
        let mut grouped = container_spec("name", false, "");
        grouped.grouped = true;
        let rows = list_rows(&grouped, &source, &HashMap::new());
        let headings: Vec<&Row> = rows.iter().filter(|row| row.section.is_some()).collect();
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].key, "cg:project:shop");
        assert_eq!(headings[0].raw["entryCount"], "2");
        assert_eq!(
            headings[0].detail,
            crate::frontend::tr!("containers.groupSummary", running = 1, total = 2)
        );
        assert_eq!(headings[1].key, "cg:standalone");
        assert_eq!(headings[1].raw["entryCount"], "1");
        grouped.collapsed_groups = vec!["project:shop".into()];
        let rows = list_rows(&grouped, &source, &HashMap::new());
        let shop = rows
            .iter()
            .find(|row| row.key == "cg:project:shop")
            .unwrap();
        assert!(!shop.expanded);
        assert!(
            !rows
                .iter()
                .any(|row| row.section.is_none() && row.raw["fullId"] == "aaa111")
        );
        assert!(
            rows.iter()
                .any(|row| row.section.is_none() && row.raw["fullId"] == "ccc333")
        );
        let mut searched = grouped.clone();
        searched.query = "web".into();
        let rows = list_rows(&searched, &source, &HashMap::new());
        let shop = rows
            .iter()
            .find(|row| row.key == "cg:project:shop")
            .unwrap();
        assert!(shop.expanded);
        assert_eq!(shop.raw["entryCount"], "1");
        assert!(!rows.iter().any(|row| row.key == "cg:standalone"));
    }

    #[test]
    fn new_connection_keys_ignore_the_first_read_and_report_added_keys() {
        let first: HashSet<String> = ["a", "b"].iter().map(|s| (*s).to_owned()).collect();
        assert!(new_connection_keys(None, &first).is_empty());
        let second: HashSet<String> = ["b", "c"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(
            new_connection_keys(Some(&first), &second),
            vec!["c".to_owned()]
        );
        assert!(new_connection_keys(Some(&second), &second).is_empty());
    }
}
