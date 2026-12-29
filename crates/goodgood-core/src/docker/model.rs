//! What the Docker Engine API answers, as plain values, and the arithmetic
//! the `docker stats` command does on them.
//!
//! Everything here is pure and reads each field on its own: a field that is
//! missing, of another type, or new to a later engine leaves that value empty
//! and nothing else. Names and images are only carried to the screen; nothing
//! here logs them.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

/// The longest name or image shown; the rest is cut.
const MAX_TEXT: usize = 256;
/// The longest identifier put in a request path.
const MAX_ID: usize = 128;

/// An API version, `major.minor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ApiVersion(pub u16, pub u16);

impl ApiVersion {
    pub fn parse(text: &str) -> Option<Self> {
        let (major, minor) = text.trim().split_once('.')?;
        Some(Self(major.parse().ok()?, minor.parse().ok()?))
    }
}

impl std::fmt::Display for ApiVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

/// The newest API this client speaks; a newer engine is asked for this one.
pub const CLIENT_MAX_API: ApiVersion = ApiVersion(1, 52);
/// The oldest API this client reads.
pub const CLIENT_MIN_API: ApiVersion = ApiVersion(1, 24);

/// The engine's description from `/version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineVersion {
    pub api: ApiVersion,
    /// The oldest API the engine still answers; engines of 2024 on refuse
    /// anything below 1.44.
    pub min_api: Option<ApiVersion>,
    pub version: String,
    /// `windows` or `linux`.
    pub os: String,
}

pub fn parse_version(body: &[u8]) -> Option<EngineVersion> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let api = ApiVersion::parse(value.get("ApiVersion")?.as_str()?)?;
    let min_api = value
        .get("MinAPIVersion")
        .and_then(Value::as_str)
        .and_then(ApiVersion::parse);
    Some(EngineVersion {
        api,
        min_api,
        version: clean(
            value.get("Version").and_then(Value::as_str).unwrap_or(""),
            64,
        ),
        os: value
            .get("Os")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
            .chars()
            .take(16)
            .collect(),
    })
}

/// Why no API version fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// The engine answers nothing as old as this client's newest.
    EngineTooNew,
    /// The engine answers nothing as new as this client's oldest.
    EngineTooOld,
}

/// The version to speak: the newest both sides know.
pub fn negotiate(engine: &EngineVersion) -> Result<ApiVersion, Unsupported> {
    if engine.min_api.is_some_and(|min| min > CLIENT_MAX_API) {
        return Err(Unsupported::EngineTooNew);
    }
    if engine.api < CLIENT_MIN_API {
        return Err(Unsupported::EngineTooOld);
    }
    Ok(engine.api.min(CLIENT_MAX_API))
}

/// Control characters replaced, length cut: what a name from the engine may
/// look like on screen.
fn clean(text: &str, limit: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(limit)
        .collect()
}

/// One port mapping of a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortMapping {
    pub private_port: u16,
    pub public_port: Option<u16>,
    pub ip: Option<String>,
    pub kind: String,
}

/// One mounted volume or path of a container. Paths are for the screen only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MountInfo {
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub read_only: bool,
}

/// One network a container is attached to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkInfo {
    pub name: String,
    pub ip_address: Option<String>,
    pub gateway: Option<String>,
}

/// One recent reading of a container's CPU and memory for the mini curve.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub cpu: Option<f64>,
    pub mem: Option<u64>,
}

/// A container as `/containers/json` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListEntry {
    /// The full identifier, as the API takes it.
    pub full_id: String,
    /// The first 12 characters, as `docker ps` shows them.
    pub id: String,
    pub name: String,
    pub image: String,
    /// One of `created`, `running`, `paused`, `restarting`, `removing`,
    /// `exited`, `dead`, or `unknown`.
    pub state: String,
    /// The engine's own words (`Up 5 minutes`), for a tooltip only.
    pub status_text: String,
    /// Unix seconds.
    pub created: i64,
    /// The Docker Compose project from `com.docker.compose.project`, if any.
    pub project: Option<String>,
    pub ports: Vec<PortMapping>,
    pub mounts: Vec<MountInfo>,
    pub networks: Vec<NetworkInfo>,
}

impl ListEntry {
    pub fn running(&self) -> bool {
        self.state == "running"
    }
}

/// An identifier fit for a request path: only letters and digits.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn state_name(state: &str) -> &'static str {
    match state {
        "created" => "created",
        "running" => "running",
        "paused" => "paused",
        "restarting" => "restarting",
        "removing" => "removing",
        "exited" => "exited",
        "dead" => "dead",
        _ => "unknown",
    }
}

/// The container list: at most `max` entries, and how many the engine
/// listed. An entry without a usable identifier is skipped.
pub fn parse_list(body: &[u8], max: usize) -> Option<(Vec<ListEntry>, usize)> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let items = value.as_array()?;
    let mut entries = Vec::new();
    let mut total = 0;
    for item in items {
        let Some(full_id) = item
            .get("Id")
            .and_then(Value::as_str)
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        total += 1;
        if entries.len() >= max {
            continue;
        }
        let id: String = full_id.chars().take(12).collect();
        // The primary name has one leading slash; a name with a second is a
        // link to another container's alias.
        let name = item
            .get("Names")
            .and_then(Value::as_array)
            .and_then(|names| {
                let names = names.iter().filter_map(Value::as_str);
                let all: Vec<&str> = names.collect();
                all.iter()
                    .find(|name| name.trim_start_matches('/').find('/').is_none())
                    .or_else(|| all.first())
                    .map(|name| name.trim_start_matches('/').to_owned())
            })
            .filter(|name| !name.is_empty())
            .map(|name| clean(&name, MAX_TEXT))
            .unwrap_or_else(|| id.clone());
        let project = item
            .get("Labels")
            .and_then(Value::as_object)
            .and_then(|labels| labels.get("com.docker.compose.project"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|project| !project.is_empty())
            .map(|project| clean(project, 128));
        let mut ports = Vec::new();
        if let Some(items) = item.get("Ports").and_then(Value::as_array) {
            for port in items.iter().take(32) {
                let Some(private_port) = port
                    .get("PrivatePort")
                    .and_then(Value::as_u64)
                    .and_then(|port| u16::try_from(port).ok())
                else {
                    continue;
                };
                let public_port = port
                    .get("PublicPort")
                    .and_then(Value::as_u64)
                    .and_then(|port| u16::try_from(port).ok());
                let ip = port
                    .get("Ip")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|ip| !ip.is_empty())
                    .map(|ip| clean(ip, 64));
                let kind = port
                    .get("Type")
                    .and_then(Value::as_str)
                    .unwrap_or("tcp")
                    .trim()
                    .to_ascii_lowercase();
                let kind = if kind.is_empty() {
                    "tcp".to_owned()
                } else {
                    clean(&kind, 8)
                };
                ports.push(PortMapping {
                    private_port,
                    public_port,
                    ip,
                    kind,
                });
            }
        }
        let mut mounts = Vec::new();
        if let Some(items) = item.get("Mounts").and_then(Value::as_array) {
            for mount in items.iter().take(32) {
                let destination = clean(
                    mount
                        .get("Destination")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    MAX_TEXT,
                );
                if destination.is_empty() {
                    continue;
                }
                let kind = clean(mount.get("Type").and_then(Value::as_str).unwrap_or(""), 24);
                let source = clean(
                    mount
                        .get("Source")
                        .or_else(|| mount.get("Name"))
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    MAX_TEXT,
                );
                let read_only = mount.get("RW").and_then(Value::as_bool) == Some(false)
                    || mount
                        .get("Mode")
                        .and_then(Value::as_str)
                        .is_some_and(|mode| mode.split(',').any(|part| part.trim() == "ro"));
                mounts.push(MountInfo {
                    kind,
                    source,
                    destination,
                    read_only,
                });
            }
        }
        let mut networks = Vec::new();
        if let Some(settings) = item.get("NetworkSettings") {
            if let Some(entries) = settings.get("Networks").and_then(Value::as_object) {
                for (name, network) in entries.iter().take(16) {
                    let name = clean(name.trim(), 128);
                    if name.is_empty() {
                        continue;
                    }
                    let field = |key: &str| {
                        network
                            .get(key)
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(|value| clean(value, 64))
                    };
                    networks.push(NetworkInfo {
                        name,
                        ip_address: field("IPAddress"),
                        gateway: field("Gateway"),
                    });
                }
            }
        }
        entries.push(ListEntry {
            full_id: full_id.to_owned(),
            id,
            name,
            image: clean(
                item.get("Image").and_then(Value::as_str).unwrap_or(""),
                MAX_TEXT,
            ),
            state: state_name(item.get("State").and_then(Value::as_str).unwrap_or("")).into(),
            status_text: clean(
                item.get("Status").and_then(Value::as_str).unwrap_or(""),
                MAX_TEXT,
            ),
            created: item.get("Created").and_then(Value::as_i64).unwrap_or(0),
            project,
            ports,
            mounts,
            networks,
        });
    }
    Some((entries, total))
}

/// The restart policy name from `/containers/{id}/json` (`no`, `always`,
/// `on-failure`, `unless-stopped`, or what a later engine calls it).
pub fn parse_restart_policy(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let policy = &value["HostConfig"]["RestartPolicy"];
    let name = policy.get("Name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    Some(clean(name, 32))
}

/// One reading of a container's counters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatsSample {
    /// When the engine took it, nanoseconds since the Unix epoch (`read`).
    pub read_nanos: Option<i128>,
    /// Total CPU time the container used: nanoseconds on Linux, 100 ns
    /// units on Windows.
    pub cpu_total: Option<u64>,
    /// The host's total CPU time (Linux).
    pub cpu_system: Option<u64>,
    /// CPUs in the container's view (Linux) or processors (Windows).
    pub cpus: Option<u64>,
    /// Memory in use without the page cache (Linux) or the private working
    /// set (Windows).
    pub mem_usage: Option<u64>,
    pub mem_limit: Option<u64>,
    pub net_rx: Option<u64>,
    pub net_tx: Option<u64>,
    pub blk_read: Option<u64>,
    pub blk_write: Option<u64>,
    pub pids: Option<u64>,
}

fn number(value: &Value, path: &[&str]) -> Option<u64> {
    let mut at = value;
    for key in path {
        at = at.get(key)?;
    }
    at.as_u64()
}

/// A reading from `/containers/{id}/stats?stream=false&one-shot=true`.
/// `windows` tells which engine's counters to read.
pub fn parse_stats(body: &[u8], windows: bool) -> Option<StatsSample> {
    let value: Value = serde_json::from_slice(body).ok()?;
    if !value.is_object() {
        return None;
    }
    let read_nanos = value
        .get("read")
        .and_then(Value::as_str)
        .and_then(parse_time);
    let cpu_total = number(&value, &["cpu_stats", "cpu_usage", "total_usage"]);
    let (cpu_system, cpus) = if windows {
        (None, number(&value, &["num_procs"]))
    } else {
        (
            number(&value, &["cpu_stats", "system_cpu_usage"]),
            number(&value, &["cpu_stats", "online_cpus"])
                .filter(|cpus| *cpus > 0)
                .or_else(|| {
                    value["cpu_stats"]["cpu_usage"]["percpu_usage"]
                        .as_array()
                        .map(|cpus| cpus.len() as u64)
                        .filter(|cpus| *cpus > 0)
                }),
        )
    };
    let memory = &value["memory_stats"];
    let (mem_usage, mem_limit) = if windows {
        (number(memory, &["privateworkingset"]), None)
    } else {
        let usage = number(memory, &["usage"]);
        // The page cache is left out, as `docker stats` leaves it out:
        // cgroup v1 reports it as total_inactive_file, v2 as inactive_file.
        let cache = number(memory, &["stats", "total_inactive_file"])
            .filter(|cache| usage.is_some_and(|usage| *cache < usage))
            .or_else(|| {
                number(memory, &["stats", "inactive_file"])
                    .filter(|cache| usage.is_some_and(|usage| *cache < usage))
            });
        (
            usage.map(|usage| usage - cache.unwrap_or(0)),
            number(memory, &["limit"]).filter(|limit| *limit > 0),
        )
    };
    let (net_rx, net_tx) = match value.get("networks").and_then(Value::as_object) {
        Some(networks) if !networks.is_empty() => {
            let sum = |key: &str| {
                networks
                    .values()
                    .map(|network| number(network, &[key]).unwrap_or(0))
                    .fold(0u64, u64::saturating_add)
            };
            (Some(sum("rx_bytes")), Some(sum("tx_bytes")))
        }
        _ => (None, None),
    };
    let (blk_read, blk_write) = if windows {
        (
            number(&value, &["storage_stats", "read_size_bytes"]),
            number(&value, &["storage_stats", "write_size_bytes"]),
        )
    } else {
        match value["blkio_stats"]["io_service_bytes_recursive"].as_array() {
            Some(entries) => {
                let (mut read, mut write) = (0u64, 0u64);
                for entry in entries {
                    let bytes = number(entry, &["value"]).unwrap_or(0);
                    match entry["op"].as_str().map(str::to_ascii_lowercase).as_deref() {
                        Some("read") => read = read.saturating_add(bytes),
                        Some("write") => write = write.saturating_add(bytes),
                        _ => {}
                    }
                }
                (Some(read), Some(write))
            }
            None => (None, None),
        }
    };
    Some(StatsSample {
        read_nanos,
        cpu_total,
        cpu_system,
        cpus,
        mem_usage,
        mem_limit,
        net_rx,
        net_tx,
        blk_read,
        blk_write,
        pids: number(&value, &["pids_stats", "current"]),
    })
}

/// How long the readings are apart: the engine's own timestamps when both
/// have one, else the clock of this program.
pub fn interval(previous: &StatsSample, current: &StatsSample, wall: Duration) -> Duration {
    if let (Some(then), Some(now)) = (previous.read_nanos, current.read_nanos)
        && now > then
        && let Ok(nanos) = u64::try_from(now - then)
    {
        return Duration::from_nanos(nanos);
    }
    wall
}

/// CPU use as a percentage of one CPU, the way the Docker command works it
/// out. On Linux: the container's CPU time over the host's, times the number
/// of CPUs. On Windows: the 100 ns intervals used over those that passed on
/// every processor. Empty when a counter is missing or went back (the
/// container restarted).
pub fn cpu_percent(
    previous: &StatsSample,
    current: &StatsSample,
    windows: bool,
    wall: Duration,
) -> Option<f64> {
    let used = current.cpu_total?.checked_sub(previous.cpu_total?)? as f64;
    if windows {
        let intervals = interval(previous, current, wall).as_nanos() as f64 / 100.0;
        let possible = intervals * current.cpus.filter(|cpus| *cpus > 0)? as f64;
        return (possible > 0.0).then(|| used / possible * 100.0);
    }
    let system = current.cpu_system?.checked_sub(previous.cpu_system?)? as f64;
    let cpus = current.cpus? as f64;
    (system > 0.0).then(|| used / system * cpus * 100.0)
}

/// Bytes per second between two counters; empty when the counter went back
/// or no time passed.
pub fn rate(previous: Option<u64>, current: Option<u64>, over: Duration) -> Option<u64> {
    let seconds = over.as_secs_f64();
    if seconds < 0.001 {
        return None;
    }
    let bytes = current?.checked_sub(previous?)?;
    Some((bytes as f64 / seconds).round() as u64)
}

/// An RFC 3339 time (`2024-01-02T03:04:05.123456789Z`) as nanoseconds since
/// the Unix epoch.
pub fn parse_time(text: &str) -> Option<i128> {
    let text = text.trim();
    let (date, rest) = text.split_once(['T', 't'])?;
    let mut date = date.split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month: i64 = date.next()?.parse().ok()?;
    let day: i64 = date.next()?.parse().ok()?;
    if date.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The zone follows the time: Z, or +hh:mm / -hh:mm.
    let zone_at = rest.find(['Z', 'z', '+', '-']);
    let (clock, zone) = match zone_at {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let offset_seconds: i64 = match zone {
        "" | "Z" | "z" => 0,
        zone => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (hours, minutes) = zone[1..].split_once(':')?;
            sign * (hours.parse::<i64>().ok()? * 3600 + minutes.parse::<i64>().ok()? * 60)
        }
    };
    let (whole, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut parts = whole.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    if !fraction.bytes().all(|b| b.is_ascii_digit()) || fraction.len() > 9 {
        return None;
    }
    let nanos: i64 = if fraction.is_empty() {
        0
    } else {
        format!("{fraction:0<9}").parse().ok()?
    };
    // Days since 1970-01-01 (the civil-from-days algorithm, inverted).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds;
    Some(seconds as i128 * 1_000_000_000 + nanos as i128)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bytes(value: Value) -> Vec<u8> {
        serde_json::to_vec(&value).unwrap()
    }

    #[test]
    fn versions_read_and_negotiate() {
        assert_eq!(ApiVersion::parse("1.52"), Some(ApiVersion(1, 52)));
        assert_eq!(ApiVersion::parse(" 1.9 "), Some(ApiVersion(1, 9)));
        assert!(ApiVersion::parse("1").is_none() && ApiVersion::parse("x.y").is_none());
        assert!(ApiVersion(1, 9) < ApiVersion(1, 10));
        assert_eq!(ApiVersion(1, 44).to_string(), "1.44");

        let engine = |api: &str, min: Option<&str>| EngineVersion {
            api: ApiVersion::parse(api).unwrap(),
            min_api: min.and_then(ApiVersion::parse),
            version: String::new(),
            os: "linux".into(),
        };
        // The newest both know; an engine newer than the client is asked for
        // the client's newest.
        assert_eq!(
            negotiate(&engine("1.47", Some("1.24"))),
            Ok(ApiVersion(1, 47))
        );
        assert_eq!(negotiate(&engine("1.60", Some("1.44"))), Ok(CLIENT_MAX_API));
        // The oldest the engine answers is above anything this client speaks.
        assert_eq!(
            negotiate(&engine("1.99", Some("1.99"))),
            Err(Unsupported::EngineTooNew)
        );
        assert_eq!(
            negotiate(&engine("1.20", None)),
            Err(Unsupported::EngineTooOld)
        );
        // An engine that names no minimum is taken at its word.
        assert_eq!(negotiate(&engine("1.40", None)), Ok(ApiVersion(1, 40)));
    }

    #[test]
    fn the_version_document_reads_with_unknown_fields_and_wrong_types() {
        let document = bytes(json!({
            "Version": "29.1.3", "ApiVersion": "1.52", "MinAPIVersion": "1.44",
            "Os": "Linux", "Components": [{"Name": "x"}], "Future": {"a": 1}
        }));
        let engine = parse_version(&document).unwrap();
        assert_eq!(engine.api, ApiVersion(1, 52));
        assert_eq!(engine.min_api, Some(ApiVersion(1, 44)));
        assert_eq!(
            (engine.version.as_str(), engine.os.as_str()),
            ("29.1.3", "linux")
        );
        let sparse = parse_version(&bytes(
            json!({"ApiVersion": "1.41", "Version": 5, "MinAPIVersion": 7}),
        ))
        .unwrap();
        assert_eq!((sparse.min_api, sparse.version.as_str()), (None, ""));
        for bad in [
            json!({}),
            json!([]),
            json!({"ApiVersion": 1.5}),
            json!({"ApiVersion": "x"}),
        ] {
            assert!(parse_version(&bytes(bad)).is_none());
        }
        assert!(parse_version(b"not json").is_none());
    }

    #[test]
    fn the_list_reads_what_it_can() {
        let list = bytes(json!([
            {"Id": "0123456789abcdef0123456789abcdef", "Names": ["/web", "/db/alias"],
             "Image": "example/image:1", "State": "running", "Status": "Up 5 minutes",
             "Created": 1700000000, "Ports": [{"PrivatePort": 80}], "Labels": {"x": "y"}},
            // Names missing: the short identifier stands in. State of a later engine.
            {"Id": "ffffffffffffffffffffffff", "State": "hibernating", "Image": 7},
            // A link alias listed first is not the name.
            {"Id": "aaaaaaaaaaaaaaaaaaaa", "Names": ["/db/alias", "/primary"], "State": "exited"},
            // No usable identifier: skipped. One that would add to a path: skipped.
            {"Names": ["/x"]},
            {"Id": "../../etc"},
            {"Id": ""},
            "not an object",
            {"Id": "bbbbbbbbbbbbbbbbbbbb", "Names": ["/tab\tname"], "Created": "yesterday"}
        ]));
        let (entries, total) = parse_list(&list, 100).unwrap();
        assert_eq!(total, 4);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].name, "web");
        assert_eq!(entries[0].id, "0123456789ab");
        assert_eq!(entries[0].full_id.len(), 32);
        assert!(entries[0].running() && entries[0].state == "running");
        assert_eq!(entries[0].created, 1_700_000_000);
        assert_eq!(entries[1].name, "ffffffffffff");
        assert_eq!(
            (entries[1].state.as_str(), entries[1].image.as_str()),
            ("unknown", "")
        );
        assert_eq!(entries[2].name, "primary");
        assert_eq!(entries[3].name, "tab name");
        assert_eq!(entries[3].created, 0);
        // A cap keeps the first rows and still counts the rest.
        let (capped, total) = parse_list(&list, 2).unwrap();
        assert_eq!((capped.len(), total), (2, 4));
        // Not a list at all.
        assert!(parse_list(b"{}", 10).is_none());
        assert!(parse_list(b"", 10).is_none());
        assert_eq!(parse_list(b"[]", 10).unwrap().1, 0);
    }

    #[test]
    fn list_reads_compose_project_ports_mounts_and_networks() {
        let list = bytes(json!([{
            "Id": "0123456789abcdef0123456789abcdef",
            "Names": ["/web"],
            "Image": "nginx",
            "State": "running",
            "Labels": {"com.docker.compose.project": "shop"},
            "Ports": [
                {"IP": "0.0.0.0", "PrivatePort": 80, "PublicPort": 8080, "Type": "tcp"},
                {"PrivatePort": 443, "Type": "udp"}
            ],
            "Mounts": [
                {"Type": "bind", "Source": "/host/data", "Destination": "/data", "RW": false},
                {"Type": "volume", "Name": "vol", "Destination": "/var/lib", "RW": true}
            ],
            "NetworkSettings": {"Networks": {"shop_default": {
                "IPAddress": "172.18.0.2", "Gateway": "172.18.0.1"
            }}}
        }]));
        let (entries, _) = parse_list(&list, 10).unwrap();
        let entry = &entries[0];
        assert_eq!(entry.project.as_deref(), Some("shop"));
        assert_eq!(entry.ports.len(), 2);
        assert_eq!(
            (
                entry.ports[0].private_port,
                entry.ports[0].public_port,
                entry.ports[0].kind.as_str()
            ),
            (80, Some(8080), "tcp")
        );
        assert_eq!(
            (entry.ports[1].public_port, entry.ports[1].kind.as_str()),
            (None, "udp")
        );
        assert_eq!(entry.mounts.len(), 2);
        assert!(entry.mounts[0].read_only && entry.mounts[0].kind == "bind");
        assert_eq!(entry.mounts[1].source, "vol");
        assert!(!entry.mounts[1].read_only);
        assert_eq!(entry.networks[0].name, "shop_default");
        assert_eq!(entry.networks[0].ip_address.as_deref(), Some("172.18.0.2"));
        assert_eq!(entry.networks[0].gateway.as_deref(), Some("172.18.0.1"));
        // An inspection's restart policy.
        assert_eq!(
            parse_restart_policy(&bytes(json!({
                "HostConfig": {"RestartPolicy": {"Name": "unless-stopped"}}
            }))),
            Some("unless-stopped".into())
        );
        assert_eq!(
            parse_restart_policy(&bytes(
                json!({"HostConfig": {"RestartPolicy": {"Name": ""}}})
            )),
            None
        );
        assert_eq!(parse_restart_policy(b"{}"), None);
        assert_eq!(parse_restart_policy(b"not json"), None);
    }

    #[test]
    fn long_text_is_cut() {
        let long = "x".repeat(10_000);
        let list = bytes(json!([{"Id": "abc", "Names": [format!("/{long}")], "Image": long}]));
        let (entries, _) = parse_list(&list, 10).unwrap();
        assert_eq!(entries[0].name.len(), MAX_TEXT);
        assert_eq!(entries[0].image.len(), MAX_TEXT);
    }

    /// A made-up cgroup v1 reading (invented numbers, no real container).
    fn v1(total: u64, system: u64, usage: u64, cache: u64) -> Vec<u8> {
        bytes(json!({
            "read": "2024-05-06T07:08:09.5Z",
            "cpu_stats": {"cpu_usage": {"total_usage": total, "percpu_usage": [1, 2, 3, 4]},
                          "system_cpu_usage": system},
            "memory_stats": {"usage": usage, "limit": 2048, "stats": {"total_inactive_file": cache, "cache": 9999}},
            "networks": {"eth0": {"rx_bytes": 100, "tx_bytes": 50}, "eth1": {"rx_bytes": 10, "tx_bytes": 5}},
            "blkio_stats": {"io_service_bytes_recursive": [
                {"major": 8, "minor": 0, "op": "Read", "value": 1000},
                {"major": 8, "minor": 0, "op": "Write", "value": 400},
                {"major": 8, "minor": 0, "op": "Sync", "value": 1400},
                {"major": 8, "minor": 16, "op": "read", "value": 24}]},
            "pids_stats": {"current": 7}
        }))
    }

    #[test]
    fn cgroup_v1_readings_become_a_sample() {
        let sample = parse_stats(&v1(1000, 5000, 900, 300), false).unwrap();
        // Memory leaves the cache out, with the v1 counter.
        assert_eq!(
            (sample.mem_usage, sample.mem_limit),
            (Some(600), Some(2048))
        );
        assert_eq!((sample.net_rx, sample.net_tx), (Some(110), Some(55)));
        assert_eq!((sample.blk_read, sample.blk_write), (Some(1024), Some(400)));
        assert_eq!(sample.pids, Some(7));
        // The CPU count falls back to the per-CPU list.
        assert_eq!(sample.cpus, Some(4));
        assert_eq!(
            (sample.cpu_total, sample.cpu_system),
            (Some(1000), Some(5000))
        );
        assert!(sample.read_nanos.is_some());
        // A cache counter that is not below the usage is not subtracted.
        let odd = parse_stats(&v1(1, 1, 100, 100), false).unwrap();
        assert_eq!(odd.mem_usage, Some(100));
    }

    #[test]
    fn cgroup_v2_readings_use_the_inactive_file_counter() {
        let reading = bytes(json!({
            "cpu_stats": {"cpu_usage": {"total_usage": 10}, "system_cpu_usage": 100, "online_cpus": 8},
            "memory_stats": {"usage": 1000, "limit": 4096, "stats": {"inactive_file": 400, "anon": 1}},
            "blkio_stats": {"io_service_bytes_recursive": null},
            "networks": {}
        }));
        let sample = parse_stats(&reading, false).unwrap();
        assert_eq!(sample.mem_usage, Some(600));
        assert_eq!(sample.cpus, Some(8));
        // No networks, no block counters: empty, not zero.
        assert_eq!((sample.net_rx, sample.blk_read), (None, None));
        assert_eq!(sample.pids, None);
    }

    #[test]
    fn windows_readings_use_their_own_counters() {
        let reading = bytes(json!({
            "read": "2024-05-06T07:08:10Z",
            "num_procs": 4,
            "cpu_stats": {"cpu_usage": {"total_usage": 5_000_000}},
            "memory_stats": {"privateworkingset": 123456, "usage": 1},
            "storage_stats": {"read_size_bytes": 11, "write_size_bytes": 22},
            "networks": {"x": {"rx_bytes": 1, "tx_bytes": 2}}
        }));
        let sample = parse_stats(&reading, true).unwrap();
        assert_eq!((sample.mem_usage, sample.mem_limit), (Some(123_456), None));
        assert_eq!((sample.blk_read, sample.blk_write), (Some(11), Some(22)));
        assert_eq!((sample.cpus, sample.cpu_system), (Some(4), None));
    }

    #[test]
    fn a_reading_with_wrong_types_loses_only_those_fields() {
        let reading = bytes(json!({
            "cpu_stats": {"cpu_usage": {"total_usage": "many"}, "online_cpus": 2},
            "memory_stats": {"usage": 10, "limit": -1},
            "networks": {"eth0": {"rx_bytes": "x", "tx_bytes": 4}},
            "pids_stats": []
        }));
        let sample = parse_stats(&reading, false).unwrap();
        assert_eq!(sample.cpu_total, None);
        assert_eq!((sample.mem_usage, sample.mem_limit), (Some(10), None));
        assert_eq!((sample.net_rx, sample.net_tx), (Some(0), Some(4)));
        assert_eq!(sample.pids, None);
        assert!(parse_stats(b"[]", false).is_none());
        assert!(parse_stats(b"", false).is_none());
        assert_eq!(parse_stats(b"{}", false), Some(StatsSample::default()));
    }

    #[test]
    fn cpu_percent_follows_the_docker_formula() {
        let one = parse_stats(&v1(1_000_000, 100_000_000, 0, 0), false).unwrap();
        let two = parse_stats(&v1(3_000_000, 140_000_000, 0, 0), false).unwrap();
        // 2 ms of container time over 40 ms of host time on 4 CPUs: 20 %.
        let percent = cpu_percent(&one, &two, false, Duration::from_secs(3)).unwrap();
        assert!((percent - 20.0).abs() < 1e-9, "{percent}");
        // The host's counter did not move: no figure rather than infinity.
        assert_eq!(cpu_percent(&one, &one, false, Duration::from_secs(3)), None);
        // A counter that went back (the container restarted): none.
        assert_eq!(cpu_percent(&two, &one, false, Duration::from_secs(3)), None);
        // A missing counter: none.
        let bare = StatsSample::default();
        assert_eq!(
            cpu_percent(&bare, &two, false, Duration::from_secs(3)),
            None
        );
    }

    #[test]
    fn windows_cpu_percent_uses_the_intervals_that_passed() {
        let sample = |read: &str, total: u64| StatsSample {
            read_nanos: parse_time(read),
            cpu_total: Some(total),
            cpus: Some(2),
            ..Default::default()
        };
        let one = sample("2024-05-06T07:08:00Z", 0);
        // 2 s on 2 processors is 40 000 000 intervals of 100 ns; 4 000 000 used.
        let two = sample("2024-05-06T07:08:02Z", 4_000_000);
        let percent = cpu_percent(&one, &two, true, Duration::from_secs(99)).unwrap();
        assert!((percent - 10.0).abs() < 1e-9, "{percent}");
        // Without the engine's clock the wall time between readings stands in.
        let blind = |total| StatsSample {
            cpu_total: Some(total),
            cpus: Some(2),
            ..Default::default()
        };
        let percent =
            cpu_percent(&blind(0), &blind(4_000_000), true, Duration::from_secs(2)).unwrap();
        assert!((percent - 10.0).abs() < 1e-9, "{percent}");
    }

    #[test]
    fn rates_need_a_forward_counter_and_time() {
        assert_eq!(
            rate(Some(100), Some(400), Duration::from_secs(3)),
            Some(100)
        );
        assert_eq!(rate(Some(100), Some(101), Duration::from_secs(2)), Some(1)); // rounds .5 up
        assert_eq!(rate(Some(400), Some(100), Duration::from_secs(3)), None);
        assert_eq!(rate(None, Some(1), Duration::from_secs(3)), None);
        assert_eq!(rate(Some(1), None, Duration::from_secs(3)), None);
        assert_eq!(rate(Some(1), Some(2), Duration::ZERO), None);
    }

    #[test]
    fn the_interval_prefers_the_engine_clock() {
        let at = |read: &str| StatsSample {
            read_nanos: parse_time(read),
            ..Default::default()
        };
        let a = at("2024-05-06T07:08:09.25Z");
        let b = at("2024-05-06T07:08:12.75Z");
        assert_eq!(
            interval(&a, &b, Duration::from_secs(9)),
            Duration::from_millis(3500)
        );
        // A clock that did not move forward is not used.
        assert_eq!(
            interval(&b, &a, Duration::from_secs(9)),
            Duration::from_secs(9)
        );
        assert_eq!(
            interval(&StatsSample::default(), &b, Duration::from_secs(9)),
            Duration::from_secs(9)
        );
    }

    #[test]
    fn rfc_3339_times_read() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("1970-01-02T00:00:00Z"), Some(86_400_000_000_000));
        assert_eq!(
            parse_time("2024-02-29T12:00:00.5Z"),
            parse_time("2024-02-29T12:00:00.500000000Z")
        );
        // 2000-03-01 is 11017 days after the epoch.
        assert_eq!(
            parse_time("2000-03-01T00:00:00Z"),
            Some(11_017 * 86_400 * 1_000_000_000)
        );
        // Zones shift the instant.
        assert_eq!(
            parse_time("2024-05-06T09:08:09+02:00"),
            parse_time("2024-05-06T07:08:09Z")
        );
        assert_eq!(
            parse_time("2024-05-06T05:08:09-02:00"),
            parse_time("2024-05-06T07:08:09Z")
        );
        // Before the epoch.
        assert_eq!(parse_time("1969-12-31T23:59:59Z"), Some(-1_000_000_000));
        for bad in [
            "",
            "yesterday",
            "2024-13-01T00:00:00Z",
            "2024-01-01",
            "2024-01-01T25:00:00Z",
            "2024-01-01T00:00:00.1234567890Z",
            "2024-01-01T00:00Z",
            "2024-01-01T00:00:00+hh",
        ] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }
}
