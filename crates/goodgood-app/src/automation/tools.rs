//! The tools an AI client sees, and how their arguments become a `Query`.
//!
//! Descriptions and messages are written for the model, in English, like log
//! text: they are not interface text and do not go through `locales/`. The
//! tools carry no `title` (clients show it to the user) for the same reason.
//!
//! The resource names follow what GoodGood measures. GoodGood has no NPU
//! data, so `npu` is not among the choices and the schemas do not offer it.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::format::parse_time;
use super::protocol::{
    ACTION_REASON_MAX, ActionPriority, HardwareSection, HistorySort, ProcessAction, ProcessMetric,
    ProcessSort, Query, SeriesMetrics,
};
use crate::traffic::ai::{MAX_CHARS, MAX_LIMIT, TrafficScope};

const DAY_MS: i64 = 24 * 3600 * 1000;

struct Tool {
    name: &'static str,
    description: &'static str,
    /// Each argument: name, JSON Schema.
    arguments: fn() -> Vec<(&'static str, Value)>,
    required: &'static [&'static str],
}

fn time_argument(what: &str) -> Value {
    json!({
        "type": "string",
        "description": format!("{what}: ISO 8601 date and time, e.g. 2026-12-04T14:30:00+08:00. Without an offset it is the computer's local time; \"now\" is the current time."),
    })
}

fn limit_argument(default: usize, max: usize) -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "maximum": max,
        "description": format!("How many to return; {default} when left out."),
    })
}

fn range_arguments() -> Vec<(&'static str, Value)> {
    vec![
        (
            "from",
            time_argument("Start of the range; 24 hours before `to` when left out"),
        ),
        ("to", time_argument("End of the range; now when left out")),
    ]
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "get_overview",
        description: "Current state of this Windows computer as GoodGood measures it: CPU, memory, disks, network adapters, GPUs, batteries, process counts, and the time range of recorded history. Call it first: it also gives the computer's current local time, which the history tools take times in.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_hardware",
        description: "Hardware details from GoodGood's latest sample: CPU topology, clocks, sensors (temperature, power, throttling limits, fans), memory, GPUs, disks with volume space, network adapters, batteries and the Windows system. `section` picks one part; leave it out for all. Every section and sensor group carries its sample time and age. A sensor state is given apart from a reading: null is not measured, while 0 is a measured zero. Power in watts is kept apart from a percent of a power budget. Serial numbers, SMART data, MAC addresses and IP addresses are left out, and fields GoodGood does not collect are null.",
        arguments: || {
            vec![(
                "section",
                json!({"type": "string", "enum": ["cpu", "memory", "gpu", "disk", "network", "battery", "system"], "description": "One section to return; every section when left out."}),
            )]
        },
        required: &[],
    },
    Tool {
        name: "list_processes",
        description: "Running processes from GoodGood's latest sample, sorted by the use of one resource, highest first. CPU is percent of the whole machine; memory is the private working set. byName adds up the processes of each program (for example every chrome.exe). Filters by name, path, PID and parent PID combine, and offset pages through more than 100 matches; matched and total count every match and nextOffset gives the next page's offset or null. null means not measured, as for a process that has just started.",
        arguments: || {
            vec![
                (
                    "sortBy",
                    json!({"type": "string", "enum": ["cpu", "memory", "disk", "network", "gpu"], "description": "The resource to sort by; cpu when left out."}),
                ),
                ("limit", limit_argument(15, 100)),
                (
                    "nameContains",
                    json!({"type": "string", "description": "Only processes whose executable name or description contains this text, ignoring case."}),
                ),
                (
                    "byName",
                    json!({"type": "boolean", "description": "One row per executable name, adding up its processes; false when left out."}),
                ),
                (
                    "pathContains",
                    json!({"type": "string", "description": "Only processes whose executable path contains this text, ignoring case, as the path is on disk (not the masked path in the answer)."}),
                ),
                (
                    "pid",
                    json!({"type": "integer", "minimum": 0, "description": "Only the process with this process ID."}),
                ),
                (
                    "parentPid",
                    json!({"type": "integer", "minimum": 0, "description": "Only child processes of this parent process ID."}),
                ),
                (
                    "offset",
                    json!({"type": "integer", "minimum": 0, "description": "How many matches to skip before returning this page; 0 when left out."}),
                ),
            ]
        },
        required: &[],
    },
    Tool {
        name: "get_process",
        description: "Details of one running process by its PID: path, publisher, version and digital signature, parent and children, CPU (user and kernel time), memory (working set, commit, peak working set, virtual size), disk, network and GPU use, page faults, I/O totals and priorities, memory priority, threads, handles, and whether it is elevated, suspended or in efficiency mode. null means not known or not measured, as for a process that has just started, or not collected (context switches, per-process pool and power, I/O operation counts and loaded modules).",
        arguments: || {
            vec![(
                "pid",
                json!({"type": "integer", "minimum": 0, "description": "Process ID, as list_processes gives it."}),
            )]
        },
        required: &["pid"],
    },
    Tool {
        name: "list_history_metrics",
        description: "The metrics GoodGood recorded in its history over a time range, with the keys get_history_series takes and their units.",
        arguments: range_arguments,
        required: &[],
    },
    Tool {
        name: "get_history_series",
        description: "Means and maxima over at most `points` buckets for up to eight metric keys from list_history_metrics, such as cpu, cpuPeak, gpu, memUsed, disk, net, battery or batteryRate. Periods with no recordings are left out. list_history_metrics gives the keys and their units.",
        arguments: || {
            let mut arguments = vec![
                (
                    "keys",
                    json!({"type": "array", "items": {"type": "string", "minLength": 1}, "minItems": 1, "maxItems": 8, "description": "Metric keys from list_history_metrics."}),
                ),
                (
                    "points",
                    json!({"type": "integer", "minimum": 1, "maximum": 200, "description": "Most buckets to return; 60 when left out."}),
                ),
            ];
            arguments.extend(range_arguments());
            arguments
        },
        required: &["keys"],
    },
    Tool {
        name: "find_history_events",
        description: "Periods in the recorded history of high CPU, memory, GPU, disk or network use, newest first, each with its peak and the program that used the most; also the periods with nothing recorded.",
        arguments: || {
            let mut arguments = range_arguments();
            arguments.push(("limit", limit_argument(20, 50)));
            arguments
        },
        required: &[],
    },
    Tool {
        name: "get_history_processes",
        description: "Processes over a recorded time range, ranked by average CPU, peak memory, disk or network totals, or average GPU use.",
        arguments: || {
            let mut arguments = range_arguments();
            arguments.push((
                "sortBy",
                json!({"type": "string", "enum": ["cpu", "memory", "disk", "network", "gpu"], "description": "The ranking; cpu (average) when left out."}),
            ));
            arguments.push(("limit", limit_argument(15, 100)));
            arguments
        },
        required: &[],
    },
    Tool {
        name: "get_process_history",
        description: "How one process's CPU, memory, disk, network or GPU use changed over a recorded time range, for example whether its memory keeps growing. Takes the PID from list_processes or get_history_processes, also of a process that has ended. A PID that Windows used again gives one entry for each process; createTime (and name) selects one instance as startedAt and the name gave it. An empty range with no recordings and a range whose recordings omit the process are told apart by their errors.",
        arguments: || {
            let mut arguments = vec![
                (
                    "pid",
                    json!({"type": "integer", "minimum": 0, "description": "Process ID."}),
                ),
                (
                    "createTime",
                    time_argument(
                        "Creation time of one process instance, as startedAt gives it; narrows a reused PID",
                    ),
                ),
                (
                    "name",
                    json!({"type": "string", "description": "Executable name of one process instance, as list_processes gives it."}),
                ),
                (
                    "metrics",
                    json!({"type": "array", "items": {"type": "string", "enum": ["cpu", "memory", "disk", "network", "gpu"]}, "minItems": 1, "maxItems": 5, "description": "What to follow; cpu and memory when left out."}),
                ),
                (
                    "points",
                    json!({"type": "integer", "minimum": 1, "maximum": 200, "description": "Most buckets to return; 60 when left out."}),
                ),
            ];
            arguments.extend(range_arguments());
            arguments
        },
        required: &["pid"],
    },
    Tool {
        name: "get_history_moment",
        description: "What GoodGood recorded at one moment: the system's readings and the processes using the most CPU then.",
        arguments: || {
            vec![
                ("at", time_argument("The moment")),
                ("limit", limit_argument(15, 100)),
            ]
        },
        required: &["at"],
    },
    Tool {
        name: "list_services",
        description: "Windows services with their state, start type and process ID.",
        arguments: || {
            vec![
                (
                    "state",
                    json!({"type": "string", "enum": ["running", "stopped", "all"], "description": "Which services; all when left out."}),
                ),
                (
                    "nameContains",
                    json!({"type": "string", "description": "Only services whose name or display name contains this text, ignoring case."}),
                ),
                ("limit", limit_argument(50, 300)),
            ]
        },
        required: &[],
    },
    Tool {
        name: "list_startup_items",
        description: "Programs set to start at sign-in or boot, and scheduled tasks that run at set times: whether each is enabled, what starts a scheduled task (triggers: boot, logon, time, daily, weekly, monthly), and whether changing it applies to all users and requires administrator rights. Scheduled tasks carry their task name (taskName) and stay separate even when they run the same executable.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "get_traffic_diagnosis",
        description: "Diagnosis of the traffic captured by GoodGood's local HTTP(S) capture proxy, from what is already in memory: findings (failed connections or TLS, repeated 5xx, slow responses, expiring certificates, user rules) with severity, certainty and evidence request IDs, host health with latency percentiles and error rates, coverage and limits. Only traffic that went through the proxy is seen; bodies, headers, cookies and sensitive query values are left out. Read-only; does not start the proxy or sample again. Empty when the proxy stopped or captured nothing, with the reason.",
        arguments: Vec::new,
        required: &[],
    },
    Tool {
        name: "list_traffic_requests",
        description: "Request metadata from the traffic captured by GoodGood's local HTTP(S) capture proxy: time, method, masked URL and path, host, status, elapsed milliseconds, error code, finish state, WebSocket flag, sizes and per-stage timings. No bodies, headers, cookies or sensitive query values. Filters combine; offset pages through more than `limit` matches. Read-only; does not sample again.",
        arguments: || {
            vec![
                (
                    "hostContains",
                    json!({"type": "string", "description": "Only requests whose host contains this text, ignoring case."}),
                ),
                (
                    "method",
                    json!({"type": "string", "description": "Only requests with this HTTP method, ignoring case."}),
                ),
                (
                    "status",
                    json!({"type": "integer", "minimum": 100, "maximum": 599, "description": "Only requests with this HTTP status code."}),
                ),
                (
                    "onlyErrors",
                    json!({"type": "boolean", "description": "Only failed requests and HTTP 5xx responses; false when left out."}),
                ),
                ("limit", limit_argument(50, 200)),
                (
                    "offset",
                    json!({"type": "integer", "minimum": 0, "description": "How many matches to skip before returning this page; 0 when left out."}),
                ),
            ]
        },
        required: &[],
    },
    Tool {
        name: "get_traffic_flow",
        description: "One flow captured by GoodGood's local HTTP(S) capture proxy, read with explicit scopes: metadata (time, method, host, status, elapsed milliseconds, error code, sizes and timings), pathQuery (masked URL and path), headers, requestBody, responseBody, sse (server-sent events) and wsFrames (WebSocket frames). The default scopes are metadata and pathQuery. Sensitive header values, sensitive query parameters and sensitive body fields are masked; raw values are returned only with includeSensitive true. Every page has an item limit and a character limit; truncated scopes carry truncated true and nextOffset for the next page. Bodies and headers are never written to logs. Read-only; does not sample again.",
        arguments: || {
            vec![
                (
                    "id",
                    json!({"type": "integer", "minimum": 0, "description": "Flow ID from list_traffic_requests."}),
                ),
                (
                    "scopes",
                    json!({"type": "array", "items": {"type": "string", "enum": ["metadata", "pathQuery", "headers", "requestBody", "responseBody", "sse", "wsFrames"]}, "maxItems": 7, "description": "Parts to return; metadata and pathQuery when left out."}),
                ),
                (
                    "includeSensitive",
                    json!({"type": "boolean", "description": "Return raw sensitive header, query and body values instead of masked ones; false when left out."}),
                ),
                (
                    "offset",
                    json!({"type": "integer", "minimum": 0, "description": "How many items or characters to skip before this page; 0 when left out."}),
                ),
                (
                    "limit",
                    json!({"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": "Most list items to return per scope; 50 when left out."}),
                ),
                (
                    "maxChars",
                    json!({"type": "integer", "minimum": 1, "maximum": MAX_CHARS, "description": "Most characters of text to return per scope; 4096 when left out."}),
                ),
            ]
        },
        required: &["id"],
    },
    Tool {
        name: "propose_process_action",
        description: "Ask the user to approve one change to a running process in a confirmation dialog in GoodGood; nothing changes unless the user accepts. The call waits for the user's answer and returns a compact JSON result with status done, failed, declined, expired or refused. Actions: efficiencyMode (with enabled), priority (with priority; realtime is not allowed), affinity (with group and a 64-bit mask of processors in that group), or terminate (ends that one process, not its children or a process tree). Administrator processes, Windows core processes, services, security software, GoodGood itself and the requesting AI client are refused. Process settings and termination each also need to be allowed in GoodGood's settings.",
        arguments: || {
            vec![
                (
                    "action",
                    json!({"type": "string", "enum": ["efficiencyMode", "priority", "affinity", "terminate"], "description": "The kind of change to propose."}),
                ),
                (
                    "pid",
                    json!({"type": "integer", "minimum": 0, "description": "Process ID, as list_processes gives it."}),
                ),
                (
                    "reason",
                    json!({"type": "string", "minLength": 1, "maxLength": ACTION_REASON_MAX, "description": "Why the action is suggested, shown to the user as plain text; at most 500 characters."}),
                ),
                (
                    "enabled",
                    json!({"type": "boolean", "description": "For efficiencyMode: true turns efficiency mode on, false turns it off."}),
                ),
                (
                    "priority",
                    json!({"type": "string", "enum": ["high", "aboveNormal", "normal", "belowNormal", "idle"], "description": "For priority: the new priority class. realtime is not allowed."}),
                ),
                (
                    "group",
                    json!({"type": "integer", "minimum": 0, "maximum": 65535, "description": "For affinity: the processor group; 0 for the first group."}),
                ),
                (
                    "mask",
                    json!({"type": "string", "description": "For affinity: the processors in that group as a 64-bit mask, in decimal or 0x hex, for example \"0x3\" for processors 0 and 1."}),
                ),
            ]
        },
        required: &["action", "pid", "reason"],
    },
];

/// The `tools/list` result.
pub fn list() -> Value {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|tool| {
            let properties: Map<String, Value> = (tool.arguments)()
                .into_iter()
                .map(|(name, schema)| (name.to_owned(), schema))
                .collect();
            let read_only = tool.name != "propose_process_action";
            // Plain object schemas only: some clients' function calling accepts
            // no type lists or conditionals and then drops every tool.
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": tool.required,
                    "additionalProperties": false,
                },
                "annotations": {
                    "readOnlyHint": read_only,
                    "destructiveHint": !read_only,
                    "idempotentHint": read_only,
                    "openWorldHint": false,
                },
            })
        })
        .collect();
    json!({ "tools": tools })
}

#[derive(Debug, PartialEq)]
pub enum CallError {
    /// No such tool: a protocol error.
    Unknown,
    /// The arguments are wrong: told to the model as the tool's result.
    Arguments(String),
}

/// What processes are sorted by, and what one is followed by.
const RESOURCES: &[(&str, ProcessSort)] = &[
    ("cpu", ProcessSort::Cpu),
    ("memory", ProcessSort::Memory),
    ("disk", ProcessSort::Disk),
    ("network", ProcessSort::Network),
    ("gpu", ProcessSort::Gpu),
];

const HARDWARE_SECTIONS: &[(&str, HardwareSection)] = &[
    ("cpu", HardwareSection::Cpu),
    ("memory", HardwareSection::Memory),
    ("gpu", HardwareSection::Gpu),
    ("disk", HardwareSection::Disk),
    ("network", HardwareSection::Network),
    ("battery", HardwareSection::Battery),
    ("system", HardwareSection::System),
];

const HISTORY_RANKINGS: &[(&str, HistorySort)] = &[
    ("cpu", HistorySort::Cpu),
    ("memory", HistorySort::Memory),
    ("disk", HistorySort::Disk),
    ("network", HistorySort::Network),
    ("gpu", HistorySort::Gpu),
];

const TRAFFIC_SCOPES: &[(&str, TrafficScope)] = &[
    ("metadata", TrafficScope::Metadata),
    ("pathQuery", TrafficScope::PathQuery),
    ("headers", TrafficScope::Headers),
    ("requestBody", TrafficScope::RequestBody),
    ("responseBody", TrafficScope::ResponseBody),
    ("sse", TrafficScope::Sse),
    ("wsFrames", TrafficScope::WsFrames),
];

const ACTION_PRIORITIES: &[(&str, ActionPriority)] = &[
    ("idle", ActionPriority::Idle),
    ("belowNormal", ActionPriority::BelowNormal),
    ("normal", ActionPriority::Normal),
    ("aboveNormal", ActionPriority::AboveNormal),
    ("high", ActionPriority::High),
];

/// The query a tool call asks. `now` is Unix milliseconds; `offset_at`
/// gives local time's offset from UTC in seconds at a moment.
pub fn query(
    name: &str,
    arguments: &Value,
    now: i64,
    offset_at: &dyn Fn(i64) -> i32,
) -> Result<Query, CallError> {
    let tool = TOOLS
        .iter()
        .find(|t| t.name == name)
        .ok_or(CallError::Unknown)?;
    let empty = Map::new();
    let given = match arguments {
        Value::Object(map) => map,
        Value::Null => &empty,
        _ => return Err(bad("The arguments are a JSON object.")),
    };
    let known: Vec<&str> = (tool.arguments)().into_iter().map(|(n, _)| n).collect();
    if let Some(unknown) = given.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(bad(format!(
            "{name} takes no argument `{unknown}`; it takes {}.",
            if known.is_empty() {
                "none".to_owned()
            } else {
                known.join(", ")
            }
        )));
    }
    for required in tool.required {
        if given.get(*required).is_none_or(Value::is_null) {
            return Err(bad(format!("`{required}` is required.")));
        }
    }
    let args = Args {
        given,
        now,
        offset_at,
    };
    Ok(match name {
        "get_overview" => Query::Overview,
        "get_hardware" => Query::Hardware {
            section: match args.text("section")? {
                None => None,
                Some(text) => Some(chosen("section", &text, HARDWARE_SECTIONS)?),
            },
        },
        "list_processes" => Query::Processes {
            sort: args.choice("sortBy", ProcessSort::Cpu, RESOURCES)?,
            limit: args.limit(15, 100)?,
            name: args.text("nameContains")?,
            by_name: args.flag("byName")?,
            path: args.text("pathContains")?,
            pid: args.optional_pid("pid")?,
            parent_pid: args.optional_pid("parentPid")?,
            offset: args.offset("offset")?,
        },
        "get_process" => Query::Process { pid: args.pid()? },
        "list_history_metrics" => {
            let (from, to) = args.range()?;
            Query::HistoryMetrics { from, to }
        }
        "get_history_series" => {
            let (from, to) = args.range()?;
            let keys = match args.get("keys") {
                Some(keys) => Vec::<String>::deserialize(keys)
                    .map_err(|_| bad("`keys` is a list of metric keys."))?,
                None => return Err(bad("`keys` is required.")),
            };
            let metrics = SeriesMetrics::Keys(keys);
            metrics.validate().map_err(bad)?;
            Query::HistorySeries {
                metrics,
                from,
                to,
                points: args.count("points", 60, 200)?,
            }
        }
        "find_history_events" => {
            let (from, to) = args.range()?;
            Query::HistoryEvents {
                from,
                to,
                limit: args.limit(20, 50)?,
            }
        }
        "get_history_processes" => {
            let (from, to) = args.range()?;
            Query::HistoryProcesses {
                from,
                to,
                sort: args.choice("sortBy", HistorySort::Cpu, HISTORY_RANKINGS)?,
                limit: args.limit(15, 100)?,
            }
        }
        "get_process_history" => {
            let (from, to) = args.range()?;
            Query::ProcessHistory {
                pid: args.pid()?,
                create_time: args.time("createTime")?,
                name: args.text("name")?,
                metrics: args.choices(
                    "metrics",
                    &[ProcessMetric::Cpu, ProcessMetric::Memory],
                    RESOURCES,
                )?,
                from,
                to,
                points: args.count("points", 60, 200)?,
            }
        }
        "get_history_moment" => Query::HistoryMoment {
            at: args.time("at")?.unwrap_or(now),
            limit: args.limit(15, 100)?,
        },
        "list_services" => Query::Services {
            state: match args.text("state")?.as_deref() {
                None | Some("all") => None,
                Some(state @ ("running" | "stopped")) => Some(state.to_owned()),
                Some(_) => return Err(bad("`state` is running, stopped or all.")),
            },
            name: args.text("nameContains")?,
            limit: args.limit(50, 300)?,
        },
        "list_startup_items" => Query::Startup,
        "get_traffic_diagnosis" => Query::TrafficDiagnosis,
        "list_traffic_requests" => Query::TrafficRequests {
            host_contains: args.text("hostContains")?,
            method: args.text("method")?,
            status: match args.get("status") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let status = value
                        .as_u64()
                        .filter(|status| (100..=599).contains(status))
                        .ok_or_else(|| bad("`status` is an HTTP status from 100 to 599."))?;
                    Some(status as u16)
                }
            },
            only_errors: args.flag("onlyErrors")?,
            limit: args.limit(50, 200)?,
            offset: args.offset("offset")?,
        },
        "get_traffic_flow" => {
            let id = args
                .get("id")
                .and_then(Value::as_u64)
                .ok_or_else(|| bad("`id` is a flow ID from list_traffic_requests."))?;
            Query::TrafficFlow {
                id,
                scopes: args.choices("scopes", &[], TRAFFIC_SCOPES)?,
                include_sensitive: args.flag("includeSensitive")?,
                offset: args.offset("offset")?,
                limit: args.limit(50, MAX_LIMIT)?,
                max_chars: args.count("maxChars", 4096, MAX_CHARS)?,
            }
        }
        "propose_process_action" => {
            let pid = args.pid()?;
            let action_name = args.text("action")?.unwrap_or_default();
            let reason = args.text("reason")?.unwrap_or_default();
            if reason.trim().is_empty() {
                return Err(bad("`reason` is required."));
            }
            if reason.chars().count() > ACTION_REASON_MAX {
                return Err(bad(format!(
                    "`reason` is at most {ACTION_REASON_MAX} characters."
                )));
            }
            let unused = |names: &[&str]| -> Result<(), CallError> {
                match names.iter().find(|name| args.get(name).is_some()) {
                    Some(name) => Err(bad(format!("`{}` is not used with {action_name}.", *name))),
                    None => Ok(()),
                }
            };
            let action = match action_name.to_ascii_lowercase().as_str() {
                "efficiencymode" => {
                    unused(&["priority", "group", "mask"])?;
                    let enabled = match args.get("enabled") {
                        Some(Value::Bool(on)) => *on,
                        Some(_) => return Err(bad("`enabled` is true or false.")),
                        None => {
                            return Err(bad("`enabled` is required for efficiencyMode."));
                        }
                    };
                    ProcessAction::EfficiencyMode { enabled }
                }
                "priority" => {
                    unused(&["enabled", "group", "mask"])?;
                    let priority = match args.get("priority") {
                        None => return Err(bad("`priority` is required for priority.")),
                        Some(_) => {
                            let text = args.text("priority")?.unwrap_or_default();
                            if text.eq_ignore_ascii_case("realtime") {
                                return Err(bad(
                                    "`priority` is high, aboveNormal, normal, belowNormal or idle; realtime is not allowed.",
                                ));
                            }
                            chosen("priority", &text, ACTION_PRIORITIES)?
                        }
                    };
                    ProcessAction::Priority { priority }
                }
                "affinity" => {
                    unused(&["enabled", "priority"])?;
                    let group = match args.integer("group")? {
                        Some(group) if (0..=i64::from(u16::MAX)).contains(&group) => group as u16,
                        Some(_) => return Err(bad("`group` is 0 to 65535.")),
                        None => return Err(bad("`group` is required for affinity.")),
                    };
                    let mask = match args.mask()? {
                        Some(mask) if mask != 0 => mask,
                        Some(_) => return Err(bad("`mask` must name at least one processor.")),
                        None => return Err(bad("`mask` is required for affinity.")),
                    };
                    ProcessAction::Affinity { group, mask }
                }
                "terminate" => {
                    unused(&["enabled", "priority", "group", "mask"])?;
                    ProcessAction::Terminate
                }
                _ => {
                    return Err(bad(
                        "`action` is one of efficiencyMode, priority, affinity, terminate.",
                    ));
                }
            };
            Query::ProposeAction {
                pid,
                action,
                reason,
            }
        }
        _ => return Err(CallError::Unknown),
    })
}

fn bad(message: impl Into<String>) -> CallError {
    CallError::Arguments(message.into())
}

/// The one of `choices` that `text` names, ignoring case.
fn chosen<T: Copy>(name: &str, text: &str, choices: &[(&str, T)]) -> Result<T, CallError> {
    choices
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(text))
        .map(|(_, value)| *value)
        .ok_or_else(|| {
            bad(format!(
                "`{name}` is one of {}.",
                choices
                    .iter()
                    .map(|(k, _)| *k)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
}

struct Args<'a> {
    given: &'a Map<String, Value>,
    now: i64,
    offset_at: &'a dyn Fn(i64) -> i32,
}

impl Args<'_> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.given.get(name).filter(|v| !v.is_null())
    }

    fn text(&self, name: &str) -> Result<Option<String>, CallError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(bad(format!("`{name}` is text."))),
        }
    }

    fn flag(&self, name: &str) -> Result<bool, CallError> {
        match self.get(name) {
            None => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(bad(format!("`{name}` is true or false."))),
        }
    }

    fn integer(&self, name: &str) -> Result<Option<i64>, CallError> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value
                .as_i64()
                .or_else(|| value.as_f64().filter(|v| v.fract() == 0.).map(|v| v as i64))
                .map(Some)
                .ok_or_else(|| bad(format!("`{name}` is a whole number."))),
        }
    }

    fn pid(&self) -> Result<u32, CallError> {
        u32::try_from(self.integer("pid")?.unwrap_or(-1)).map_err(|_| bad("`pid` is a process ID."))
    }

    fn optional_pid(&self, name: &str) -> Result<Option<u32>, CallError> {
        match self.integer(name)? {
            None => Ok(None),
            Some(value) => u32::try_from(value)
                .map(Some)
                .map_err(|_| bad(format!("`{name}` is a process ID."))),
        }
    }

    fn offset(&self, name: &str) -> Result<usize, CallError> {
        const MAX_OFFSET: i64 = 10_000_000;
        match self.integer(name)? {
            None => Ok(0),
            Some(value) if (0..=MAX_OFFSET).contains(&value) => Ok(value as usize),
            Some(_) => Err(bad(format!("`{name}` is 0 to {MAX_OFFSET}."))),
        }
    }

    fn mask(&self) -> Result<Option<u64>, CallError> {
        match self.get("mask") {
            None => Ok(None),
            Some(Value::Number(number)) => number
                .as_u64()
                .map(Some)
                .ok_or_else(|| bad("`mask` is a 64-bit processor mask.")),
            Some(Value::String(text)) => {
                let text = text.trim();
                let parsed = if let Some(hex) =
                    text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))
                {
                    u64::from_str_radix(hex, 16)
                } else {
                    text.parse::<u64>()
                };
                parsed
                    .map(Some)
                    .map_err(|_| bad("`mask` is a 64-bit processor mask, in decimal or 0x hex."))
            }
            Some(_) => Err(bad(
                "`mask` is a 64-bit processor mask, in decimal or 0x hex.",
            )),
        }
    }

    fn count(&self, name: &str, default: usize, max: usize) -> Result<usize, CallError> {
        match self.integer(name)? {
            None => Ok(default),
            Some(n) if n >= 1 && n as usize <= max => Ok(n as usize),
            Some(_) => Err(bad(format!("`{name}` is 1 to {max}."))),
        }
    }

    fn limit(&self, default: usize, max: usize) -> Result<usize, CallError> {
        self.count("limit", default, max)
    }

    fn choice<T: Copy>(
        &self,
        name: &str,
        default: T,
        choices: &[(&str, T)],
    ) -> Result<T, CallError> {
        match self.text(name)? {
            None => Ok(default),
            Some(text) => chosen(name, &text, choices),
        }
    }

    /// A list of `choices`, each once.
    fn choices<T: Copy + PartialEq>(
        &self,
        name: &str,
        default: &[T],
        choices: &[(&str, T)],
    ) -> Result<Vec<T>, CallError> {
        let Some(given) = self.get(name) else {
            return Ok(default.to_vec());
        };
        let given = Vec::<String>::deserialize(given)
            .map_err(|_| bad(format!("`{name}` is a list of names.")))?;
        let mut list = Vec::new();
        for text in given {
            let value = chosen(name, &text, choices)?;
            if !list.contains(&value) {
                list.push(value);
            }
        }
        Ok(list)
    }

    fn time(&self, name: &str) -> Result<Option<i64>, CallError> {
        match self.text(name)? {
            None => Ok(None),
            Some(text) => parse_time(&text, self.now, self.offset_at)
                .map(Some)
                .ok_or_else(|| {
                    bad(format!(
                        "`{name}` is not a time: {text:?}. Write ISO 8601, e.g. 2026-12-04T14:30:00+08:00."
                    ))
                }),
        }
    }

    fn range(&self) -> Result<(i64, i64), CallError> {
        let to = self.time("to")?.unwrap_or(self.now);
        let from = self.time("from")?.unwrap_or(to - DAY_MS);
        if from >= to {
            return Err(bad("`from` must be before `to`."));
        }
        Ok((from, to))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_365_925_000;

    fn ask(name: &str, arguments: Value) -> Result<Query, CallError> {
        query(name, &arguments, NOW, &|_| 8 * 3600)
    }

    #[test]
    fn every_tool_is_listed_and_read_only() {
        let listed = list();
        let tools = listed["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 16);
        assert_eq!(tools.len(), TOOLS.len());
        let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "find_history_events",
                "get_hardware",
                "get_history_moment",
                "get_history_processes",
                "get_history_series",
                "get_overview",
                "get_process",
                "get_process_history",
                "get_traffic_diagnosis",
                "get_traffic_flow",
                "list_history_metrics",
                "list_processes",
                "list_services",
                "list_startup_items",
                "list_traffic_requests",
                "propose_process_action",
            ]
        );
        for tool in tools {
            let propose = tool["name"] == "propose_process_action";
            assert_eq!(tool["annotations"]["readOnlyHint"], !propose);
            assert_eq!(tool["annotations"]["destructiveHint"], propose);
            assert_eq!(tool["inputSchema"]["type"], "object");
            for required in tool["inputSchema"]["required"].as_array().unwrap() {
                let required = required.as_str().unwrap();
                assert!(
                    tool["inputSchema"]["properties"].get(required).is_some(),
                    "{required}"
                );
            }
            // Model-facing only: no title a client would show.
            assert!(tool.get("title").is_none());
            // GoodGood does not measure NPU; no schema offers it.
            let schema = tool["inputSchema"].to_string();
            assert!(!schema.contains("\"npu\""), "{}", tool["name"]);
        }
    }

    #[test]
    fn every_tool_is_answered_with_its_defaults() {
        for tool in TOOLS {
            let arguments = match tool.name {
                "get_process" | "get_process_history" => json!({"pid": 4}),
                "get_traffic_flow" => json!({"id": 1}),
                "get_history_series" => json!({"keys": ["cpu"]}),
                "get_history_moment" => json!({"at": "now"}),
                "propose_process_action" => {
                    json!({"action": "efficiencyMode", "pid": 4, "reason": "test", "enabled": true})
                }
                _ => json!({}),
            };
            assert!(ask(tool.name, arguments).is_ok(), "{}", tool.name);
        }
    }

    #[test]
    fn process_action_arguments_become_their_actions() {
        assert_eq!(
            ask(
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 1234, "reason": "save power", "enabled": false})
            ),
            Ok(Query::ProposeAction {
                pid: 1234,
                action: ProcessAction::EfficiencyMode { enabled: false },
                reason: "save power".into()
            })
        );
        for (name, expected) in [
            ("high", ActionPriority::High),
            ("aboveNormal", ActionPriority::AboveNormal),
            ("normal", ActionPriority::Normal),
            ("belowNormal", ActionPriority::BelowNormal),
            ("idle", ActionPriority::Idle),
        ] {
            assert_eq!(
                ask(
                    "propose_process_action",
                    json!({"action": "priority", "pid": 8, "reason": "r", "priority": name})
                ),
                Ok(Query::ProposeAction {
                    pid: 8,
                    action: ProcessAction::Priority { priority: expected },
                    reason: "r".into()
                })
            );
        }
        for (mask, expected) in [
            (json!("0x3"), 3u64),
            (json!("10"), 10),
            (json!(7), 7),
            (json!(u64::MAX), u64::MAX),
        ] {
            assert_eq!(
                ask(
                    "propose_process_action",
                    json!({"action": "affinity", "pid": 9, "reason": "pin", "group": 1, "mask": mask})
                ),
                Ok(Query::ProposeAction {
                    pid: 9,
                    action: ProcessAction::Affinity {
                        group: 1,
                        mask: expected
                    },
                    reason: "pin".into()
                })
            );
        }
        assert_eq!(
            ask(
                "propose_process_action",
                json!({"action": "terminate", "pid": 9, "reason": "stuck"})
            ),
            Ok(Query::ProposeAction {
                pid: 9,
                action: ProcessAction::Terminate,
                reason: "stuck".into()
            })
        );
    }

    #[test]
    fn arguments_are_read_into_the_query() {
        assert_eq!(ask("get_overview", json!({})), Ok(Query::Overview));
        assert_eq!(
            ask("get_hardware", json!({})),
            Ok(Query::Hardware { section: None })
        );
        for (text, section) in [
            ("CPU", HardwareSection::Cpu),
            ("memory", HardwareSection::Memory),
            ("gpu", HardwareSection::Gpu),
            ("disk", HardwareSection::Disk),
            ("network", HardwareSection::Network),
            ("battery", HardwareSection::Battery),
            ("system", HardwareSection::System),
        ] {
            assert_eq!(
                ask("get_hardware", json!({"section": text})),
                Ok(Query::Hardware {
                    section: Some(section)
                })
            );
        }
        assert_eq!(
            ask("get_hardware", json!({"section": null})),
            Ok(Query::Hardware { section: None })
        );
        assert_eq!(
            ask(
                "list_processes",
                json!({"sortBy": "memory", "limit": 5, "nameContains": "chrome", "byName": true})
            ),
            Ok(Query::Processes {
                sort: ProcessSort::Memory,
                limit: 5,
                name: Some("chrome".into()),
                by_name: true,
                path: None,
                pid: None,
                parent_pid: None,
                offset: 0,
            })
        );
        assert_eq!(
            ask(
                "list_processes",
                json!({"pathContains": "Programs", "pid": 42, "parentPid": 4, "offset": 25})
            ),
            Ok(Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 15,
                name: None,
                by_name: false,
                path: Some("Programs".into()),
                pid: Some(42),
                parent_pid: Some(4),
                offset: 25,
            })
        );
        assert_eq!(
            ask("get_process", json!({"pid": 1234})),
            Ok(Query::Process { pid: 1234 })
        );
        assert_eq!(
            ask("list_history_metrics", json!({})),
            Ok(Query::HistoryMetrics {
                from: NOW - DAY_MS,
                to: NOW
            })
        );
        assert_eq!(
            ask("find_history_events", json!({})),
            Ok(Query::HistoryEvents {
                from: NOW - DAY_MS,
                to: NOW,
                limit: 20
            })
        );
        assert_eq!(
            ask(
                "get_history_processes",
                json!({"from": "2026-12-04T13:32:05+08:00", "to": "2026-12-04T14:32:05", "sortBy": "cpuPeak"})
            ),
            Err(CallError::Arguments(
                "`sortBy` is one of cpu, memory, disk, network, gpu.".into()
            ))
        );
        assert_eq!(
            ask(
                "get_history_processes",
                json!({"from": "2026-12-04T13:32:05+08:00", "to": "2026-12-04T14:32:05", "sortBy": "memory"})
            ),
            Ok(Query::HistoryProcesses {
                from: NOW - 3_600_000,
                to: NOW,
                sort: HistorySort::Memory,
                limit: 15
            })
        );
        assert_eq!(
            ask(
                "get_history_series",
                json!({"keys": ["cpu", "memUsed"], "points": 30})
            ),
            Ok(Query::HistorySeries {
                metrics: SeriesMetrics::Keys(vec!["cpu".into(), "memUsed".into()]),
                from: NOW - DAY_MS,
                to: NOW,
                points: 30
            })
        );
        for (metrics, expected) in [
            (json!(null), vec![ProcessMetric::Cpu, ProcessMetric::Memory]),
            (
                json!(["Disk", "cpu", "disk"]),
                vec![ProcessMetric::Disk, ProcessMetric::Cpu],
            ),
        ] {
            assert_eq!(
                ask(
                    "get_process_history",
                    json!({"pid": 8, "metrics": metrics, "points": 30})
                ),
                Ok(Query::ProcessHistory {
                    pid: 8,
                    create_time: None,
                    name: None,
                    metrics: expected,
                    from: NOW - DAY_MS,
                    to: NOW,
                    points: 30
                })
            );
        }
        assert_eq!(
            ask(
                "get_process_history",
                json!({
                    "pid": 8,
                    "createTime": "2026-12-04T14:32:05+08:00",
                    "name": "app.exe",
                    "metrics": ["memory"]
                })
            ),
            Ok(Query::ProcessHistory {
                pid: 8,
                create_time: Some(NOW),
                name: Some("app.exe".into()),
                metrics: vec![ProcessMetric::Memory],
                from: NOW - DAY_MS,
                to: NOW,
                points: 60,
            })
        );
        assert_eq!(
            ask(
                "get_history_moment",
                json!({"at": "2026-12-04T14:32:05+08:00", "limit": 3})
            ),
            Ok(Query::HistoryMoment { at: NOW, limit: 3 })
        );
        assert_eq!(
            ask(
                "list_services",
                json!({"state": "running", "nameContains": "dns", "limit": 10})
            ),
            Ok(Query::Services {
                state: Some("running".into()),
                name: Some("dns".into()),
                limit: 10
            })
        );
        assert_eq!(
            ask("list_services", json!({"state": "all"})),
            Ok(Query::Services {
                state: None,
                name: None,
                limit: 50
            })
        );
        assert_eq!(ask("list_startup_items", json!({})), Ok(Query::Startup));
        // Clients that fill unset optional arguments with null are answered
        // as if they had left them out.
        assert_eq!(
            ask(
                "get_history_series",
                json!({"keys": ["cpu"], "from": null, "to": null, "points": null})
            ),
            Ok(Query::HistorySeries {
                metrics: SeriesMetrics::Keys(vec!["cpu".into()]),
                from: NOW - DAY_MS,
                to: NOW,
                points: 60
            })
        );
    }

    #[test]
    fn wrong_arguments_are_told_to_the_model() {
        for (name, arguments) in [
            ("list_processes", json!({"sort": "cpu"})),
            ("list_processes", json!({"sortBy": "temperature"})),
            ("list_processes", json!({"sortBy": "npu"})),
            ("list_processes", json!({"limit": 0})),
            ("list_processes", json!({"limit": 101})),
            ("list_processes", json!({"offset": -1})),
            ("list_processes", json!({"offset": 10_000_001})),
            ("list_processes", json!({"pid": -1})),
            ("list_processes", json!({"pid": "4"})),
            ("list_processes", json!({"parentPid": -1})),
            ("list_processes", json!({"parentPid": "4"})),
            ("list_processes", json!({"pathContains": 5})),
            ("list_processes", json!({"byName": "yes"})),
            ("get_process", json!({})),
            ("get_process", json!({"pid": -1})),
            ("get_process", json!({"pid": "4"})),
            ("get_process_history", json!({})),
            (
                "get_process_history",
                json!({"pid": 4, "createTime": "yesterday"}),
            ),
            ("get_process_history", json!({"pid": 4, "name": 5})),
            ("get_process_history", json!({"pid": 4, "metrics": ["npu"]})),
            (
                "get_process_history",
                json!({"pid": 4, "metrics": ["temperature"]}),
            ),
            ("get_process_history", json!({"pid": 4, "points": 201})),
            ("list_history_metrics", json!({"from": "yesterday"})),
            (
                "list_history_metrics",
                json!({"from": "2026-12-05T00:00:00Z", "to": "2026-12-04T00:00:00Z"}),
            ),
            ("get_history_series", json!({})),
            ("get_history_series", json!({"keys": []})),
            ("get_history_series", json!({"keys": null})),
            ("get_history_series", json!({"keys": ["cpu", " " ]})),
            ("get_history_series", json!({"keys": vec!["cpu"; 9]})),
            ("get_history_series", json!({"keys": "cpu"})),
            (
                "get_history_series",
                json!({"keys": ["cpu"], "adapter": "Wi-Fi"}),
            ),
            (
                "get_history_series",
                json!({"keys": ["cpu"], "points": 201}),
            ),
            ("get_history_series", json!({"keys": ["cpu"], "points": 0})),
            ("find_history_events", json!({"from": "yesterday"})),
            ("find_history_events", json!({"limit": 51})),
            (
                "find_history_events",
                json!({"from": "2026-12-04T00:00:00Z", "to": "2026-12-04T00:00:00Z"}),
            ),
            ("get_history_processes", json!({"sortBy": "npu"})),
            ("get_history_processes", json!({"sortBy": "cpuPeak"})),
            ("get_history_moment", json!({})),
            ("get_history_moment", json!({"at": "yesterday"})),
            ("list_services", json!({"state": "paused"})),
            ("get_hardware", json!({"section": "npu"})),
            ("get_hardware", json!({"section": "fan"})),
            ("get_hardware", json!({"section": 1})),
            ("get_hardware", json!({"sections": "cpu"})),
            ("get_overview", json!([1])),
            ("get_overview", json!({"limit": 5})),
            ("propose_process_action", json!({})),
            (
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 4}),
            ),
            (
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 4, "reason": " "}),
            ),
            (
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 4, "reason": "x".repeat(501)}),
            ),
            (
                "propose_process_action",
                json!({"action": "teleport", "pid": 4, "reason": "r"}),
            ),
            (
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 4, "reason": "r"}),
            ),
            (
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 4, "reason": "r", "enabled": "yes"}),
            ),
            (
                "propose_process_action",
                json!({"action": "efficiencyMode", "pid": 4, "reason": "r", "enabled": true, "priority": "high"}),
            ),
            (
                "propose_process_action",
                json!({"action": "priority", "pid": 4, "reason": "r"}),
            ),
            (
                "propose_process_action",
                json!({"action": "priority", "pid": 4, "reason": "r", "priority": "realtime"}),
            ),
            (
                "propose_process_action",
                json!({"action": "priority", "pid": 4, "reason": "r", "priority": "high", "enabled": true}),
            ),
            (
                "propose_process_action",
                json!({"action": "affinity", "pid": 4, "reason": "r", "mask": "1"}),
            ),
            (
                "propose_process_action",
                json!({"action": "affinity", "pid": 4, "reason": "r", "group": 0}),
            ),
            (
                "propose_process_action",
                json!({"action": "affinity", "pid": 4, "reason": "r", "group": 0, "mask": "0x0"}),
            ),
            (
                "propose_process_action",
                json!({"action": "affinity", "pid": 4, "reason": "r", "group": 0, "mask": "zz"}),
            ),
            (
                "propose_process_action",
                json!({"action": "affinity", "pid": 4, "reason": "r", "group": 65536, "mask": "1"}),
            ),
            (
                "propose_process_action",
                json!({"action": "affinity", "pid": 4, "reason": "r", "group": 0, "mask": "1", "enabled": true}),
            ),
            (
                "propose_process_action",
                json!({"action": "terminate", "pid": 4, "reason": "r", "enabled": true}),
            ),
            (
                "propose_process_action",
                json!({"action": "terminate", "pid": 4, "reason": "r", "mask": "1"}),
            ),
        ] {
            assert!(
                matches!(ask(name, arguments.clone()), Err(CallError::Arguments(_))),
                "{name} {arguments}"
            );
        }
        assert_eq!(
            ask("kill_process", json!({"pid": 4})),
            Err(CallError::Unknown)
        );
    }

    #[test]
    fn no_npu_metric_is_offered() {
        for name in [
            "list_processes",
            "get_history_processes",
            "get_process_history",
        ] {
            let listed = list();
            let tool = listed["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap();
            let properties = &tool["inputSchema"]["properties"];
            for key in ["sortBy", "metrics"] {
                if let Some(schema) = properties.get(key) {
                    let values = schema
                        .get("enum")
                        .or_else(|| schema.get("items").and_then(|i| i.get("enum")));
                    if let Some(values) = values {
                        let values: Vec<&str> = values
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_str().unwrap())
                            .collect();
                        assert!(!values.contains(&"npu"), "{name} {key}");
                    }
                }
            }
        }
        assert_eq!(
            ask("list_processes", json!({"sortBy": "npu"})),
            Err(CallError::Arguments(
                "`sortBy` is one of cpu, memory, disk, network, gpu.".into()
            ))
        );
        assert_eq!(
            ask("get_process_history", json!({"pid": 4, "metrics": ["npu"]})),
            Err(CallError::Arguments(
                "`metrics` is one of cpu, memory, disk, network, gpu.".into()
            ))
        );
    }
}
