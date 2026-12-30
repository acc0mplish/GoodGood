//! The answers to queries, from what the instance has measured already.
//!
//! Left out whatever the query: command lines and environments, account and
//! domain names, network connections and their addresses, adapters' MAC and
//! IP addresses, serial numbers, a service's command line and a startup
//! item's arguments. Paths write the user's folders as variables
//! (`format::path`). Disk details (SMART) and file handle scans are no
//! queries at all: the first sends commands to storage drivers, some of
//! which (Intel RST) have hung or crashed on them, and the second reads
//! which files every process holds.
//!
//! Quantities carry their unit in their name (`memoryMiB`, `readKiBps`);
//! what is not known is null, never 0. What GoodGood does not collect (NPU
//! use, CPU and memory module temperatures, per-adapter history, separate
//! disk read/write history, leak detection and taskbar window titles) is
//! null or absent rather than invented.

use std::path::Path;
use std::sync::Arc;

use goodgood_core::Snapshot;
use goodgood_core::history::{
    self, HistoryEvent, HistoryGapReason, HistoryProcessSort, HistoryProcessSummary,
    HistoryResource,
};
use goodgood_core::process::ProcessRow;
use goodgood_core::services::ServiceInfo;
use goodgood_core::startup::StartupItem;
use serde_json::{Map, Value, json};

use super::format::{iso, kibps, mib, path, round1};
use super::protocol::{HistorySort, ProcessMetric, ProcessSort, Query, Refusal, SeriesMetrics};

/// What answers are made of. The host gives the instance's own state.
pub trait Sources {
    /// The latest sample.
    fn snapshot(&self) -> Option<Arc<Snapshot>>;
    /// Runs `read` with the history folder, under the lock that keeps it
    /// from moving meanwhile.
    fn history(&self, read: &mut dyn FnMut(&Path));
    /// Whether history is being recorded now.
    fn recording(&self) -> bool;
    fn services(&self) -> Result<Vec<ServiceInfo>, String>;
    fn startup(&self) -> Vec<StartupItem>;
    /// Unix milliseconds.
    fn now(&self) -> i64;
    /// Seconds east of UTC in local time at that moment.
    fn offset_at(&self, ms: i64) -> i32;
    /// Folders written as their variables in paths, longest first.
    fn folders(&self) -> &[(String, &'static str)];
}

pub type Refused = (Refusal, String);

/// The programs that start a bridge for another without being the client.
const LAUNCHERS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "conhost.exe",
    "bash.exe",
    "sh.exe",
];

/// The AI client that started the bridge `bridge`, as the settings page names
/// it: its parent, past shells that only launched it, by its description or
/// else its name. None while the bridge is not in the sample yet.
pub fn client_of(snapshot: &Snapshot, bridge: u32) -> Option<String> {
    client_label(client_process(snapshot, bridge)?)
}

fn client_process(snapshot: &Snapshot, bridge: u32) -> Option<&ProcessRow> {
    let find = |pid: u32| snapshot.processes.iter().find(|p| p.pid == pid);
    let mut child = find(bridge)?;
    for _ in 0..4 {
        // A parent started after its child is another process with a reused ID.
        let parent = find(child.ppid)
            .filter(|p| p.pid != child.pid && p.create_time <= child.create_time)?;
        if !LAUNCHERS
            .iter()
            .any(|l| l.eq_ignore_ascii_case(parent.name.as_ref()))
        {
            return Some(parent);
        }
        child = parent;
    }
    None
}

fn client_label(parent: &ProcessRow) -> Option<String> {
    parent
        .description
        .as_deref()
        .and_then(client_name)
        .or_else(|| client_name(parent.name.as_ref()))
}

/// Whether the sample lists the bridge process `bridge` as started at
/// `started` (the time the pipe read when it connected). A stale sample or a
/// reused PID does not count.
pub fn bridge_listed(snapshot: &Snapshot, bridge: u32, started: Option<i64>) -> bool {
    let Some(started) = started.filter(|at| *at > 0) else {
        return false;
    };
    snapshot
        .processes
        .iter()
        .any(|p| p.pid == bridge && p.create_time == started)
}

/// The process that started the bridge and its display name, when the sample
/// lists that bridge instance and its client.
pub fn client_of_bridge(
    snapshot: &Snapshot,
    bridge: u32,
    started: Option<i64>,
) -> Option<(u32, String)> {
    if !bridge_listed(snapshot, bridge, started) {
        return None;
    }
    let parent = client_process(snapshot, bridge)?;
    Some((parent.pid, client_label(parent)?))
}

fn client_name(value: &str) -> Option<String> {
    let clean: String = value
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let mut name: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        name.pop();
        name.push('…');
    }
    (!name.is_empty()).then_some(name)
}

/// The longest range a history query reads, as the history page allows.
const MAX_RANGE_MS: i64 = 400 * 24 * 3600 * 1000;

pub fn answer(query: &Query, sources: &dyn Sources) -> Result<Value, Refused> {
    match query {
        Query::Overview => overview(sources),
        Query::Processes {
            sort,
            limit,
            name,
            by_name,
        } => processes(sources, *sort, *limit, name.as_deref(), *by_name),
        Query::Process { pid } => process(sources, *pid),
        Query::HistoryMetrics { from, to } => {
            range(*from, *to)?;
            let metrics = with_history(sources, |dir| history::metrics(dir, *from, *to))?;
            let time = Times(sources);
            Ok(json!({
                "metrics": metrics.iter().map(|m| json!({
                    "key": m.key,
                    "label": m.label,
                    "unit": m.unit,
                    "group": group_name(m.group),
                    "device": null,
                    "available": m.available,
                    "samples": m.samples,
                    "first": m.first.map(|t| time.at(t)),
                    "last": m.last.map(|t| time.at(t)),
                })).collect::<Vec<_>>(),
            }))
        }
        Query::HistorySeries {
            metrics,
            from,
            to,
            points,
        } => series(sources, metrics, *from, *to, *points),
        Query::HistoryEvents { from, to, limit } => events(sources, *from, *to, *limit),
        Query::HistoryProcesses {
            from,
            to,
            sort,
            limit,
        } => history_processes(sources, *from, *to, *sort, *limit),
        Query::ProcessHistory {
            pid,
            metrics,
            from,
            to,
            points,
        } => process_history(sources, *pid, metrics, *from, *to, *points),
        Query::HistoryMoment { at, limit } => moment(sources, *at, *limit),
        Query::Services { state, name, limit } => {
            services(sources, state.as_deref(), name.as_deref(), *limit)
        }
        Query::Startup => Ok(startup(sources)),
        Query::ProposeAction { .. } | Query::ActionStatus { .. } => Err(unavailable(
            "Process action queries are answered by the running GoodGood.",
        )),
    }
}

fn group_name(group: history::HistoryMetricGroup) -> &'static str {
    match group {
        history::HistoryMetricGroup::System => "system",
        history::HistoryMetricGroup::Process => "process",
    }
}

fn gap_reason(reason: HistoryGapReason) -> &'static str {
    match reason {
        HistoryGapReason::BeforeFirstFrame => "beforeFirstFrame",
        HistoryGapReason::AfterLastFrame => "afterLastFrame",
        HistoryGapReason::BetweenFrames => "betweenFrames",
        HistoryGapReason::NoFrames => "noFrames",
    }
}

fn invalid(message: impl Into<String>) -> Refused {
    (Refusal::Invalid, message.into())
}

fn unavailable(message: impl Into<String>) -> Refused {
    (Refusal::Unavailable, message.into())
}

fn range(from: i64, to: i64) -> Result<(), Refused> {
    if from >= to {
        return Err(invalid("`from` must be before `to`."));
    }
    if to.abs_diff(from) > MAX_RANGE_MS as u64 {
        return Err(invalid("A range is at most 400 days."));
    }
    Ok(())
}

fn with_history<R>(sources: &dyn Sources, read: impl FnOnce(&Path) -> R) -> Result<R, Refused> {
    let mut read = Some(read);
    let mut out = None;
    sources.history(&mut |dir| {
        if let Some(read) = read.take() {
            out = Some(read(dir));
        }
    });
    out.ok_or_else(|| unavailable("History is not available."))
}

fn latest(sources: &dyn Sources) -> Result<Arc<Snapshot>, Refused> {
    sources.snapshot().ok_or_else(|| {
        unavailable("GoodGood has not taken its first sample yet. Try again shortly.")
    })
}

struct Times<'a>(&'a dyn Sources);

impl Times<'_> {
    fn at(&self, ms: i64) -> String {
        iso(ms, self.0.offset_at(ms))
    }
}

fn round_opt(value: Option<f32>) -> Option<f64> {
    value.map(|v| round1(f64::from(v)))
}

fn overview(sources: &dyn Sources) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let now = sources.now();
    let system = &snapshot.system;
    let hardware = &snapshot.hardware;
    let sensors = hardware.cpu_sensors.as_ref();
    let busiest = system
        .cores
        .iter()
        .flatten()
        .copied()
        .reduce(f32::max)
        .map(|v| round1(f64::from(v)));
    let used_percent = round1(system.mem_used as f64 / system.mem_total.max(1) as f64 * 100.);
    let disks: Vec<_> = hardware
        .disks
        .iter()
        .map(|d| {
            json!({
                "index": d.info.index,
                "model": d.info.model,
                "volumes": d.info.volumes,
                "bus": d.info.bus,
                "ssd": d.info.ssd,
                "removable": d.info.removable,
                "sizeGiB": round1(d.info.size as f64 / (1u64 << 30) as f64),
                "activePercent": round_opt(d.active),
                "readKiBps": d.read.map(|v| kibps(v as f64)),
                "writeKiBps": d.write.map(|v| kibps(v as f64)),
                "responseMs": round_opt(d.response_ms),
                "celsius": round_opt(d.temperature),
            })
        })
        .collect();
    let adapters: Vec<_> = hardware
        .nics
        .iter()
        .map(|n| {
            json!({
                "name": n.info.name,
                "description": n.info.description,
                "kind": n.info.kind,
                "linkMbps": n.info.link_speed / 1_000_000,
                "receiveKiBps": kibps(n.rx as f64),
                "sendKiBps": kibps(n.tx as f64),
            })
        })
        .collect();
    let gpus: Vec<_> = hardware
        .gpus
        .iter()
        .map(|g| {
            json!({
                "name": g.info.name,
                "usagePercent": round1(f64::from(g.util)),
                "dedicatedUsedMiB": mib(g.dedicated_used),
                "dedicatedTotalMiB": mib(g.info.dedicated_total),
                "sharedUsedMiB": mib(g.shared_used),
                "celsius": round_opt(g.temperature),
                "hotspotCelsius": null,
                "memoryCelsius": null,
                "watts": round_opt(g.board_power),
            })
        })
        .collect();
    let batteries: Vec<_> = hardware
        .batteries
        .iter()
        .map(|b| {
            json!({
                "percent": round1(f64::from(b.percent)),
                "state": b.state,
                "pluggedIn": b.plugged_in,
            })
        })
        .collect();
    let recording = sources.recording();
    let recorded = with_history(sources, history::range).ok().flatten();
    Ok(json!({
        "now": time.at(now),
        "sampledAt": time.at(snapshot.timestamp),
        "sampleAgeSeconds": round1((now - snapshot.timestamp).max(0) as f64 / 1000.),
        "uptimeHours": round1(system.uptime_ms as f64 / 3_600_000.),
        "cpu": {
            "name": hardware.cpu.name,
            "cores": hardware.cpu.cores,
            "logicalProcessors": system.logical_cpus,
            "usagePercent": round1(f64::from(system.cpu)),
            "kernelPercent": round1(f64::from(system.cpu_kernel)),
            "busiestLogicalProcessorPercent": busiest,
            "clockMHz": hardware.cpu_mhz,
            "packageCelsius": round_opt(sensors.and_then(|s| s.package_celsius)),
            "packageWatts": round_opt(hardware.power.package.or(sensors.and_then(|s| s.package_watts))),
            "thermalThrottling": sensors.and_then(|s| s.thermal_throttling),
        },
        "memory": {
            "totalMiB": mib(system.mem_total),
            "usedMiB": mib(system.mem_used),
            "availableMiB": mib(system.mem_available),
            "usedPercent": used_percent,
            "committedMiB": mib(system.commit_used),
            "commitLimitMiB": mib(system.commit_limit),
            "cachedMiB": mib(system.cached),
            "hottestModuleCelsius": null,
        },
        "disks": disks,
        "networkAdapters": adapters,
        "gpus": gpus,
        "npus": null,
        "batteries": batteries,
        "processes": {
            "count": system.process_count,
            "threads": system.thread_count,
            "handles": system.handle_count,
        },
        "perProcessNetwork": snapshot.process_network,
        "suspectedLeaks": null,
        "history": {
            "recording": recording,
            "from": recorded.map(|(from, _)| time.at(from)),
            "to": recorded.map(|(_, to)| time.at(to)),
        },
    }))
}

/// Disk bytes per second, read and written; the process's I/O where disk
/// traffic is not measured.
fn disk_rates(p: &ProcessRow) -> (Option<u64>, Option<u64>) {
    (p.disk_read, p.disk_write)
}

/// Network use is attributed by process ID and creation time, so there are
/// none before its creation time is known.
fn network_ready(p: &ProcessRow, network: bool) -> bool {
    network && p.create_time > 0
}

/// Network bytes per second, received and sent.
fn network_rates(p: &ProcessRow, network: bool) -> Option<(u64, u64)> {
    if !network_ready(p, network) {
        return None;
    }
    Some((p.net_received?, p.net_sent?))
}

/// What `sort` ranks a process by, or `None` when it is not measured.
fn sort_value(p: &ProcessRow, sort: ProcessSort, network: bool) -> Option<f64> {
    match sort {
        ProcessSort::Cpu => (!p.counters_pending).then(|| f64::from(p.cpu)),
        ProcessSort::Memory => (!p.counters_pending).then_some(p.private_ws as f64),
        ProcessSort::Disk => match disk_rates(p) {
            (None, None) => None,
            (read, write) => Some((read.unwrap_or(0) + write.unwrap_or(0)) as f64),
        },
        ProcessSort::Network => network_rates(p, network).map(|(r, s)| (r + s) as f64),
        ProcessSort::Gpu => (!p.counters_pending).then(|| f64::from(p.gpu)),
    }
}

/// Highest first, and whatever is not measured after everything that is, a
/// measured 0 included.
fn highest_first(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    b.is_some()
        .cmp(&a.is_some())
        .then_with(|| b.unwrap_or_default().total_cmp(&a.unwrap_or_default()))
}

fn matches(p: &ProcessRow, name: Option<&str>) -> bool {
    let Some(name) = name.map(str::to_lowercase).filter(|n| !n.is_empty()) else {
        return true;
    };
    p.name.to_lowercase().contains(&name)
        || p.description
            .as_deref()
            .is_some_and(|d| d.to_lowercase().contains(&name))
}

fn process_row(p: &ProcessRow, network: bool, time: &Times<'_>) -> Value {
    let (read, write) = disk_rates(p);
    let mut flags = Vec::new();
    if p.suspended {
        flags.push("suspended");
    }
    if p.efficiency {
        flags.push("efficiencyMode");
    }
    if p.facts.elevated == Some(true) {
        flags.push("elevated");
    }
    let mut row = json!({
        "pid": p.pid,
        "name": p.name.as_ref(),
        "description": p.description.as_deref(),
        "startedAt": (p.create_time > 0).then(|| time.at(p.create_time)),
        "cpuPercent": (!p.counters_pending).then(|| round1(f64::from(p.cpu))),
        "memoryMiB": (!p.counters_pending).then(|| mib(p.private_ws)),
        "diskReadKiBps": read.map(|v| kibps(v as f64)),
        "diskWriteKiBps": write.map(|v| kibps(v as f64)),
        "networkKiBps": network_rates(p, network).map(|(r, s)| kibps((r + s) as f64)),
        "gpuPercent": (!p.counters_pending).then(|| round1(f64::from(p.gpu))),
        "npuPercent": null,
        "npuEngine": null,
        "gpuMemoryMiB": p.gpu_dedicated.filter(|_| !p.counters_pending).map(mib),
    });
    if !flags.is_empty() {
        row["flags"] = json!(flags);
    }
    row
}

fn processes(
    sources: &dyn Sources,
    sort: ProcessSort,
    limit: usize,
    name: Option<&str>,
    by_name: bool,
) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let network = snapshot.process_network;
    let mut rows: Vec<&ProcessRow> = snapshot
        .processes
        .iter()
        .filter(|p| matches(p, name))
        .collect();
    let matched = rows.len();
    let mut out = json!({
        "sampledAt": time.at(snapshot.timestamp),
        "sortedBy": sort,
        "matched": matched,
    });
    if by_name {
        // Keep the first spelling for display and group by the same key as search.
        let mut groups: Vec<(String, Vec<&ProcessRow>)> = Vec::new();
        rows.sort_by_cached_key(|p| p.name.to_lowercase());
        let mut previous = None;
        for p in rows {
            let key = p.name.to_lowercase();
            if let Some((_, members)) = groups.last_mut()
                && previous.as_ref() == Some(&key)
            {
                members.push(p);
            } else {
                previous = Some(key);
                groups.push((p.name.to_string(), vec![p]));
            }
        }
        // Of the members that are measured, or `None` when none is.
        let total = |members: &[&ProcessRow], f: &dyn Fn(&ProcessRow) -> Option<f64>| {
            members.iter().filter_map(|p| f(p)).reduce(|a, b| a + b)
        };
        groups.sort_by(|a, b| {
            let key = |m: &[&ProcessRow]| total(m, &|p| sort_value(p, sort, network));
            highest_first(key(&a.1), key(&b.1))
        });
        let programs: Vec<_> = groups
            .iter()
            .take(limit)
            .map(|(name, members)| {
                let sum_opt = |f: &dyn Fn(&ProcessRow) -> Option<u64>| {
                    let known: Vec<u64> = members.iter().filter_map(|p| f(p)).collect();
                    (!known.is_empty()).then(|| known.iter().sum::<u64>())
                };
                json!({
                    "name": name,
                    "processes": members.len(),
                    "cpuPercent": total(members, &|p| sort_value(p, ProcessSort::Cpu, network)).map(round1),
                    "memoryMiB": sum_opt(&|p| (!p.counters_pending).then_some(p.private_ws)).map(mib),
                    "diskReadKiBps": sum_opt(&|p| p.disk_read).map(|v| kibps(v as f64)),
                    "diskWriteKiBps": sum_opt(&|p| p.disk_write).map(|v| kibps(v as f64)),
                    "networkKiBps": total(members, &|p| sort_value(p, ProcessSort::Network, network)).map(kibps),
                    "gpuPercent": total(members, &|p| sort_value(p, ProcessSort::Gpu, network)).map(round1),
                    "npuPercent": null,
                    "gpuMemoryMiB": sum_opt(&|p| p.gpu_dedicated.filter(|_| !p.counters_pending)).map(mib),
                })
            })
            .collect();
        out["groups"] = json!(groups.len());
        out["shown"] = json!(programs.len());
        out["programs"] = json!(programs);
    } else {
        let key = |p: &ProcessRow| sort_value(p, sort, network);
        rows.sort_by(|a, b| highest_first(key(a), key(b)));
        let shown: Vec<_> = rows
            .iter()
            .take(limit)
            .map(|p| process_row(p, network, &time))
            .collect();
        out["shown"] = json!(shown.len());
        out["processes"] = json!(shown);
    }
    if !network {
        out["note"] = json!(
            "Per-process network traffic is not measured: it needs administrator rights or the GoodGood service."
        );
    }
    Ok(out)
}

fn process(sources: &dyn Sources, pid: u32) -> Result<Value, Refused> {
    let snapshot = latest(sources)?;
    let time = Times(sources);
    let folders = sources.folders();
    let Some(p) = snapshot.processes.iter().find(|p| p.pid == pid) else {
        return Err(unavailable(format!(
            "No process {pid} was running at the latest sample."
        )));
    };
    let network = snapshot.process_network;
    let parent = snapshot
        .processes
        .iter()
        .find(|q| q.pid == p.ppid && q.create_time <= p.create_time)
        .map(|q| json!({"pid": q.pid, "name": q.name.as_ref()}));
    let children: Vec<&ProcessRow> = snapshot
        .processes
        .iter()
        .filter(|q| q.ppid == p.pid && q.create_time >= p.create_time && q.pid != p.pid)
        .collect();
    let mut child_names: Vec<&str> = children.iter().map(|q| q.name.as_ref()).collect();
    child_names.sort_by_cached_key(|n| n.to_lowercase());
    child_names.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
    child_names.truncate(10);
    let (read, write) = disk_rates(p);
    // Built field by field instead of one large `json!` literal, whose macro
    // expansion would exceed the crate's recursion limit.
    let mut out = Map::new();
    let mut put = |key: &str, value: Value| {
        out.insert(key.to_owned(), value);
    };
    put("sampledAt", json!(time.at(snapshot.timestamp)));
    put("pid", json!(p.pid));
    put("name", json!(p.name.as_ref()));
    put("description", json!(p.description.as_deref()));
    put("company", json!(p.company.as_deref()));
    put("version", json!(p.version.as_deref()));
    put("path", json!(p.path.as_deref().map(|v| path(v, folders))));
    put(
        "startedAt",
        json!((p.create_time > 0).then(|| time.at(p.create_time))),
    );
    put("parent", json!(parent));
    put(
        "children",
        json!({"count": children.len(), "names": child_names}),
    );
    put(
        "session",
        json!((!p.counters_pending).then_some(if p.session_id == 0 {
            "services"
        } else {
            "user"
        })),
    );
    put("architecture", json!(p.facts.architecture));
    put("elevated", json!(p.facts.elevated));
    put(
        "signature",
        json!(p.signature.as_ref().map(|s| s.state.as_str())),
    );
    put(
        "signer",
        json!(
            p.signature
                .as_ref()
                .filter(|s| s.state.verified())
                .and_then(|s| s.signer.as_deref())
        ),
    );
    put("ownsWindow", json!(p.app_window));
    // GoodGood's sample carries only whether a process owns a taskbar
    // window, not the titles of windows.
    put("windows", Value::Null);
    // A kernel process is told by its name; others once their file is read.
    put(
        "windowsComponent",
        json!((p.windows_process || !p.counters_pending).then_some(p.windows_process)),
    );
    put(
        "suspended",
        json!((!p.counters_pending).then_some(p.suspended)),
    );
    put("frozen", json!((!p.counters_pending).then_some(p.frozen)));
    put(
        "efficiencyMode",
        json!((!p.counters_pending).then_some(p.efficiency)),
    );
    put(
        "basePriority",
        json!((!p.counters_pending).then_some(p.base_priority)),
    );
    put(
        "cpuPercent",
        json!((!p.counters_pending).then(|| round1(f64::from(p.cpu)))),
    );
    put(
        "cpuTimeSeconds",
        json!((!p.counters_pending).then(|| round1(p.cpu_time as f64 / 1000.))),
    );
    put(
        "privateMemoryMiB",
        json!((!p.counters_pending).then(|| mib(p.private_ws))),
    );
    put(
        "workingSetMiB",
        json!((!p.counters_pending).then(|| mib(p.working_set))),
    );
    put(
        "commitMiB",
        json!((!p.counters_pending).then(|| mib(p.commit))),
    );
    put(
        "ioReadKiBps",
        json!((!p.counters_pending).then(|| kibps(p.io_read as f64))),
    );
    put(
        "ioWriteKiBps",
        json!((!p.counters_pending).then(|| kibps(p.io_write as f64))),
    );
    put("diskReadKiBps", json!(read.map(|v| kibps(v as f64))));
    put("diskWriteKiBps", json!(write.map(|v| kibps(v as f64))));
    put(
        "networkReceiveKiBps",
        json!(network_rates(p, network).map(|(received, _)| kibps(received as f64))),
    );
    put(
        "networkSendKiBps",
        json!(network_rates(p, network).map(|(_, sent)| kibps(sent as f64))),
    );
    put(
        "gpuPercent",
        json!((!p.counters_pending).then(|| round1(f64::from(p.gpu)))),
    );
    put("npuPercent", Value::Null);
    put("npuEngine", Value::Null);
    put("gpuEngine", json!(p.gpu_engine.as_deref()));
    put(
        "gpuDedicatedMiB",
        json!(p.gpu_dedicated.filter(|_| !p.counters_pending).map(mib)),
    );
    put(
        "gpuSharedMiB",
        json!(p.gpu_shared.filter(|_| !p.counters_pending).map(mib)),
    );
    put("threads", json!((!p.counters_pending).then_some(p.threads)));
    put("handles", json!((!p.counters_pending).then_some(p.handles)));
    put("suspectedLeak", Value::Null);
    Ok(Value::Object(out))
}

fn series(
    sources: &dyn Sources,
    metrics: &SeriesMetrics,
    from: i64,
    to: i64,
    points: usize,
) -> Result<Value, Refused> {
    range(from, to)?;
    metrics.validate().map_err(invalid)?;
    if !(1..=200).contains(&points) {
        return Err(invalid("`points` is 1 to 200."));
    }
    let SeriesMetrics::Keys(keys) = metrics;
    let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let (series, gaps) = with_history(sources, |dir| {
        let series = history::series_keys(dir, from, to, points, &key_refs);
        if series.ts.is_empty() {
            return (series, Vec::new());
        }
        let gaps = history::events(dir, from, to, usize::MAX)
            .events
            .into_iter()
            .filter_map(|event| match event {
                HistoryEvent::Gap {
                    from, to, reason, ..
                } => Some((from, to, reason)),
                HistoryEvent::HighUsage { .. } => None,
            })
            .collect::<Vec<_>>();
        (series, gaps)
    })?;
    if series.ts.is_empty() {
        return Err(unavailable("Nothing was recorded in this range."));
    }
    if keys
        .iter()
        .all(|key| series.unknown.iter().any(|unknown| unknown == key))
    {
        return Err(invalid(format!(
            "No such metrics in this range: {}. list_history_metrics names them.",
            series.unknown.join(", ")
        )));
    }
    let time = Times(sources);
    let columns: Map<String, Value> = series
        .columns
        .iter()
        .map(|(key, column)| {
            (
                key.clone(),
                json!({
                    "unit": column.unit,
                    "mean": column.mean.iter().map(|v| v.map(round1)).collect::<Vec<_>>(),
                    "max": column.max.iter().map(|v| v.map(round1)).collect::<Vec<_>>(),
                }),
            )
        })
        .collect();
    let mut out = json!({
        "bucketSeconds": round1((to - from) as f64 / points as f64 / 1000.),
        "at": series.ts.iter().map(|ts| time.at(*ts)).collect::<Vec<_>>(),
        "series": columns,
        "gaps": gaps.iter().map(|(from, to, reason)| json!({
            "from": time.at(*from),
            "to": time.at(*to),
            "reason": gap_reason(*reason),
        })).collect::<Vec<_>>(),
    });
    if !series.unknown.is_empty() {
        out["notRecorded"] = json!(series.unknown);
    }
    Ok(out)
}

fn resource_name(resource: HistoryResource) -> (&'static str, &'static str) {
    match resource {
        HistoryResource::Cpu => ("cpu", "%"),
        HistoryResource::Memory => ("memory", "%"),
        HistoryResource::Gpu => ("gpu", "%"),
        HistoryResource::Disk => ("disk", "KiB/s"),
        HistoryResource::Network => ("network", "KiB/s"),
    }
}

fn events(sources: &dyn Sources, from: i64, to: i64, limit: usize) -> Result<Value, Refused> {
    range(from, to)?;
    let told = with_history(sources, |dir| history::events(dir, from, to, limit))?;
    let time = Times(sources);
    let shown: Vec<_> = told
        .events
        .iter()
        .map(|event| match event {
            HistoryEvent::HighUsage {
                resource,
                from,
                to,
                peak,
                peak_at,
                top_process,
            } => {
                let (name, unit) = resource_name(*resource);
                let scale = |v: f64| match resource {
                    HistoryResource::Disk | HistoryResource::Network => kibps(v),
                    _ => round1(v),
                };
                let top = top_process.as_ref().map(|t| {
                    let share = (*peak > 0.0).then(|| round1(t.value / *peak * 100.));
                    json!({
                        "name": t.name,
                        "sharePercent": share,
                    })
                });
                json!({
                    "kind": "highUsage",
                    "resource": name,
                    "from": time.at(*from),
                    "to": time.at(*to),
                    "peak": scale(*peak),
                    "unit": unit,
                    "peakAt": time.at(*peak_at),
                    "topProgram": top,
                })
            }
            HistoryEvent::Gap {
                from,
                to,
                reason,
                missing_frames,
            } => json!({
                "kind": "notRecorded",
                "from": time.at(*from),
                "to": time.at(*to),
                "reason": gap_reason(*reason),
                "missingFrames": missing_frames,
            }),
        })
        .collect();
    Ok(json!({
        "found": told.found,
        "truncated": told.truncated,
        "sampleIntervalMs": told.sample_interval_ms,
        "events": shown,
    }))
}

fn recorded_seconds(frames: u64) -> u64 {
    frames.saturating_mul(history::FRAME_MS.max(0) as u64) / 1000
}

fn history_row(p: &HistoryProcessSummary, time: &Times<'_>) -> Value {
    json!({
        "name": p.name,
        "pid": p.pid,
        "startedAt": p.create_time.map(|t| time.at(t)),
        "cpuAveragePercent": round1(p.cpu),
        "cpuPeakPercent": round1(p.cpu_peak),
        "memoryPeakMiB": mib(p.mem_peak),
        "diskReadMiB": null,
        "diskWriteMiB": null,
        "diskMiB": mib(p.io_total),
        "networkMiB": p.net_total.map(mib),
        "gpuAveragePercent": round1(p.gpu),
        "npuAveragePercent": null,
        "gpuMemoryPeakMiB": null,
        "firstSeen": time.at(p.first),
        "lastSeen": time.at(p.last),
    })
}

fn history_sort(sort: HistorySort) -> HistoryProcessSort {
    match sort {
        HistorySort::Cpu => HistoryProcessSort::Cpu,
        HistorySort::Memory => HistoryProcessSort::Memory,
        HistorySort::Disk => HistoryProcessSort::Disk,
        HistorySort::Network => HistoryProcessSort::Network,
        HistorySort::Gpu => HistoryProcessSort::Gpu,
    }
}

fn history_processes(
    sources: &dyn Sources,
    from: i64,
    to: i64,
    sort: HistorySort,
    limit: usize,
) -> Result<Value, Refused> {
    range(from, to)?;
    let table = with_history(sources, |dir| {
        history::process_table(dir, from, to, history_sort(sort), limit)
    })?;
    let time = Times(sources);
    let shown: Vec<_> = table
        .processes
        .iter()
        .map(|p| history_row(p, &time))
        .collect();
    Ok(json!({
        "recordedSeconds": recorded_seconds(table.frames),
        "sortedBy": sort,
        "listed": table.total,
        "processes": shown,
        "note": "CPU and GPU are averaged over the frames in which each process was recorded; memory is the peak; diskMiB is total I/O (read, write and other) and networkMiB is total network bytes over the range. Fields GoodGood does not record are null.",
    }))
}

/// The most processes that shared an ID an answer lists.
const MAX_REUSED: usize = 5;

fn process_history(
    sources: &dyn Sources,
    pid: u32,
    metrics: &[ProcessMetric],
    from: i64,
    to: i64,
    points: usize,
) -> Result<Value, Refused> {
    range(from, to)?;
    if !(1..=5).contains(&metrics.len()) {
        return Err(invalid("Ask for one to five metrics."));
    }
    if !(1..=200).contains(&points) {
        return Err(invalid("`points` is 1 to 200."));
    }
    let (trend, table) = with_history(sources, |dir| {
        let trend = history::process_history(dir, pid, None, None, from, to, points);
        let table = history::process_table(dir, from, to, HistoryProcessSort::Cpu, usize::MAX);
        (trend, table)
    })?;
    if !trend.recorded {
        return Err(unavailable("Nothing was recorded in this range."));
    }
    if trend.processes.is_empty() {
        return Err(unavailable(format!(
            "Process {pid} is not in the history of this range: it was not running, or used too little to be recorded. get_history_processes lists the recorded processes."
        )));
    }
    let time = Times(sources);
    let found = trend.processes.len();
    let shown: Vec<_> = trend
        .processes
        .iter()
        .take(MAX_REUSED)
        .map(|p| {
            let summary = table
                .processes
                .iter()
                .find(|s| s.pid == p.pid && s.name == p.name && s.create_time == p.create_time);
            let mut row = match summary {
                Some(summary) => history_row(summary, &time),
                None => json!({
                    "name": p.name,
                    "pid": p.pid,
                    "startedAt": p.create_time.map(|t| time.at(t)),
                    "cpuAveragePercent": null,
                    "cpuPeakPercent": null,
                    "memoryPeakMiB": null,
                    "diskReadMiB": null,
                    "diskWriteMiB": null,
                    "diskMiB": null,
                    "networkMiB": null,
                    "gpuAveragePercent": null,
                    "npuAveragePercent": null,
                    "gpuMemoryPeakMiB": null,
                    "firstSeen": time.at(p.first),
                    "lastSeen": time.at(p.last),
                }),
            };
            let mut series = Map::new();
            for metric in metrics {
                let (name, values): (&str, Vec<Option<f64>>) = match *metric {
                    ProcessMetric::Cpu => (
                        "cpuPercent",
                        p.cpu
                            .iter()
                            .map(|v| v.map(|x| round1(f64::from(x))))
                            .collect(),
                    ),
                    ProcessMetric::Memory => {
                        ("memoryMiB", p.mem.iter().map(|v| v.map(mib)).collect())
                    }
                    ProcessMetric::Disk => (
                        "diskKiBps",
                        p.io.iter().map(|v| v.map(|x| kibps(x as f64))).collect(),
                    ),
                    ProcessMetric::Network => (
                        "networkKiBps",
                        p.net.iter().map(|v| v.map(|x| kibps(x as f64))).collect(),
                    ),
                    ProcessMetric::Gpu => (
                        "gpuPercent",
                        p.gpu
                            .iter()
                            .map(|v| v.map(|x| round1(f64::from(x))))
                            .collect(),
                    ),
                };
                series.insert(name.to_owned(), json!(values));
            }
            row["series"] = Value::Object(series);
            row
        })
        .collect();
    Ok(json!({
        "recordedSeconds": recorded_seconds(table.frames),
        "bucketSeconds": round1((to - from) as f64 / points as f64 / 1000.),
        "at": trend.ts.iter().map(|ts| time.at(*ts)).collect::<Vec<_>>(),
        "found": found,
        "processes": shown,
        "note": "Series values are averages over the part of each bucket the process was recorded in; cpuAveragePercent and gpuAveragePercent are averaged over the frames in which the process was recorded, not over the whole range. null means it was not recorded then: not running, GoodGood not recording, or using too little to be among the processes history keeps. Network is null when GoodGood could not measure it. diskKiBps is combined I/O (read, write and other).",
    }))
}

fn moment(sources: &dyn Sources, at: i64, limit: usize) -> Result<Value, Refused> {
    let frame = with_history(sources, |dir| history::moment(dir, at))?
        .ok_or_else(|| unavailable("Nothing was recorded at that time."))?;
    let time = Times(sources);
    let mut processes: Vec<_> = frame.processes.iter().collect();
    processes.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    let system = &frame.system;
    Ok(json!({
        "at": time.at(system.ts),
        "spanSeconds": round1(history::FRAME_MS as f64 / 1000.),
        "system": {
            "cpu": round1(f64::from(system.cpu)),
            "cpuPeak": round1(f64::from(system.cpu_peak)),
            "gpu": round1(f64::from(system.gpu)),
            "memUsed": round1(system.mem_used as f64),
            "memTotal": round1(system.mem_total as f64),
            "disk": round1(system.disk as f64),
            "net": round1(system.net as f64),
            "battery": system.battery.map(|v| round1(f64::from(v))),
            "batteryRate": system.battery_rate.map(|v| round1(f64::from(v))),
        },
        "processes": processes.iter().take(limit).map(|p| json!({
            "name": p.name,
            "pid": p.pid,
            "startedAt": p.create_time.map(|t| time.at(t)),
            "cpuPercent": round1(f64::from(p.cpu)),
            "memoryMiB": mib(p.mem),
            "gpuPercent": round1(f64::from(p.gpu)),
            "npuPercent": null,
            "diskReadKiBps": null,
            "diskWriteKiBps": null,
            "ioKiBps": kibps(p.io as f64),
            "networkKiBps": p.net.map(|v| kibps(v as f64)),
        })).collect::<Vec<_>>(),
        "mostProcesses": null,
        "programCount": null,
    }))
}

fn services(
    sources: &dyn Sources,
    state: Option<&str>,
    name: Option<&str>,
    limit: usize,
) -> Result<Value, Refused> {
    let all = sources.services().map_err(unavailable)?;
    let name = name.map(str::to_lowercase).filter(|n| !n.is_empty());
    let chosen: Vec<&ServiceInfo> = all
        .iter()
        .filter(|s| match state {
            Some("running") => s.state == "running",
            Some("stopped") => s.state == "stopped",
            _ => true,
        })
        .filter(|s| {
            name.as_ref().is_none_or(|n| {
                s.name.to_lowercase().contains(n) || s.display_name.to_lowercase().contains(n)
            })
        })
        .collect();
    let running = all.iter().filter(|s| s.state == "running").count();
    Ok(json!({
        "total": all.len(),
        "running": running,
        "matched": chosen.len(),
        "services": chosen.iter().take(limit).map(|s| json!({
            "name": s.name,
            "displayName": s.display_name,
            "kind": s.kind,
            "state": s.state,
            "startType": s.start_type,
            "pid": (s.pid != 0).then_some(s.pid),
            "sharedProcess": s.shared,
            "canStop": s.can_stop,
        })).collect::<Vec<_>>(),
    }))
}

fn startup(sources: &dyn Sources) -> Value {
    let folders = sources.folders();
    let items = sources.startup();
    json!({
        "items": items.iter().map(|i| json!({
            "name": i.name,
            "publisher": i.publisher,
            "enabled": i.enabled,
            "location": i.location,
            "triggers": i.triggers.iter().map(|t| json!({
                "kind": t.kind,
                "time": t.time.as_deref(),
            })).collect::<Vec<_>>(),
            "needsAdmin": i.machine,
            "programExists": i.exists,
            "program": i.path.as_deref().map(|p| path(p, folders)),
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use goodgood_core::Snapshot;
    use goodgood_core::hardware::{
        BatteryInfo, BatteryStats, CpuInfo, CpuPower, CpuSensors, DiskInfo, DiskStats, GpuInfo,
        GpuStats, GpuUtilSource, Hardware, MemoryInfo, NicInfo, NicStats, SensorState,
    };
    use goodgood_core::history::{self, HistoryRecorder};
    use goodgood_core::process::ProcessRow;
    use goodgood_core::services::ServiceInfo;
    use goodgood_core::signatures::{Signature, State as SignatureState};
    use goodgood_core::startup::{StartupItem, TriggerInfo};
    use goodgood_core::system::SystemStats;
    use serde_json::{Value, json};

    use super::*;

    const NOW: i64 = 1_796_365_925_000;
    const HOME: &str = r"C:\Users\AliceSec";
    const BASE: i64 = 20_737 * 86_400_000 + 3_600_000;

    struct Fake {
        snapshot: Option<Arc<Snapshot>>,
        history: Option<PathBuf>,
        recording: bool,
        services: Result<Vec<ServiceInfo>, String>,
        startup: Vec<StartupItem>,
        folders: Vec<(String, &'static str)>,
    }

    impl Sources for Fake {
        fn snapshot(&self) -> Option<Arc<Snapshot>> {
            self.snapshot.clone()
        }

        fn history(&self, read: &mut dyn FnMut(&Path)) {
            if let Some(dir) = &self.history {
                read(dir);
            }
        }

        fn recording(&self) -> bool {
            self.recording
        }

        fn services(&self) -> Result<Vec<ServiceInfo>, String> {
            self.services.clone()
        }

        fn startup(&self) -> Vec<StartupItem> {
            self.startup.clone()
        }

        fn now(&self) -> i64 {
            NOW
        }

        fn offset_at(&self, _: i64) -> i32 {
            8 * 3600
        }

        fn folders(&self) -> &[(String, &'static str)] {
            &self.folders
        }
    }

    fn row(pid: u32, ppid: u32, name: &str, cpu: f32, memory_mib: u64) -> ProcessRow {
        ProcessRow {
            pid,
            ppid,
            name: name.into(),
            // A child starts after its parent.
            create_time: NOW - 60_000 + i64::from(pid),
            cpu,
            private_ws: memory_mib << 20,
            ..Default::default()
        }
    }

    fn signature(state: SignatureState, signer: Option<&str>) -> Arc<Signature> {
        Arc::new(Signature {
            state,
            signer: signer.map(Into::into),
        })
    }

    fn disk_stats() -> DiskStats {
        DiskStats {
            info: Arc::new(DiskInfo {
                index: 0,
                model: "Example SSD".into(),
                size: 512 << 30,
                bus: "nvme",
                ssd: Some(true),
                removable: false,
                volumes: vec!["C:".into()],
            }),
            active: Some(12.5),
            read: Some(2048),
            write: Some(1024),
            response_ms: Some(0.5),
            temperature: Some(40.0),
            temperature_warning: Some(70.0),
            performance_volumes: None,
            volume_spaces: Vec::new(),
        }
    }

    fn nic_stats() -> NicStats {
        NicStats {
            info: Arc::new(NicInfo {
                id: "nic-1".into(),
                name: "Ethernet".into(),
                description: "Example Ethernet".into(),
                kind: "ethernet",
                link_speed: 1_000_000_000,
                mac: Some("02-00-5E-10-00-01".into()),
                ipv4: vec!["192.0.2.10".into()],
                ipv6: vec!["2001:db8::10".into()],
                ipv4_gateways: vec!["192.0.2.1".into()],
                ipv6_gateways: Vec::new(),
                dns_servers: vec!["192.0.2.53".into()],
            }),
            rx: 2048,
            tx: 1024,
        }
    }

    fn gpu_stats() -> GpuStats {
        GpuStats {
            info: Arc::new(GpuInfo {
                id: "gpu-1".into(),
                name: "Example GPU".into(),
                dedicated_total: 4 << 30,
                shared_total: 8 << 30,
                engines: vec!["3D".into()],
                temperature_max: Some(90.0),
                intel_integrated: false,
                driver_version: Some("1.0".into()),
                driver_date: Some("2025-01-01".into()),
                direct_x: None,
            }),
            util: 25.0,
            util_source: GpuUtilSource::Windows,
            engines: vec![25.0],
            dedicated_used: 512 << 20,
            shared_used: 64 << 20,
            temperature: Some(55.0),
            fan_rpm: Some(1200),
            power: Some(10.0),
            board_power: Some(45.0),
            board_power_limit: Some(100.0),
            power_source: None,
            clock_mhz: Some(1500.0),
            clock_max_mhz: Some(2000.0),
            voltage_mv: Some(800),
            memory_clock_mhz: Some(1000.0),
            core_vid_mv: None,
            kernel_sensor_state: None,
            kernel_sensor_supported: false,
            integrated_sensors: None,
        }
    }

    fn battery_stats() -> BatteryStats {
        BatteryStats {
            info: Arc::new(BatteryInfo {
                id: "0".into(),
                name: "Example Battery".into(),
                manufacturer: "Example Maker".into(),
                serial: "BAT-SERIAL-999".into(),
                chemistry: "LION".into(),
                designed_capacity: Some(50_000),
                full_capacity: Some(48_000),
                cycle_count: Some(100),
                manufactured: Some("2025-01-01".into()),
            }),
            percent: 75.0,
            capacity: Some(36_000),
            rate: Some(-12_000),
            voltage: Some(12_000),
            state: "discharging",
            plugged_in: false,
            critical: false,
            remaining: Some(7200),
            temperature: Some(30.0),
        }
    }

    /// A machine whose every private detail is filled in, to show that none of
    /// it is answered.
    fn machine() -> Fake {
        let mut browser = row(100, 4, "browser.exe", 30., 900);
        browser.path = Some(format!(r"{HOME}\AppData\Local\Browser\browser.exe").into());
        browser.description = Some("Browser".into());
        browser.company = Some("Example Corp".into());
        browser.version = Some("1.2.3".into());
        browser.signature = Some(signature(SignatureState::Embedded, Some("Example Signer")));
        browser.facts.command_line = Some("browser.exe --token CMD-SECRET".into());
        browser.facts.architecture = Some("x64");
        browser.facts.elevated = Some(false);
        browser.session_id = 1;
        browser.app_window = true;
        browser.disk_read = Some(2048);
        browser.disk_write = Some(1024);
        browser.gpu = 5.0;
        browser.gpu_engine = Some("GPU 0 - 3D".into());
        browser.gpu_dedicated = Some(64 << 20);
        browser.gpu_shared = Some(0);
        browser.threads = 12;
        browser.handles = 120;
        browser.base_priority = 8;
        browser.io_read = 4096;
        browser.io_write = 2048;
        browser.cpu_time = 123_456;
        browser.working_set = 950 << 20;
        browser.commit = 850 << 20;
        browser.efficiency = true;
        let mut system = row(4, 0, "System", 1., 1);
        system.windows_process = true;
        system.facts.elevated = Some(true);
        let mut cpu_info = CpuInfo::default();
        cpu_info.name = "Example CPU".into();
        cpu_info.cores = 8;
        cpu_info.logical = 16;
        let snapshot = Snapshot {
            seq: 3,
            timestamp: NOW - 500,
            system: SystemStats {
                cpu: 37.5,
                cpu_kernel: 12.5,
                cores: vec![Some(10.0), Some(80.0)],
                core_kernel: vec![Some(1.0), Some(2.0)],
                logical_cpus: 16,
                mem_total: 16 << 30,
                mem_used: 8 << 30,
                mem_available: 8 << 30,
                commit_used: 6 << 30,
                commit_limit: 12 << 30,
                cached: 2 << 30,
                memory_lists: None,
                kernel_paged: 0,
                kernel_nonpaged: 0,
                process_count: 5,
                thread_count: 42,
                handle_count: 420,
                uptime_ms: 3_600_000,
                io_read: 0,
                io_write: 0,
                io_other: 0,
            },
            hardware: Hardware {
                cpu: Arc::new(cpu_info),
                cpu_mhz: Some(4200),
                power: CpuPower {
                    package: Some(45.0),
                    ..Default::default()
                },
                cpu_sensors: Some(CpuSensors {
                    state: SensorState::Ready,
                    package_celsius: Some(62.5),
                    package_watts: Some(47.0),
                    thermal_throttling: Some(false),
                    ..Default::default()
                }),
                memory: Arc::new(MemoryInfo::default()),
                disks: vec![disk_stats()],
                nics: vec![nic_stats()],
                gpus: vec![gpu_stats()],
                batteries: vec![battery_stats()],
                ..Default::default()
            },
            processes: vec![
                system,
                browser,
                row(101, 100, "browser.exe", 10., 300),
                row(102, 100, "browser.exe", 5., 200),
                row(200, 4, "editor.exe", 20., 2000),
            ],
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        };
        let services = vec![
            ServiceInfo {
                name: "Dnscache".into(),
                display_name: "DNS Client".into(),
                kind: "service",
                description: Some("SVC-DESC-SECRET".into()),
                state: "running",
                start_type: Some("auto"),
                pid: 1200,
                path: Some(r"C:\Windows\system32\svchost.exe -k NetworkService -p".into()),
                account: Some(r"NT AUTHORITY\NetworkService".into()),
                can_stop: true,
                shared: true,
            },
            ServiceInfo {
                name: "ExampleUpdate".into(),
                display_name: "Example Updater".into(),
                kind: "service",
                description: None,
                state: "stopped",
                start_type: Some("manual"),
                pid: 0,
                path: Some(format!(r"{HOME}\updater.exe --token SVC-SECRET").into()),
                account: Some(r"ALICESEC-PC\svc-account-secret".into()),
                can_stop: false,
                shared: false,
            },
        ];
        let startup = vec![StartupItem {
            id: "run|Tool".into(),
            name: "Tool".into(),
            entry: "ToolEntry START-ENTRY-SECRET".into(),
            command: format!(r#""{HOME}\Tool\tool.exe" --token START-ARG-SECRET"#),
            path: Some(format!(r"{HOME}\Tool\tool.exe")),
            location: "run",
            triggers: vec![TriggerInfo {
                kind: "logon",
                time: None,
            }],
            extra_actions: 0,
            machine: true,
            enabled: true,
            blocked: None,
            exists: true,
            publisher: Some("Example Publisher".into()),
            description: Some("START-DESCRIPTION-SECRET".into()),
            icon: None,
            advanced: false,
            is_default: None,
        }];
        Fake {
            snapshot: Some(Arc::new(snapshot)),
            history: None,
            recording: false,
            services: Ok(services),
            startup,
            folders: vec![
                (format!(r"{HOME}\AppData\Local"), "LOCALAPPDATA"),
                (HOME.to_owned(), "USERPROFILE"),
            ],
        }
    }

    fn ask(fake: &Fake, query: Query) -> Result<Value, Refused> {
        answer(&query, fake)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("goodgood-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn record_constant_frame(recorder: &mut HistoryRecorder, slot: i64, sample: &Snapshot) {
        for index in 0..5 {
            let mut copy = sample.clone();
            copy.timestamp = slot + index as i64 * 1000;
            recorder.record(&copy);
        }
    }

    fn close_window(recorder: &mut HistoryRecorder, next_slot: i64) {
        recorder.record(&snapshot_at(next_slot, 0., Vec::new()));
    }

    fn snapshot_at(ts: i64, cpu: f32, processes: Vec<ProcessRow>) -> Snapshot {
        Snapshot {
            seq: 0,
            timestamp: ts,
            system: SystemStats {
                cpu,
                mem_used: 8 << 30,
                mem_total: 16 << 30,
                ..Default::default()
            },
            hardware: Hardware::default(),
            processes,
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        }
    }

    fn recorded_ask(
        tag: &str,
        query: Query,
        record: impl FnOnce(&mut HistoryRecorder),
    ) -> Result<Value, Refused> {
        let dir = temp_dir(tag);
        let mut fake = machine();
        fake.history = Some(dir.clone());
        fake.recording = true;
        let mut recorder = HistoryRecorder::new(dir.clone());
        record(&mut recorder);
        drop(recorder);
        let result = answer(&query, &fake);
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    fn recorded_answer(
        tag: &str,
        query: Query,
        record: impl FnOnce(&mut HistoryRecorder),
    ) -> Value {
        recorded_ask(tag, query, record).unwrap()
    }

    fn keys(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    out.push(key.clone());
                    keys(value, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|v| keys(v, out)),
            _ => {}
        }
    }

    #[test]
    fn no_answer_names_the_account_its_folders_addresses_or_command_lines() {
        let fake = machine();
        let queries = [
            Query::Overview,
            Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 100,
                name: None,
                by_name: false,
            },
            Query::Processes {
                sort: ProcessSort::Memory,
                limit: 100,
                name: None,
                by_name: true,
            },
            Query::Process { pid: 100 },
            Query::Services {
                state: None,
                name: None,
                limit: 300,
            },
            Query::Startup,
        ];
        for query in queries {
            let answer = ask(&fake, query.clone()).unwrap();
            let text = answer.to_string();
            for secret in [
                "AliceSec",
                "ALICESEC-PC",
                "cmd-secret",
                "CMD-SECRET",
                "svc-secret",
                "SVC-SECRET",
                "START-ARG-SECRET",
                "START-ENTRY-SECRET",
                "START-DESCRIPTION-SECRET",
                "SVC-DESC-SECRET",
                "svc-account-secret",
                "AUTHORITY",
                "02-00-5E",
                "192.0.2.",
                "2001:db8",
                "BAT-SERIAL-999",
            ] {
                assert!(!text.contains(secret), "{query:?} answers {secret}: {text}");
            }
            let mut names = Vec::new();
            keys(&answer, &mut names);
            for name in names {
                assert!(
                    ![
                        "command",
                        "commandline",
                        "arguments",
                        "account",
                        "user",
                        "username",
                        "domain",
                        "mac",
                        "ipv4",
                        "ipv6",
                        "addresses",
                        "connections",
                        "serial",
                        "environment",
                        "sessions",
                    ]
                    .contains(&name.to_lowercase().as_str()),
                    "{query:?} answers `{name}`"
                );
            }
        }
    }

    #[test]
    fn paths_write_the_users_folders_as_variables_and_mask_other_accounts_and_servers() {
        let fake = machine();
        let process = ask(&fake, Query::Process { pid: 100 }).unwrap();
        assert_eq!(process["path"], r"%LOCALAPPDATA%\Browser\browser.exe");
        let startup = ask(&fake, Query::Startup).unwrap();
        assert_eq!(
            startup["items"][0]["program"],
            r"%USERPROFILE%\Tool\tool.exe"
        );
        for (program, private) in [
            (r"\\192.0.2.44\software\viewer.exe", "192.0.2.44"),
            (
                r"\\?\UNC\ExampleServer\software\viewer.exe",
                "ExampleServer",
            ),
            (r"D:\Users\OtherPerson\viewer.exe", "OtherPerson"),
        ] {
            let mut fake = machine();
            fake.startup[0].path = Some(program.into());
            let snapshot = Arc::get_mut(fake.snapshot.as_mut().unwrap()).unwrap();
            let process = snapshot
                .processes
                .iter_mut()
                .find(|p| p.pid == 100)
                .unwrap();
            process.path = Some(program.into());
            for query in [Query::Startup, Query::Process { pid: 100 }] {
                let reply = ask(&fake, query).unwrap().to_string();
                assert!(reply.contains("viewer.exe"));
                assert!(!reply.contains(private), "{reply}");
            }
        }
    }

    #[test]
    fn overview_reports_measured_fields_and_null_for_uncollected_ones() {
        let fake = machine();
        let overview = ask(&fake, Query::Overview).unwrap();
        assert_eq!(overview["sampledAt"], iso(NOW - 500, 8 * 3600));
        assert_eq!(overview["sampleAgeSeconds"], 0.5);
        assert_eq!(overview["uptimeHours"], 1.);
        assert_eq!(overview["cpu"]["name"], "Example CPU");
        assert_eq!(overview["cpu"]["cores"], 8);
        assert_eq!(overview["cpu"]["logicalProcessors"], 16);
        assert_eq!(overview["cpu"]["usagePercent"], 37.5);
        assert_eq!(overview["cpu"]["kernelPercent"], 12.5);
        assert_eq!(overview["cpu"]["busiestLogicalProcessorPercent"], 80.);
        assert_eq!(overview["cpu"]["clockMHz"], 4200);
        assert_eq!(overview["cpu"]["packageCelsius"], 62.5);
        assert_eq!(overview["cpu"]["packageWatts"], 45.);
        assert_eq!(overview["cpu"]["thermalThrottling"], false);
        assert_eq!(overview["memory"]["totalMiB"], 16384.);
        assert_eq!(overview["memory"]["usedMiB"], 8192.);
        assert_eq!(overview["memory"]["availableMiB"], 8192.);
        assert_eq!(overview["memory"]["usedPercent"], 50.);
        assert_eq!(overview["memory"]["committedMiB"], 6144.);
        assert_eq!(overview["memory"]["commitLimitMiB"], 12288.);
        assert_eq!(overview["memory"]["cachedMiB"], 2048.);
        assert_eq!(overview["memory"]["hottestModuleCelsius"], Value::Null);
        let disk = &overview["disks"][0];
        assert_eq!(disk["model"], "Example SSD");
        assert_eq!(disk["volumes"], json!(["C:"]));
        assert_eq!(disk["bus"], "nvme");
        assert_eq!(disk["ssd"], true);
        assert_eq!(disk["removable"], false);
        assert_eq!(disk["sizeGiB"], 512.);
        assert_eq!(disk["activePercent"], 12.5);
        assert_eq!(disk["readKiBps"], 2.);
        assert_eq!(disk["writeKiBps"], 1.);
        assert_eq!(disk["responseMs"], 0.5);
        assert_eq!(disk["celsius"], 40.);
        // SMART raw details and volume space are not exposed here.
        assert!(disk.get("temperatureWarning").is_none());
        assert!(disk.get("volumeSpaces").is_none());
        let adapter = &overview["networkAdapters"][0];
        assert_eq!(adapter["name"], "Ethernet");
        assert_eq!(adapter["description"], "Example Ethernet");
        assert_eq!(adapter["kind"], "ethernet");
        assert_eq!(adapter["linkMbps"], 1000);
        assert_eq!(adapter["receiveKiBps"], 2.);
        assert_eq!(adapter["sendKiBps"], 1.);
        let gpu = &overview["gpus"][0];
        assert_eq!(gpu["name"], "Example GPU");
        assert_eq!(gpu["usagePercent"], 25.);
        assert_eq!(gpu["dedicatedUsedMiB"], 512.);
        assert_eq!(gpu["dedicatedTotalMiB"], 4096.);
        assert_eq!(gpu["sharedUsedMiB"], 64.);
        assert_eq!(gpu["celsius"], 55.);
        assert_eq!(gpu["hotspotCelsius"], Value::Null);
        assert_eq!(gpu["memoryCelsius"], Value::Null);
        // Watts come from board power, not the percent power budget.
        assert_eq!(gpu["watts"], 45.);
        assert_eq!(overview["npus"], Value::Null);
        let battery = &overview["batteries"][0];
        assert_eq!(battery["percent"], 75.);
        assert_eq!(battery["state"], "discharging");
        assert_eq!(battery["pluggedIn"], false);
        assert_eq!(overview["processes"]["count"], 5);
        assert_eq!(overview["processes"]["threads"], 42);
        assert_eq!(overview["processes"]["handles"], 420);
        assert_eq!(overview["perProcessNetwork"], false);
        assert_eq!(overview["suspectedLeaks"], Value::Null);
        assert_eq!(overview["history"]["recording"], false);
        assert_eq!(overview["history"]["from"], Value::Null);
        assert_eq!(overview["history"]["to"], Value::Null);
    }

    #[test]
    fn overview_reports_the_recorded_range_even_while_recording_is_off() {
        let dir = temp_dir("overview-range");
        let mut recorder = HistoryRecorder::new(dir.clone());
        record_constant_frame(
            &mut recorder,
            BASE,
            &snapshot_at(BASE, 10., vec![row(10, 4, "worker.exe", 20., 100)]),
        );
        close_window(&mut recorder, BASE + history::FRAME_MS);
        drop(recorder);
        let mut fake = machine();
        fake.history = Some(dir.clone());
        fake.recording = false;
        let overview = ask(&fake, Query::Overview).unwrap();
        assert_eq!(overview["history"]["recording"], false);
        assert_eq!(overview["history"]["from"], iso(BASE, 8 * 3600));
        assert_eq!(overview["history"]["to"], iso(BASE, 8 * 3600));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn processes_are_sorted_limited_filtered_and_grouped() {
        let fake = machine();
        let top = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 2,
                name: None,
                by_name: false,
            },
        )
        .unwrap();
        assert_eq!(top["matched"], 5);
        assert_eq!(top["shown"], 2);
        assert_eq!(top["processes"][0]["pid"], 100);
        assert_eq!(top["processes"][0]["cpuPercent"], 30.);
        assert_eq!(top["processes"][0]["memoryMiB"], 900.);
        assert_eq!(top["processes"][0]["diskReadKiBps"], 2.);
        assert_eq!(top["processes"][0]["diskWriteKiBps"], 1.);
        assert_eq!(top["processes"][0]["gpuPercent"], 5.);
        assert_eq!(top["processes"][0]["gpuMemoryMiB"], 64.);
        assert_eq!(top["processes"][0]["npuPercent"], Value::Null);
        assert!(top["processes"][0]["networkKiBps"].is_null());
        assert!(top["note"].is_string());
        assert!(top.get("flags").is_none());
        assert_eq!(top["processes"][0]["flags"], json!(["efficiencyMode"]));
        assert_eq!(top["processes"][1]["pid"], 200);

        let programs = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 10,
                name: Some("BROWSER".into()),
                by_name: true,
            },
        )
        .unwrap();
        assert_eq!(programs["groups"], 1);
        assert_eq!(programs["matched"], 3);
        assert_eq!(programs["programs"][0]["name"], "browser.exe");
        assert_eq!(programs["programs"][0]["processes"], 3);
        assert_eq!(programs["programs"][0]["cpuPercent"], 45.);
        assert_eq!(programs["programs"][0]["memoryMiB"], 1400.);
        assert_eq!(programs["programs"][0]["gpuMemoryMiB"], 64.);
        assert_eq!(programs["programs"][0]["npuPercent"], Value::Null);

        let memory = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Memory,
                limit: 10,
                name: None,
                by_name: true,
            },
        )
        .unwrap();
        assert_eq!(memory["programs"][0]["name"], "editor.exe");
        assert_eq!(memory["programs"][1]["name"], "browser.exe");
        assert_eq!(memory["programs"][0]["cpuPercent"], 20.);
        // Description is searched too.
        let described = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 10,
                name: Some("brow".into()),
                by_name: false,
            },
        )
        .unwrap();
        assert_eq!(described["matched"], 3);
    }

    #[test]
    fn process_sort_handles_disk_network_gpu_and_pending_rows() {
        let mut fake = machine();
        let snapshot = Arc::get_mut(fake.snapshot.as_mut().unwrap()).unwrap();
        snapshot.process_network = true;
        let mut pending = row(10, 4, "new.exe", 90., 900);
        pending.counters_pending = true;
        pending.gpu_dedicated = Some(0);
        pending.gpu_shared = Some(0);
        let mut sibling = row(11, 4, "mixed.exe", 50., 500);
        sibling.counters_pending = true;
        sibling.gpu_dedicated = Some(700 << 20);
        let mut measured = row(12, 4, "mixed.exe", 0., 20);
        measured.gpu = 5.;
        measured.disk_read = Some(2048);
        measured.net_received = Some(4096);
        measured.net_sent = Some(2048);
        measured.gpu_dedicated = Some(30 << 20);
        let mut idle = row(13, 4, "idle.exe", 0., 0);
        idle.disk_read = Some(0);
        idle.net_received = Some(0);
        idle.net_sent = Some(0);
        snapshot.processes = vec![pending, sibling, measured, idle];

        for (sort, expected) in [
            (ProcessSort::Cpu, "mixed.exe"),
            (ProcessSort::Memory, "mixed.exe"),
            (ProcessSort::Disk, "mixed.exe"),
            (ProcessSort::Network, "mixed.exe"),
            (ProcessSort::Gpu, "mixed.exe"),
        ] {
            let list = ask(
                &fake,
                Query::Processes {
                    sort,
                    limit: 4,
                    name: None,
                    by_name: false,
                },
            )
            .unwrap();
            assert_eq!(list["processes"][0]["name"], expected, "{sort:?}");
            // Pending rows are sorted after measured ones.
            let fresh = list["processes"]
                .as_array()
                .unwrap()
                .iter()
                .position(|p| p["name"] == "new.exe")
                .unwrap();
            assert_eq!(fresh, 2, "{sort:?}");
            assert_eq!(list["processes"][fresh]["cpuPercent"], Value::Null);
            assert_eq!(list["processes"][fresh]["memoryMiB"], Value::Null);
            assert_eq!(list["processes"][fresh]["gpuPercent"], Value::Null);
            assert_eq!(list["processes"][fresh]["gpuMemoryMiB"], Value::Null);
            assert!(list.get("note").is_none(), "{sort:?}");
        }
        let network = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Network,
                limit: 4,
                name: None,
                by_name: false,
            },
        )
        .unwrap();
        assert_eq!(network["processes"][0]["networkKiBps"], 6.);
        assert_eq!(network["processes"][1]["networkKiBps"], 0.);
        assert_eq!(network["processes"][2]["networkKiBps"], Value::Null);
        assert_eq!(network["processes"][3]["networkKiBps"], Value::Null);

        let groups = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Memory,
                limit: 10,
                name: None,
                by_name: true,
            },
        )
        .unwrap();
        let mixed = &groups["programs"][0];
        assert_eq!(mixed["name"], "mixed.exe");
        assert_eq!(mixed["processes"], 2);
        assert_eq!(mixed["cpuPercent"], 0.);
        assert_eq!(mixed["memoryMiB"], 20.);
        assert_eq!(mixed["gpuPercent"], 5.);
        assert_eq!(mixed["gpuMemoryMiB"], 30.);
    }

    #[test]
    fn a_process_reports_identity_usage_and_null_for_window_titles() {
        let fake = machine();
        let browser = ask(&fake, Query::Process { pid: 100 }).unwrap();
        assert_eq!(browser["name"], "browser.exe");
        assert_eq!(browser["description"], "Browser");
        assert_eq!(browser["company"], "Example Corp");
        assert_eq!(browser["version"], "1.2.3");
        assert_eq!(browser["path"], r"%LOCALAPPDATA%\Browser\browser.exe");
        assert_eq!(browser["startedAt"], iso(NOW - 60_000 + 100, 8 * 3600));
        assert_eq!(browser["parent"]["pid"], 4);
        assert_eq!(browser["parent"]["name"], "System");
        assert_eq!(browser["children"]["count"], 2);
        assert_eq!(browser["children"]["names"], json!(["browser.exe"]));
        assert_eq!(browser["session"], "user");
        assert_eq!(browser["architecture"], "x64");
        assert_eq!(browser["elevated"], false);
        assert_eq!(browser["signature"], "embedded");
        assert_eq!(browser["signer"], "Example Signer");
        assert_eq!(browser["ownsWindow"], true);
        assert_eq!(browser["windows"], Value::Null);
        assert_eq!(browser["windowsComponent"], false);
        assert_eq!(browser["suspended"], false);
        assert_eq!(browser["frozen"], false);
        assert_eq!(browser["efficiencyMode"], true);
        assert_eq!(browser["basePriority"], 8);
        assert_eq!(browser["cpuPercent"], 30.);
        assert_eq!(browser["cpuTimeSeconds"], 123.5);
        assert_eq!(browser["privateMemoryMiB"], 900.);
        assert_eq!(browser["workingSetMiB"], 950.);
        assert_eq!(browser["commitMiB"], 850.);
        assert_eq!(browser["ioReadKiBps"], 4.);
        assert_eq!(browser["ioWriteKiBps"], 2.);
        assert_eq!(browser["diskReadKiBps"], 2.);
        assert_eq!(browser["diskWriteKiBps"], 1.);
        assert!(browser["networkReceiveKiBps"].is_null());
        assert!(browser["networkSendKiBps"].is_null());
        assert_eq!(browser["gpuPercent"], 5.);
        assert_eq!(browser["gpuEngine"], "GPU 0 - 3D");
        assert_eq!(browser["gpuDedicatedMiB"], 64.);
        assert_eq!(browser["gpuSharedMiB"], 0.);
        assert_eq!(browser["npuPercent"], Value::Null);
        assert_eq!(browser["npuEngine"], Value::Null);
        assert_eq!(browser["threads"], 12);
        assert_eq!(browser["handles"], 120);
        assert_eq!(browser["suspectedLeak"], Value::Null);

        let system = ask(&fake, Query::Process { pid: 4 }).unwrap();
        assert_eq!(system["windowsComponent"], true);
        assert_eq!(system["session"], "services");
        assert_eq!(system["children"]["count"], 2);
        assert_eq!(
            system["children"]["names"],
            json!(["browser.exe", "editor.exe"])
        );
        assert_eq!(system["signature"], Value::Null);
        assert_eq!(system["signer"], Value::Null);

        let gone = ask(&fake, Query::Process { pid: 999 }).unwrap_err();
        assert_eq!(gone.0, Refusal::Unavailable);
    }

    #[test]
    fn process_identity_rules_ignore_reused_parents_and_verify_signatures() {
        let mut fake = machine();
        let snapshot = Arc::get_mut(fake.snapshot.as_mut().unwrap()).unwrap();
        let mut child = row(300, 301, "child.exe", 1., 1);
        child.create_time = NOW - 1000;
        let mut reused_parent = row(301, 4, "late.exe", 1., 1);
        reused_parent.create_time = NOW;
        let mut modified = row(302, 4, "modified.exe", 1., 1);
        modified.signature = Some(signature(SignatureState::Modified, Some("Claimed Signer")));
        let mut pending = row(303, 4, "pending.exe", 90., 900);
        pending.counters_pending = true;
        pending.signature = None;
        snapshot.processes = vec![child, reused_parent, modified, pending];

        let child = ask(&fake, Query::Process { pid: 300 }).unwrap();
        assert_eq!(child["parent"], Value::Null);
        let modified = ask(&fake, Query::Process { pid: 302 }).unwrap();
        assert_eq!(modified["signature"], "modified");
        assert_eq!(modified["signer"], Value::Null);
        let pending = ask(&fake, Query::Process { pid: 303 }).unwrap();
        assert_eq!(pending["cpuPercent"], Value::Null);
        assert_eq!(pending["memoryMiB"], Value::Null);
        assert_eq!(pending["session"], Value::Null);
        assert_eq!(pending["windowsComponent"], Value::Null);
        assert_eq!(pending["suspended"], Value::Null);
        assert_eq!(pending["efficiencyMode"], Value::Null);
        assert_eq!(pending["threads"], Value::Null);
        assert_eq!(pending["handles"], Value::Null);
        assert_eq!(pending["startedAt"], iso(NOW - 60_000 + 303, 8 * 3600));
    }

    #[test]
    fn network_use_is_told_only_when_measured_and_dated() {
        let mut fake = machine();
        let snapshot = Arc::get_mut(fake.snapshot.as_mut().unwrap()).unwrap();
        snapshot.process_network = true;
        let mut dated = row(10, 4, "dated.exe", 0., 0);
        dated.counters_pending = true;
        dated.net_received = Some(2048);
        dated.net_sent = Some(1024);
        let mut undated = row(11, 4, "undated.exe", 0., 0);
        undated.counters_pending = true;
        undated.create_time = -1;
        undated.net_received = Some(2048);
        undated.net_sent = Some(1024);
        let mut unmeasured = row(12, 4, "unmeasured.exe", 0., 0);
        unmeasured.create_time = NOW - 1000;
        snapshot.processes = vec![undated, dated, unmeasured];

        let read = |pid| ask(&fake, Query::Process { pid }).unwrap();
        assert_eq!(read(10)["networkReceiveKiBps"], 2.);
        assert_eq!(read(10)["networkSendKiBps"], 1.);
        assert!(read(11)["networkReceiveKiBps"].is_null());
        assert!(read(12)["networkReceiveKiBps"].is_null());

        let list = ask(
            &fake,
            Query::Processes {
                sort: ProcessSort::Network,
                limit: 3,
                name: None,
                by_name: false,
            },
        )
        .unwrap();
        let told: Vec<_> = (0..3)
            .map(|i| {
                (
                    list["processes"][i]["name"].clone(),
                    list["processes"][i]["networkKiBps"].clone(),
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                (json!("dated.exe"), json!(3.)),
                (json!("undated.exe"), Value::Null),
                (json!("unmeasured.exe"), Value::Null),
            ]
        );
    }

    #[test]
    fn client_names_strip_controls_fold_whitespace_and_bound_unicode() {
        let mut snapshot = Snapshot {
            seq: 0,
            timestamp: NOW,
            system: SystemStats::default(),
            hardware: Hardware::default(),
            processes: vec![
                row(100, 4, "Example.exe", 0., 0),
                row(101, 100, "goodgood.exe", 0., 0),
            ],
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        };
        let name = |s: &Snapshot| client_of(s, 101);
        let controls = "\0\u{85}\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}";
        let (left, right, wide) = ("程", "序", "界");
        snapshot.processes[0].description =
            Some(format!("  {left}{controls}{right}  \u{2003} Example  ").into());
        assert_eq!(name(&snapshot), Some(format!("{left}{right} Example")));
        snapshot.processes[0].description = Some(wide.repeat(64).into());
        assert_eq!(name(&snapshot).unwrap(), wide.repeat(64));
        snapshot.processes[0].description = Some(wide.repeat(65).into());
        assert_eq!(name(&snapshot).unwrap(), format!("{}…", wide.repeat(63)));
        snapshot.processes[0].description = Some(controls.into());
        assert_eq!(name(&snapshot).as_deref(), Some("Example.exe"));
        snapshot.processes[0].name = controls.into();
        assert_eq!(name(&snapshot), None);
    }

    #[test]
    fn the_client_is_the_bridges_parent_past_shells() {
        let mut snapshot = Snapshot {
            seq: 0,
            timestamp: NOW,
            system: SystemStats::default(),
            hardware: Hardware::default(),
            processes: Vec::new(),
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        };
        let mut client = row(300, 4, "Client.exe", 0., 0);
        client.description = Some("Example Client".into());
        snapshot.processes = vec![
            row(4, 0, "System", 0., 0),
            client,
            row(310, 300, "cmd.exe", 0., 0),
            row(320, 310, "goodgood.exe", 0., 0),
            row(330, 300, "goodgood.exe", 0., 0),
            row(340, 4, "editor.exe", 0., 0),
            row(350, 340, "goodgood.exe", 0., 0),
        ];
        for launcher in [
            "cmd.exe",
            "powershell.exe",
            "pwsh.exe",
            "conhost.exe",
            "bash.exe",
            "sh.exe",
        ] {
            snapshot.processes[2].name = launcher.into();
            assert_eq!(client_of(&snapshot, 320).as_deref(), Some("Example Client"));
        }
        assert_eq!(client_of(&snapshot, 330).as_deref(), Some("Example Client"));
        // No description: the name.
        assert_eq!(client_of(&snapshot, 350).as_deref(), Some("editor.exe"));
        // Not sampled yet.
        assert_eq!(client_of(&snapshot, 999), None);
        // A parent ID reused by a later process is not the parent.
        snapshot
            .processes
            .push(row(361, 370, "goodgood.exe", 0., 0));
        snapshot.processes.push(row(370, 4, "late.exe", 0., 0));
        assert_eq!(client_of(&snapshot, 361), None);
    }

    #[test]
    fn a_bridge_and_its_client_are_identified_only_for_that_start_time() {
        let mut snapshot = Snapshot {
            seq: 0,
            timestamp: NOW,
            system: SystemStats::default(),
            hardware: Hardware::default(),
            processes: Vec::new(),
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        };
        let mut client = row(300, 4, "Client.exe", 0., 0);
        client.description = Some("Example Client".into());
        snapshot.processes = vec![client, row(320, 300, "goodgood.exe", 0., 0)];
        let started = snapshot.processes[1].create_time;
        assert!(bridge_listed(&snapshot, 320, Some(started)));
        assert!(!bridge_listed(&snapshot, 320, Some(started + 1)));
        assert!(!bridge_listed(&snapshot, 320, None));
        assert_eq!(
            client_of_bridge(&snapshot, 320, Some(started)),
            Some((300, "Example Client".into()))
        );
        assert_eq!(client_of_bridge(&snapshot, 320, Some(started + 1)), None);
    }

    #[test]
    fn services_are_filtered_by_state_and_name_and_hide_paths_and_accounts() {
        let fake = machine();
        let running = ask(
            &fake,
            Query::Services {
                state: Some("running".into()),
                name: None,
                limit: 10,
            },
        )
        .unwrap();
        assert_eq!(running["total"], 2);
        assert_eq!(running["running"], 1);
        assert_eq!(running["matched"], 1);
        assert_eq!(running["services"][0]["name"], "Dnscache");
        assert_eq!(running["services"][0]["displayName"], "DNS Client");
        assert_eq!(running["services"][0]["kind"], "service");
        assert_eq!(running["services"][0]["startType"], "auto");
        assert_eq!(running["services"][0]["pid"], 1200);
        assert_eq!(running["services"][0]["sharedProcess"], true);
        assert_eq!(running["services"][0]["canStop"], true);
        assert!(running["services"][0].get("path").is_none());
        assert!(running["services"][0].get("account").is_none());

        let stopped = ask(
            &fake,
            Query::Services {
                state: Some("stopped".into()),
                name: Some("updater".into()),
                limit: 10,
            },
        )
        .unwrap();
        assert_eq!(stopped["matched"], 1);
        assert_eq!(stopped["services"][0]["name"], "ExampleUpdate");
        assert_eq!(stopped["services"][0]["pid"], Value::Null);
        let limited = ask(
            &fake,
            Query::Services {
                state: None,
                name: None,
                limit: 1,
            },
        )
        .unwrap();
        assert_eq!(limited["matched"], 2);
        assert_eq!(limited["services"].as_array().unwrap().len(), 1);

        let mut failing = machine();
        failing.services = Err("The service manager could not be opened.".into());
        assert_eq!(
            ask(
                &failing,
                Query::Services {
                    state: None,
                    name: None,
                    limit: 10
                }
            )
            .unwrap_err()
            .0,
            Refusal::Unavailable
        );
    }

    #[test]
    fn startup_items_hide_arguments_and_report_triggers_and_masking() {
        let fake = machine();
        let reply = ask(&fake, Query::Startup).unwrap();
        let item = &reply["items"][0];
        assert_eq!(item["name"], "Tool");
        assert_eq!(item["publisher"], "Example Publisher");
        assert_eq!(item["enabled"], true);
        assert_eq!(item["location"], "run");
        assert_eq!(item["triggers"], json!([{"kind": "logon", "time": null}]));
        assert_eq!(item["needsAdmin"], true);
        assert_eq!(item["programExists"], true);
        assert_eq!(item["program"], r"%USERPROFILE%\Tool\tool.exe");
        assert!(item.get("command").is_none());
        assert!(item.get("entry").is_none());
        assert!(item.get("allUsers").is_none());

        let mut fake = machine();
        fake.startup[0].location = "userTask";
        fake.startup[0].triggers = vec![
            TriggerInfo {
                kind: "daily",
                time: Some("09:00".into()),
            },
            TriggerInfo {
                kind: "boot",
                time: None,
            },
        ];
        for needs_admin in [false, true] {
            fake.startup[0].machine = needs_admin;
            let reply = ask(&fake, Query::Startup).unwrap();
            let item = &reply["items"][0];
            assert_eq!(item["needsAdmin"], needs_admin);
            assert_eq!(
                item["triggers"],
                json!([
                    {"kind": "daily", "time": "09:00"},
                    {"kind": "boot", "time": null}
                ])
            );
        }
    }

    #[test]
    fn what_is_not_there_yet_is_refused_as_unavailable() {
        let mut fake = machine();
        fake.services = Err("The service manager could not be opened.".into());
        assert_eq!(
            ask(
                &fake,
                Query::Services {
                    state: None,
                    name: None,
                    limit: 10
                }
            )
            .unwrap_err()
            .0,
            Refusal::Unavailable
        );
        // No history folder.
        for query in [
            Query::HistoryMetrics {
                from: NOW - 1000,
                to: NOW,
            },
            Query::HistorySeries {
                metrics: SeriesMetrics::Keys(vec!["cpu".into()]),
                from: NOW - 1000,
                to: NOW,
                points: 5,
            },
            Query::HistoryEvents {
                from: NOW - 1000,
                to: NOW,
                limit: 5,
            },
            Query::HistoryProcesses {
                from: NOW - 1000,
                to: NOW,
                sort: HistorySort::Cpu,
                limit: 5,
            },
            Query::ProcessHistory {
                pid: 100,
                metrics: vec![ProcessMetric::Cpu],
                from: NOW - 1000,
                to: NOW,
                points: 5,
            },
            Query::HistoryMoment { at: NOW, limit: 5 },
        ] {
            assert_eq!(ask(&fake, query).unwrap_err().0, Refusal::Unavailable);
        }
        // The overview still answers, without a recorded range.
        let overview = ask(&fake, Query::Overview).unwrap();
        assert_eq!(overview["history"]["recording"], false);
        assert!(overview["history"]["from"].is_null());
        fake.snapshot = None;
        assert_eq!(
            ask(&fake, Query::Overview).unwrap_err().0,
            Refusal::Unavailable
        );
        assert_eq!(
            ask(&fake, Query::Process { pid: 100 }).unwrap_err().0,
            Refusal::Unavailable
        );
        assert_eq!(
            ask(
                &fake,
                Query::Processes {
                    sort: ProcessSort::Cpu,
                    limit: 5,
                    name: None,
                    by_name: false
                }
            )
            .unwrap_err()
            .0,
            Refusal::Unavailable
        );
    }

    #[test]
    fn ranges_must_run_forward_and_stay_within_400_days() {
        let fake = machine();
        for (from, to) in [
            (NOW, NOW),
            (NOW, NOW - 1),
            (NOW - MAX_RANGE_MS - 1, NOW),
            (i64::MIN, i64::MAX),
            (i64::MIN + 1, i64::MAX - 1),
            (i64::MAX, i64::MIN),
        ] {
            assert_eq!(
                ask(&fake, Query::HistoryEvents { from, to, limit: 5 })
                    .unwrap_err()
                    .0,
                Refusal::Invalid
            );
            assert_eq!(
                ask(&fake, Query::HistoryMetrics { from, to })
                    .unwrap_err()
                    .0,
                Refusal::Invalid
            );
            assert_eq!(
                ask(
                    &fake,
                    Query::HistorySeries {
                        metrics: SeriesMetrics::Keys(vec!["cpu".into()]),
                        from,
                        to,
                        points: 5
                    }
                )
                .unwrap_err()
                .0,
                Refusal::Invalid
            );
            assert_eq!(
                ask(
                    &fake,
                    Query::HistoryProcesses {
                        from,
                        to,
                        sort: HistorySort::Cpu,
                        limit: 5
                    }
                )
                .unwrap_err()
                .0,
                Refusal::Invalid
            );
            assert_eq!(
                ask(
                    &fake,
                    Query::ProcessHistory {
                        pid: 1,
                        metrics: vec![ProcessMetric::Cpu],
                        from,
                        to,
                        points: 5
                    }
                )
                .unwrap_err()
                .0,
                Refusal::Invalid
            );
        }
        assert!(range(i64::MIN, i64::MIN + MAX_RANGE_MS).is_ok());
        assert!(range(i64::MAX - MAX_RANGE_MS, i64::MAX).is_ok());
    }

    #[test]
    fn history_metrics_list_supported_keys_and_availability() {
        let listed = recorded_answer(
            "metrics",
            Query::HistoryMetrics {
                from: BASE,
                to: BASE + history::FRAME_MS,
            },
            |recorder| {
                let mut worker = row(10, 4, "worker.exe", 20., 128);
                worker.io_read = 1024;
                worker.gpu = 5.;
                worker.net_sent = Some(512);
                worker.net_received = Some(512);
                let mut sample = snapshot_at(BASE, 10., vec![worker]);
                sample.hardware.batteries.push(battery_stats());
                record_constant_frame(recorder, BASE, &sample);
                close_window(recorder, BASE + history::FRAME_MS);
            },
        );
        let metrics = listed["metrics"].as_array().unwrap();
        assert_eq!(metrics.len(), 14);
        let keys: Vec<&str> = metrics
            .iter()
            .map(|metric| metric["key"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&"cpu"));
        assert!(keys.contains(&"cpuPeak"));
        assert!(keys.contains(&"memTotal"));
        assert!(keys.contains(&"batteryRate"));
        assert!(keys.contains(&"process.net"));
        assert!(
            !keys
                .iter()
                .any(|key| key.contains("npu") || key.contains("temp") || key.contains("nic"))
        );
        let cpu = metrics.iter().find(|m| m["key"] == "cpu").unwrap();
        assert_eq!(cpu["label"], "CPU");
        assert_eq!(cpu["unit"], "%");
        assert_eq!(cpu["group"], "system");
        assert_eq!(cpu["device"], Value::Null);
        assert_eq!(cpu["available"], true);
        assert_eq!(cpu["samples"], 1);
        assert_eq!(cpu["first"], iso(BASE, 8 * 3600));
        assert_eq!(cpu["last"], iso(BASE, 8 * 3600));
        for key in [
            "cpuPeak",
            "gpu",
            "memUsed",
            "memTotal",
            "disk",
            "net",
            "battery",
            "batteryRate",
            "process.cpu",
            "process.mem",
            "process.io",
            "process.gpu",
            "process.net",
        ] {
            let metric = metrics.iter().find(|m| m["key"] == key).unwrap();
            assert_eq!(metric["available"], true, "{key}");
        }
        let process_cpu = metrics.iter().find(|m| m["key"] == "process.cpu").unwrap();
        assert_eq!(process_cpu["group"], "process");

        let desktop = recorded_answer(
            "metrics-desktop",
            Query::HistoryMetrics {
                from: BASE,
                to: BASE + history::FRAME_MS,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, BASE + history::FRAME_MS);
            },
        );
        let metrics = desktop["metrics"].as_array().unwrap();
        let battery = metrics.iter().find(|m| m["key"] == "battery").unwrap();
        assert_eq!(battery["available"], false);
        assert_eq!(battery["samples"], 0);
        assert_eq!(battery["first"], Value::Null);
        assert_eq!(battery["last"], Value::Null);
        let process = metrics.iter().find(|m| m["key"] == "process.cpu").unwrap();
        assert_eq!(process["available"], false);
        assert_eq!(process["samples"], 0);

        let dir = temp_dir("metrics-empty");
        std::fs::create_dir_all(&dir).unwrap();
        let mut fake = machine();
        fake.history = Some(dir.clone());
        let empty = ask(
            &fake,
            Query::HistoryMetrics {
                from: BASE,
                to: BASE + history::FRAME_MS,
            },
        )
        .unwrap();
        assert!(
            empty["metrics"]
                .as_array()
                .unwrap()
                .iter()
                .all(|metric| metric["available"] == false)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_series_returns_recorded_columns_unknown_keys_and_gaps() {
        let from = BASE;
        let to = BASE + 2 * history::FRAME_MS;
        let scan_to = to - 1;
        let query = |metrics: SeriesMetrics, points| Query::HistorySeries {
            metrics,
            from,
            to: scan_to,
            points,
        };
        let series = recorded_answer(
            "series",
            query(
                SeriesMetrics::Keys(vec![
                    "cpu".into(),
                    "cpuPeak".into(),
                    "memUsed".into(),
                    "npu".into(),
                ]),
                2,
            ),
            |recorder| {
                let mut worker = row(10, 4, "worker.exe", 20., 128);
                worker.net_sent = Some(512);
                worker.net_received = Some(512);
                let first = snapshot_at(BASE, 10., vec![worker.clone()]);
                record_constant_frame(recorder, BASE, &first);
                let mut second = snapshot_at(BASE + history::FRAME_MS, 60., vec![worker]);
                second.system.mem_used = 12 << 30;
                record_constant_frame(recorder, BASE + history::FRAME_MS, &second);
                close_window(recorder, to);
            },
        );
        assert_eq!(series["bucketSeconds"], 5.);
        assert_eq!(
            series["at"],
            json!([iso(BASE, 8 * 3600), iso(BASE + history::FRAME_MS, 8 * 3600)])
        );
        assert_eq!(series["series"]["cpu"]["unit"], "%");
        assert_eq!(series["series"]["cpu"]["mean"], json!([10., 60.]));
        assert_eq!(series["series"]["cpu"]["max"], json!([10., 60.]));
        assert_eq!(series["series"]["cpuPeak"]["mean"], json!([10., 60.]));
        let mem = (8u64 << 30) as f64;
        let more = (12u64 << 30) as f64;
        assert_eq!(series["series"]["memUsed"]["mean"], json!([mem, more]));
        assert_eq!(series["notRecorded"], json!(["npu"]));
        assert!(series["series"].get("npu").is_none());
        assert_eq!(series["gaps"], json!([]));

        let refused = recorded_ask(
            "series-unknown",
            query(SeriesMetrics::Keys(vec!["npu".into()]), 2),
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, to);
            },
        )
        .unwrap_err();
        assert_eq!(refused.0, Refusal::Invalid);
        assert!(refused.1.starts_with("No such metrics in this range: npu"));
        assert!(refused.1.contains("list_history_metrics"));

        let nothing = recorded_ask(
            "series-nothing",
            query(SeriesMetrics::Keys(vec!["cpu".into()]), 2),
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, to);
            },
        );
        // The range includes the recorded frame, so this answers.
        assert!(nothing.is_ok());

        let empty = recorded_ask(
            "series-empty-range",
            Query::HistorySeries {
                metrics: SeriesMetrics::Keys(vec!["cpu".into()]),
                from: BASE + 100 * history::FRAME_MS,
                to: BASE + 101 * history::FRAME_MS,
                points: 5,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, to);
            },
        )
        .unwrap_err();
        assert_eq!(empty.0, Refusal::Unavailable);
        assert_eq!(empty.1, "Nothing was recorded in this range.");

        for (metrics, points, expected) in [
            (
                SeriesMetrics::Keys(vec!["cpu".into()]),
                0,
                "`points` is 1 to 200.",
            ),
            (
                SeriesMetrics::Keys(vec!["cpu".into()]),
                201,
                "`points` is 1 to 200.",
            ),
            (
                SeriesMetrics::Keys(Vec::new()),
                5,
                "Ask for one to eight metric keys.",
            ),
            (
                SeriesMetrics::Keys(vec!["cpu".into(); 9]),
                5,
                "Ask for one to eight metric keys.",
            ),
            (
                SeriesMetrics::Keys(vec![" ".into()]),
                5,
                "Provide a non-empty metric key.",
            ),
        ] {
            let refused = ask(&machine(), query(metrics, points)).unwrap_err();
            assert_eq!(refused, (Refusal::Invalid, expected.to_owned()));
        }

        let gapped = recorded_ask(
            "series-gap",
            Query::HistorySeries {
                metrics: SeriesMetrics::Keys(vec!["cpu".into()]),
                from: BASE,
                to: BASE + 2 * history::FRAME_MS,
                points: 3,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                let second = BASE + 2 * history::FRAME_MS;
                record_constant_frame(recorder, second, &snapshot_at(second, 10., Vec::new()));
                close_window(recorder, BASE + 3 * history::FRAME_MS);
            },
        )
        .unwrap();
        let gaps = gapped["gaps"].as_array().unwrap();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0]["from"], iso(BASE + history::FRAME_MS, 8 * 3600));
        assert_eq!(gaps[0]["to"], iso(BASE + 2 * history::FRAME_MS, 8 * 3600));
        assert_eq!(gaps[0]["reason"], "betweenFrames");
    }

    #[test]
    fn history_events_report_high_usage_and_gaps_without_claiming_not_running() {
        let from = BASE;
        let to = BASE + history::FRAME_MS - 1;
        let high = recorded_answer(
            "events-high",
            Query::HistoryEvents {
                from,
                to,
                limit: 20,
            },
            |recorder| {
                let mut hog = row(42, 4, "hog.exe", 90., 8192);
                hog.io_read = 10 << 20;
                hog.gpu = 80.;
                hog.net_sent = Some(4 << 20);
                hog.net_received = Some(4 << 20);
                let mut sample = snapshot_at(BASE, 95., vec![hog]);
                sample.system.mem_used = 15 << 30;
                let mut disk = disk_stats();
                disk.read = Some(60 << 20);
                disk.write = Some(0);
                sample.hardware.disks.push(disk);
                let mut nic = nic_stats();
                nic.rx = 7 << 20;
                nic.tx = 5 << 20;
                sample.hardware.nics.push(nic);
                let mut gpu = gpu_stats();
                gpu.util = 90.;
                sample.hardware.gpus.push(gpu);
                record_constant_frame(recorder, BASE, &sample);
                close_window(recorder, BASE + history::FRAME_MS);
            },
        );
        assert_eq!(high["found"], 5);
        assert_eq!(high["truncated"], false);
        assert_eq!(high["sampleIntervalMs"], history::FRAME_MS);
        let events = high["events"].as_array().unwrap();
        let by_resource = |name: &str| {
            events
                .iter()
                .find(|event| event["kind"] == "highUsage" && event["resource"] == name)
                .unwrap()
        };
        let cpu = by_resource("cpu");
        assert_eq!(cpu["unit"], "%");
        assert_eq!(cpu["peak"], 95.);
        assert_eq!(cpu["from"], iso(BASE, 8 * 3600));
        assert_eq!(cpu["peakAt"], iso(BASE, 8 * 3600));
        assert_eq!(cpu["topProgram"]["name"], "hog.exe");
        assert_eq!(cpu["topProgram"]["sharePercent"], round1(90. / 95. * 100.));
        let memory = by_resource("memory");
        assert_eq!(memory["unit"], "%");
        assert_eq!(memory["peak"], round1(15. / 16. * 100.));
        assert_eq!(
            memory["topProgram"]["sharePercent"],
            round1(50. / (15. / 16. * 100.) * 100.)
        );
        let gpu = by_resource("gpu");
        assert_eq!(gpu["peak"], 90.);
        assert_eq!(gpu["topProgram"]["sharePercent"], round1(80. / 90. * 100.));
        let disk = by_resource("disk");
        assert_eq!(disk["unit"], "KiB/s");
        assert_eq!(disk["peak"], kibps((60 << 20) as f64));
        assert_eq!(disk["topProgram"]["sharePercent"], round1(10. / 60. * 100.));
        let network = by_resource("network");
        assert_eq!(network["unit"], "KiB/s");
        assert_eq!(network["peak"], kibps((12 << 20) as f64));
        assert_eq!(
            network["topProgram"]["sharePercent"],
            round1(8. / 12. * 100.)
        );

        let limited = recorded_answer(
            "events-limit",
            Query::HistoryEvents { from, to, limit: 2 },
            |recorder| {
                let mut sample = snapshot_at(BASE, 95., Vec::new());
                sample.system.mem_used = 15 << 30;
                record_constant_frame(recorder, BASE, &sample);
                close_window(recorder, BASE + history::FRAME_MS);
            },
        );
        assert_eq!(limited["found"], 2);
        assert_eq!(limited["truncated"], false);
        assert_eq!(limited["events"].as_array().unwrap().len(), 2);

        let gapped = recorded_answer(
            "events-gap",
            Query::HistoryEvents {
                from: BASE,
                to: BASE + 2 * history::FRAME_MS,
                limit: 20,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                let second = BASE + 2 * history::FRAME_MS;
                record_constant_frame(recorder, second, &snapshot_at(second, 10., Vec::new()));
                close_window(recorder, BASE + 3 * history::FRAME_MS);
            },
        );
        assert_eq!(gapped["found"], 1);
        let gap = &gapped["events"][0];
        assert_eq!(gap["kind"], "notRecorded");
        assert_eq!(gap["from"], iso(BASE + history::FRAME_MS, 8 * 3600));
        assert_eq!(gap["to"], iso(BASE + 2 * history::FRAME_MS, 8 * 3600));
        assert_eq!(gap["reason"], "betweenFrames");
        assert_eq!(gap["missingFrames"], 1);

        let dir = temp_dir("events-empty");
        std::fs::create_dir_all(&dir).unwrap();
        let mut fake = machine();
        fake.history = Some(dir.clone());
        let empty = ask(
            &fake,
            Query::HistoryEvents {
                from: BASE,
                to: BASE + 3 * history::FRAME_MS - 1,
                limit: 10,
            },
        )
        .unwrap();
        assert_eq!(empty["found"], 1);
        let gap = &empty["events"][0];
        assert_eq!(gap["kind"], "notRecorded");
        assert_eq!(gap["reason"], "noFrames");
        assert_eq!(gap["missingFrames"], 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_processes_rank_and_map_recorded_metrics() {
        let from = BASE;
        let to = BASE + history::FRAME_MS;
        let query = |sort: HistorySort, limit: usize| Query::HistoryProcesses {
            from,
            to,
            sort,
            limit,
        };
        let names = |value: &Value| -> Vec<String> {
            value["processes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["name"].as_str().unwrap().to_owned())
                .collect()
        };
        let record = |recorder: &mut HistoryRecorder| {
            for (index, spike_cpu) in [10., 95.].into_iter().enumerate() {
                let slot = BASE + index as i64 * history::FRAME_MS;
                let mut steady = row(1, 0, "steady.exe", 70., 1);
                steady.create_time = 100;
                steady.io_read = 1 << 20;
                steady.net_sent = Some(1 << 19);
                steady.net_received = Some(1 << 19);
                steady.gpu = 5.;
                let mut spike = row(2, 0, "spike.exe", spike_cpu, 4);
                spike.create_time = 200;
                spike.io_read = 2 << 20;
                spike.gpu = 20.;
                let mut torrent = row(3, 0, "torrent.exe", 30., 2);
                torrent.create_time = 300;
                torrent.io_read = 10;
                torrent.net_sent = Some(2 << 21);
                torrent.net_received = Some(2 << 21);
                torrent.gpu = 1.;
                record_constant_frame(
                    recorder,
                    slot,
                    &snapshot_at(slot, 10., vec![steady, spike, torrent]),
                );
            }
            close_window(recorder, BASE + 2 * history::FRAME_MS);
        };
        for (sort, expected) in [
            (
                HistorySort::Cpu,
                vec!["steady.exe", "spike.exe", "torrent.exe"],
            ),
            (
                HistorySort::Memory,
                vec!["spike.exe", "torrent.exe", "steady.exe"],
            ),
            (
                HistorySort::Disk,
                vec!["spike.exe", "steady.exe", "torrent.exe"],
            ),
            (
                HistorySort::Network,
                vec!["torrent.exe", "steady.exe", "spike.exe"],
            ),
            (
                HistorySort::Gpu,
                vec!["spike.exe", "steady.exe", "torrent.exe"],
            ),
        ] {
            let tag = format!("processes-{sort:?}");
            let result = recorded_answer(&tag, query(sort, 10), record);
            assert_eq!(names(&result), expected, "{sort:?}");
            assert_eq!(result["recordedSeconds"], 10);
            assert_eq!(result["sortedBy"], json!(sort));
            assert_eq!(result["listed"], 3);
            assert!(result["note"].is_string());
        }
        let table = recorded_answer("processes-row", query(HistorySort::Cpu, 10), record);
        let steady = table["processes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "steady.exe")
            .unwrap();
        assert_eq!(steady["pid"], 1);
        assert_eq!(steady["startedAt"], iso(100, 8 * 3600));
        assert_eq!(steady["cpuAveragePercent"], 70.);
        assert_eq!(steady["cpuPeakPercent"], 70.);
        assert_eq!(steady["memoryPeakMiB"], 1.);
        assert_eq!(steady["diskReadMiB"], Value::Null);
        assert_eq!(steady["diskWriteMiB"], Value::Null);
        assert_eq!(steady["diskMiB"], 10.);
        assert_eq!(steady["networkMiB"], 10.);
        assert_eq!(steady["gpuAveragePercent"], 5.);
        assert_eq!(steady["npuAveragePercent"], Value::Null);
        assert_eq!(steady["gpuMemoryPeakMiB"], Value::Null);
        assert_eq!(steady["firstSeen"], iso(BASE, 8 * 3600));
        assert_eq!(steady["lastSeen"], iso(BASE + history::FRAME_MS, 8 * 3600));
        let spike = table["processes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "spike.exe")
            .unwrap();
        assert_eq!(spike["cpuAveragePercent"], 52.5);
        assert_eq!(spike["cpuPeakPercent"], 95.);
        assert_eq!(spike["networkMiB"], Value::Null);
        let limited = recorded_answer("processes-limit", query(HistorySort::Cpu, 1), record);
        assert_eq!(limited["listed"], 3);
        assert_eq!(limited["processes"].as_array().unwrap().len(), 1);

        let reused = recorded_answer("processes-reuse", query(HistorySort::Cpu, 10), |recorder| {
            for (index, created) in [100i64, 200].into_iter().enumerate() {
                let slot = BASE + index as i64 * history::FRAME_MS;
                let mut process = row(10, 0, "app.exe", if index == 0 { 20. } else { 80. }, 1);
                process.create_time = created;
                record_constant_frame(recorder, slot, &snapshot_at(slot, 10., vec![process]));
            }
            close_window(recorder, BASE + 2 * history::FRAME_MS);
        });
        assert_eq!(reused["listed"], 2);
        assert_eq!(reused["processes"][0]["startedAt"], iso(200, 8 * 3600));
        assert_eq!(reused["processes"][1]["startedAt"], iso(100, 8 * 3600));
    }

    fn follow(pid: u32, metrics: &[ProcessMetric], from: i64, points: usize) -> Query {
        Query::ProcessHistory {
            pid,
            metrics: metrics.to_vec(),
            from,
            to: BASE + 4 * history::FRAME_MS,
            points,
        }
    }

    #[test]
    fn one_process_history_follows_recorded_values_and_nulls_gaps() {
        let from = BASE;
        let to = BASE + 4 * history::FRAME_MS;
        let result = recorded_answer(
            "follow",
            Query::ProcessHistory {
                pid: 7,
                metrics: vec![
                    ProcessMetric::Memory,
                    ProcessMetric::Cpu,
                    ProcessMetric::Disk,
                    ProcessMetric::Network,
                    ProcessMetric::Gpu,
                ],
                from,
                to,
                points: 4,
            },
            |recorder| {
                for index in 0..4u64 {
                    let slot = BASE + index as i64 * history::FRAME_MS;
                    let mut processes = vec![{
                        let mut other = row(8, 0, "other.exe", 50., 900);
                        other.create_time = 600;
                        other
                    }];
                    if index != 2 {
                        let mut process =
                            row(7, 0, "grows.exe", 2. * index as f32, 100 * (index + 1));
                        process.create_time = 500;
                        process.io_read = 2048;
                        process.net_sent = Some(1024);
                        process.net_received = Some(1024);
                        process.gpu = index as f32;
                        processes.push(process);
                    }
                    record_constant_frame(recorder, slot, &snapshot_at(slot, 10., processes));
                }
                close_window(recorder, BASE + 5 * history::FRAME_MS);
            },
        );
        assert_eq!(result["recordedSeconds"], 20);
        assert_eq!(result["bucketSeconds"], 5.);
        assert_eq!(
            result["at"],
            json!([
                iso(BASE, 8 * 3600),
                iso(BASE + history::FRAME_MS, 8 * 3600),
                iso(BASE + 2 * history::FRAME_MS, 8 * 3600),
                iso(BASE + 3 * history::FRAME_MS, 8 * 3600),
            ])
        );
        assert_eq!(result["found"], 1);
        let process = &result["processes"][0];
        assert_eq!(process["name"], "grows.exe");
        assert_eq!(process["pid"], 7);
        assert_eq!(process["startedAt"], iso(500, 8 * 3600));
        assert_eq!(process["cpuAveragePercent"], round1((0. + 2. + 6.) / 3.));
        assert_eq!(process["cpuPeakPercent"], 6.);
        assert_eq!(process["memoryPeakMiB"], 400.);
        assert_eq!(process["npuAveragePercent"], Value::Null);
        assert_eq!(process["gpuMemoryPeakMiB"], Value::Null);
        assert_eq!(
            process["series"],
            json!({
                "memoryMiB": [100., 200., null, 400.],
                "cpuPercent": [0., 2., null, 6.],
                "diskKiBps": [2., 2., null, 2.],
                "networkKiBps": [2., 2., null, 2.],
                "gpuPercent": [0., 1., null, 3.],
            })
        );
        assert!(result["note"].as_str().unwrap().contains("GoodGood"));

        let unseen = recorded_ask(
            "follow-unseen",
            Query::ProcessHistory {
                pid: 7,
                metrics: vec![ProcessMetric::Cpu],
                from,
                to: BASE + 2 * history::FRAME_MS,
                points: 2,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, BASE + history::FRAME_MS);
            },
        )
        .unwrap_err();
        assert_eq!(unseen.0, Refusal::Unavailable);
        assert!(unseen.1.starts_with("Process 7 is not"), "{}", unseen.1);

        let empty = recorded_ask(
            "follow-empty",
            Query::ProcessHistory {
                pid: 7,
                metrics: vec![ProcessMetric::Cpu],
                from: BASE + 100 * history::FRAME_MS,
                to: BASE + 102 * history::FRAME_MS,
                points: 2,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, BASE + history::FRAME_MS);
            },
        )
        .unwrap_err();
        assert_eq!(empty.0, Refusal::Unavailable);
        assert_eq!(empty.1, "Nothing was recorded in this range.");

        for (metrics, points, message) in [
            (Vec::new(), 2, "Ask for one to five metrics."),
            (
                vec![
                    ProcessMetric::Cpu,
                    ProcessMetric::Cpu,
                    ProcessMetric::Cpu,
                    ProcessMetric::Cpu,
                    ProcessMetric::Cpu,
                    ProcessMetric::Cpu,
                ],
                2,
                "Ask for one to five metrics.",
            ),
            (vec![ProcessMetric::Cpu], 0, "`points` is 1 to 200."),
            (vec![ProcessMetric::Cpu], 201, "`points` is 1 to 200."),
        ] {
            let refused = recorded_ask(
                "follow-invalid",
                follow(7, &metrics, from, points),
                |recorder| {
                    record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                    close_window(recorder, BASE + history::FRAME_MS);
                },
            )
            .unwrap_err();
            assert_eq!(refused, (Refusal::Invalid, message.to_owned()));
        }
    }

    #[test]
    fn a_reused_process_id_is_told_apart_newest_first_with_a_cap() {
        let from = BASE;
        let reused = recorded_answer(
            "follow-reused",
            Query::ProcessHistory {
                pid: 7,
                metrics: vec![ProcessMetric::Memory],
                from,
                to: BASE + 2 * history::FRAME_MS,
                points: 2,
            },
            |recorder| {
                for (index, created) in [100i64, 200].into_iter().enumerate() {
                    let slot = BASE + index as i64 * history::FRAME_MS;
                    let mut process = row(7, 0, "same.exe", 5., 100 * (index as u64 + 1));
                    process.create_time = created;
                    record_constant_frame(recorder, slot, &snapshot_at(slot, 10., vec![process]));
                }
                close_window(recorder, BASE + 2 * history::FRAME_MS);
            },
        );
        assert_eq!(reused["found"], 2);
        let told: Vec<_> = reused["processes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["startedAt"].clone(), p["series"]["memoryMiB"].clone()))
            .collect();
        assert_eq!(
            told,
            [
                (json!(iso(200, 8 * 3600)), json!([null, 200.])),
                (json!(iso(100, 8 * 3600)), json!([100., null])),
            ]
        );

        let capped = recorded_answer(
            "follow-many",
            Query::ProcessHistory {
                pid: 7,
                metrics: vec![ProcessMetric::Cpu],
                from,
                to: BASE + 6 * history::FRAME_MS,
                points: 6,
            },
            |recorder| {
                for index in 0..6 {
                    let slot = BASE + index * history::FRAME_MS;
                    let mut process = row(7, 0, "same.exe", 5., 1);
                    process.create_time = 100 * (index + 1);
                    record_constant_frame(recorder, slot, &snapshot_at(slot, 10., vec![process]));
                }
                close_window(recorder, BASE + 6 * history::FRAME_MS);
            },
        );
        assert_eq!(capped["found"], 6);
        let processes = capped["processes"].as_array().unwrap();
        assert_eq!(processes.len(), MAX_REUSED);
        assert_eq!(processes[0]["startedAt"], iso(600, 8 * 3600));
        assert_eq!(processes[4]["startedAt"], iso(200, 8 * 3600));
    }

    #[test]
    fn history_moment_reports_system_and_highest_cpu_processes() {
        let moment = recorded_answer(
            "moment",
            Query::HistoryMoment {
                at: BASE + 1000,
                limit: 1,
            },
            |recorder| {
                let mut high = row(20, 4, "high.exe", 70., 200);
                high.create_time = 1000;
                high.io_read = 2048;
                high.net_sent = Some(1024);
                high.net_received = Some(1024);
                let mut low = row(21, 4, "low.exe", 10., 100);
                low.create_time = 2000;
                let mut sample = snapshot_at(BASE, 30., vec![low, high]);
                sample.hardware.batteries.push(battery_stats());
                record_constant_frame(recorder, BASE, &sample);
                close_window(recorder, BASE + history::FRAME_MS);
            },
        );
        assert_eq!(moment["at"], iso(BASE, 8 * 3600));
        assert_eq!(moment["spanSeconds"], 5.);
        assert_eq!(moment["system"]["cpu"], 30.);
        assert_eq!(moment["system"]["cpuPeak"], 30.);
        assert_eq!(moment["system"]["gpu"], 0.);
        assert_eq!(moment["system"]["memUsed"], (8u64 << 30) as f64);
        assert_eq!(moment["system"]["memTotal"], (16u64 << 30) as f64);
        assert_eq!(moment["system"]["disk"], 0.);
        assert_eq!(moment["system"]["net"], 0.);
        assert_eq!(moment["system"]["battery"], 75.);
        assert_eq!(moment["system"]["batteryRate"], -12000.);
        let processes = moment["processes"].as_array().unwrap();
        assert_eq!(processes.len(), 1);
        let first = &processes[0];
        assert_eq!(first["name"], "high.exe");
        assert_eq!(first["pid"], 20);
        assert_eq!(first["startedAt"], iso(1000, 8 * 3600));
        assert_eq!(first["cpuPercent"], 70.);
        assert_eq!(first["memoryMiB"], 200.);
        assert_eq!(first["gpuPercent"], 0.);
        assert_eq!(first["npuPercent"], Value::Null);
        assert_eq!(first["diskReadKiBps"], Value::Null);
        assert_eq!(first["diskWriteKiBps"], Value::Null);
        assert_eq!(first["ioKiBps"], 2.);
        assert_eq!(first["networkKiBps"], 2.);
        assert_eq!(moment["mostProcesses"], Value::Null);
        assert_eq!(moment["programCount"], Value::Null);

        // Nothing within a minute of the moment.
        let none = recorded_ask(
            "moment-none",
            Query::HistoryMoment {
                at: BASE + 600_000,
                limit: 5,
            },
            |recorder| {
                record_constant_frame(recorder, BASE, &snapshot_at(BASE, 10., Vec::new()));
                close_window(recorder, BASE + history::FRAME_MS);
            },
        )
        .unwrap_err();
        assert_eq!(none.0, Refusal::Unavailable);
        assert_eq!(none.1, "Nothing was recorded at that time.");

        let dir = temp_dir("moment-empty");
        std::fs::create_dir_all(&dir).unwrap();
        let mut fake = machine();
        fake.history = Some(dir.clone());
        let empty = ask(&fake, Query::HistoryMoment { at: BASE, limit: 5 }).unwrap_err();
        assert_eq!(empty.0, Refusal::Unavailable);
        assert_eq!(empty.1, "Nothing was recorded at that time.");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
