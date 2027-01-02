//! What the bridge asks the running GoodGood over the local pipe, and what it
//! is told. One request and one reply per connection, each a JSON message.
//!
//! Both ends are normally the same build; a bridge and an instance of
//! different versions meet after an update the instance has not restarted
//! for, or when a portable copy and an installed one share an identifier.
//! `PROTOCOL` changes whenever a query or an answer changes shape (at most
//! once between releases), and an instance refuses a request of another
//! protocol before reading it, so that neither side misreads the other.
//!
//! GoodGood collects no NPU data. Where Argus had `npu` among the process
//! sorts and metrics, GoodGood's enums end at `gpu`; a client asking for a
//! metric GoodGood does not collect is told the valid choices instead of
//! being given a fabricated value. Adding one later changes the queries, so
//! it also changes `PROTOCOL`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::traffic::ai::TrafficScope;

pub const PROTOCOL: u32 = 4;
/// The longest request the instance reads.
pub const MAX_REQUEST: usize = 64 * 1024;
/// The longest reply the bridge reads.
pub const MAX_REPLY: usize = 1024 * 1024;
/// How long the user has to answer a process action proposal.
pub const PROPOSAL_TTL_MS: u64 = 90_000;
/// The longest reason an AI client may give for a process action.
pub const ACTION_REASON_MAX: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub protocol: u32,
    pub query: Query,
}

/// What a tool call asks. Times are Unix milliseconds; the bridge has read
/// them from the client's words already.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Query {
    Overview,
    /// Detailed hardware readings and their provenance; every section when
    /// `section` is None.
    Hardware {
        section: Option<HardwareSection>,
    },
    Processes {
        sort: ProcessSort,
        limit: usize,
        /// Only processes whose name contains this, ignoring case.
        name: Option<String>,
        /// One row per executable name, adding up its processes.
        by_name: bool,
        /// Only processes whose path contains this, ignoring case.
        path: Option<String>,
        /// Only this process ID.
        pid: Option<u32>,
        /// Only children of this parent process ID.
        parent_pid: Option<u32>,
        /// How many matches to skip before the returned page.
        offset: usize,
    },
    Process {
        pid: u32,
    },
    HistoryMetrics {
        from: i64,
        to: i64,
    },
    HistorySeries {
        metrics: SeriesMetrics,
        from: i64,
        to: i64,
        points: usize,
    },
    HistoryEvents {
        from: i64,
        to: i64,
        limit: usize,
    },
    HistoryProcesses {
        from: i64,
        to: i64,
        sort: HistorySort,
        limit: usize,
    },
    /// One process over time, whatever its rank.
    ProcessHistory {
        pid: u32,
        /// Creation time of one process instance, Unix ms; selects one
        /// instance when Windows reused the PID.
        create_time: Option<i64>,
        /// Executable name of one process instance.
        name: Option<String>,
        metrics: Vec<ProcessMetric>,
        from: i64,
        to: i64,
        points: usize,
    },
    HistoryMoment {
        at: i64,
        limit: usize,
    },
    Services {
        /// `running` or `stopped`; every state without it.
        state: Option<String>,
        name: Option<String>,
        limit: usize,
    },
    Startup,
    /// The traffic capture's diagnosis and masked request metadata.
    TrafficDiagnosis,
    /// Captured request metadata, filtered and paged; no bodies or headers.
    TrafficRequests {
        host_contains: Option<String>,
        method: Option<String>,
        status: Option<u16>,
        only_errors: bool,
        limit: usize,
        offset: usize,
    },
    /// One captured flow read with explicit scopes, masking and paging.
    TrafficFlow {
        id: u64,
        /// Empty asks the host for its configured default scopes.
        scopes: Vec<TrafficScope>,
        include_sensitive: bool,
        offset: usize,
        limit: usize,
        max_chars: usize,
    },
    /// Ask the user to approve a change to one process. Answered with a
    /// [`ProposalCreated`].
    ProposeAction {
        pid: u32,
        action: ProcessAction,
        reason: String,
    },
    /// How a proposal stands. Answered with a [`ProposalStatus`].
    ActionStatus {
        id: String,
    },
}

/// A process change an AI client proposes. Only the kinds the user has
/// allowed are carried out, and only after the user accepts in GoodGood.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProcessAction {
    /// Turns efficiency mode (EcoQoS) on or off.
    EfficiencyMode { enabled: bool },
    /// Sets the priority class. Realtime is left out on purpose.
    Priority { priority: ActionPriority },
    /// Pins the process to processors of one processor group: bit `n` of
    /// `mask` is processor `n` of `group`.
    Affinity { group: u16, mask: u64 },
    /// Ends the one process, not its descendants.
    Terminate,
}

/// The priority classes a proposal may set. `realtime` is not allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionPriority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
}

/// The instance's answer to `ProposeAction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposalCreated {
    pub id: String,
    pub expires_in_ms: u64,
}

/// Where a proposal stands. The decision is made by the user in GoodGood.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProposalState {
    Pending,
    Approved,
    Declined,
    Expired,
}

/// What recording the user's decision came to. A decision for an expired or
/// unknown proposal changes nothing and says so, so the dialog can tell the
/// user why an accepted action will not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecisionOutcome {
    Approved,
    Declined,
    Expired,
    Missing,
}

/// The identity the bridge checks again before it acts. `path` is as
/// GoodGood read it from the process, never as the AI client described it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetIdentity {
    pub pid: u32,
    pub create_time: i64,
    pub path: String,
    pub name: String,
}

/// The instance's answer to `ActionStatus`. The action and target are
/// present once the user approved; the bridge needs them to re-check and run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposalStatus {
    pub status: ProposalState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ProcessAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetIdentity>,
}

/// One part of `get_hardware`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HardwareSection {
    Cpu,
    Memory,
    Gpu,
    Disk,
    Network,
    Battery,
    System,
}

/// Which recorded metrics a series asks for.
///
/// GoodGood records system totals only: there is no per-adapter history
/// (Argus's `Adapter` selection) and no NPU, so only explicit `keys` of
/// GoodGood's recorded metrics (`cpu`, `cpuPeak`, `gpu`, `memUsed`, `memTotal`,
/// `disk`, `net`, `battery`, `batteryRate`, and the `process.*` group) exist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SeriesMetrics {
    Keys(Vec<String>),
}

impl SeriesMetrics {
    // Both the bridge and the instance validate the selection before reading history.
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Keys(keys) if !(1..=8).contains(&keys.len()) => {
                Err("Ask for one to eight metric keys.")
            }
            Self::Keys(keys) if keys.iter().any(|key| key.trim().is_empty()) => {
                Err("Provide a non-empty metric key.")
            }
            _ => Ok(()),
        }
    }
}

/// What `list_processes` sorts by. GoodGood does not collect NPU utilization,
/// so there is no `Npu` variant; `sortBy: "npu"` is an argument error listing
/// the five resources GoodGood measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProcessSort {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

/// What a process's history can be followed by: what the list sorts by.
pub type ProcessMetric = ProcessSort;

/// How `get_history_processes` ranks processes. GoodGood records each
/// process's average CPU per frame, peak memory, I/O rate, GPU use and
/// network rate; it does not offer a per-process CPU peak ranking, so
/// Argus's `CpuPeak` and `Npu` rankings are absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistorySort {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

/// The instance's reply: the answer, or why there is none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Answer(Value),
    Refused { reason: Refusal, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// The query does not make sense (an unknown metric, a reversed range).
    Invalid,
    /// What the query reads is not there: no sample yet, no history.
    Unavailable,
    /// The bridge speaks another protocol: the two are different versions.
    Protocol,
}

impl Reply {
    pub fn refused(reason: Refusal, message: impl Into<String>) -> Self {
        Self::Refused {
            reason,
            message: message.into(),
        }
    }
}

/// Reads a request, refusing one of another protocol before its query: a
/// newer bridge may ask what this instance cannot parse. A request longer
/// than [`MAX_REQUEST`] is refused before parsing too.
pub fn read_request(bytes: &[u8]) -> Result<Request, Reply> {
    if bytes.len() > MAX_REQUEST {
        return Err(Reply::refused(
            Refusal::Invalid,
            "The request is too large.",
        ));
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| Reply::refused(Refusal::Invalid, "The request is not JSON."))?;
    match value.get("protocol").and_then(Value::as_u64) {
        Some(protocol) if protocol == u64::from(PROTOCOL) => {}
        _ => {
            return Err(Reply::refused(
                Refusal::Protocol,
                format!(
                    "This GoodGood speaks protocol {PROTOCOL}; the program the AI client started is another version. Restart GoodGood, or point the client at the GoodGood that is running."
                ),
            ));
        }
    }
    serde_json::from_value(value)
        .map_err(|e| Reply::refused(Refusal::Invalid, format!("Unreadable request: {e}")))
}

/// The state of AI access the settings page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccessStatus {
    /// The pipe is open for AI clients.
    pub listening: bool,
    /// Why it could not be opened: the system's error code.
    pub failure: Option<u32>,
    /// What an AI client starts: this program with these arguments.
    pub program: String,
    pub args: Vec<String>,
    /// The latest request answered since GoodGood started.
    pub last: Option<LastAccess>,
    /// The latest queries answered, newest first: only the time, the client,
    /// the tool name and whether it succeeded. Arguments and answers are not
    /// kept.
    pub recent: Vec<RecentAccess>,
}

impl AccessStatus {
    /// The command as a command line: the program quoted where it has a
    /// space, as a client's "command" box or a shell takes it.
    pub fn command_line(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(|part| {
                if part.is_empty() || part.contains([' ', '\t']) {
                    format!("\"{part}\"")
                } else {
                    part.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The entry most clients' configuration files take (`mcpServers`, a
    /// command started over standard input and output).
    pub fn client_config(&self) -> String {
        let config = serde_json::json!({
            "mcpServers": {
                "goodgood": {
                    "command": self.program,
                    "args": self.args,
                }
            }
        });
        serde_json::to_string_pretty(&config).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LastAccess {
    /// Unix milliseconds.
    pub at: i64,
    /// The program that started the bridge, as GoodGood names it; None when
    /// it could not be told.
    pub client: Option<String>,
}

/// One recent query as the settings page lists it, without its arguments or
/// answer. A traffic flow read also records the flow and scopes read so the
/// audit list can jump back to that flow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RecentAccess {
    /// Unix milliseconds.
    pub at: i64,
    /// The program that started the bridge, as GoodGood names it; None when
    /// it could not be told.
    pub client: Option<String>,
    /// The MCP tool name, as the client called it.
    pub tool: String,
    /// False when the query was refused.
    pub ok: bool,
    /// Captured flow read by this query, when it asked for one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<u64>,
    /// Capture time of that flow, to tell when a later capture reused its ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_time: Option<u64>,
    /// The scopes the AI client read from that flow.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
}

impl Query {
    /// The MCP tool name the query answers, or None for the bridge's own
    /// proposal status poll, which is not a tool call.
    pub fn tool_name(&self) -> Option<&'static str> {
        Some(match self {
            Query::Overview => "get_overview",
            Query::Hardware { .. } => "get_hardware",
            Query::Processes { .. } => "list_processes",
            Query::Process { .. } => "get_process",
            Query::HistoryMetrics { .. } => "list_history_metrics",
            Query::HistorySeries { .. } => "get_history_series",
            Query::HistoryEvents { .. } => "find_history_events",
            Query::HistoryProcesses { .. } => "get_history_processes",
            Query::ProcessHistory { .. } => "get_process_history",
            Query::HistoryMoment { .. } => "get_history_moment",
            Query::Services { .. } => "list_services",
            Query::Startup => "list_startup_items",
            Query::TrafficDiagnosis => "get_traffic_diagnosis",
            Query::TrafficRequests { .. } => "list_traffic_requests",
            Query::TrafficFlow { .. } => "get_traffic_flow",
            Query::ProposeAction { .. } => "propose_process_action",
            Query::ActionStatus { .. } => return None,
        })
    }

    /// Whether the query reads captured traffic, which the traffic access
    /// switch and scope defaults govern.
    pub fn reads_traffic(&self) -> bool {
        matches!(
            self,
            Query::TrafficDiagnosis | Query::TrafficRequests { .. } | Query::TrafficFlow { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_of_another_protocol_is_refused_before_its_query_is_read() {
        let bytes =
            serde_json::to_vec(&json!({"protocol": 99, "query": {"kind": "teleport"}})).unwrap();
        let Err(Reply::Refused { reason, .. }) = read_request(&bytes) else {
            panic!("accepted");
        };
        assert_eq!(reason, Refusal::Protocol);
        // The protocol is checked before the query, even without one.
        let bytes = serde_json::to_vec(&json!({"protocol": PROTOCOL + 1})).unwrap();
        let Err(Reply::Refused { reason, .. }) = read_request(&bytes) else {
            panic!("accepted");
        };
        assert_eq!(reason, Refusal::Protocol);
    }

    #[test]
    fn a_request_round_trips() {
        let request = Request {
            protocol: PROTOCOL,
            query: Query::Processes {
                sort: ProcessSort::Memory,
                limit: 5,
                name: Some("chrome".into()),
                by_name: true,
                path: Some(r"C:\Apps".into()),
                pid: Some(42),
                parent_pid: Some(4),
                offset: 10,
            },
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        assert_eq!(read_request(&bytes).unwrap(), request);
    }

    #[test]
    fn every_query_round_trips() {
        for query in [
            Query::Overview,
            Query::Hardware { section: None },
            Query::Hardware {
                section: Some(HardwareSection::Gpu),
            },
            Query::Process { pid: 4 },
            Query::HistoryMetrics { from: 1, to: 2 },
            Query::HistorySeries {
                metrics: SeriesMetrics::Keys(vec!["cpu".into()]),
                from: 1,
                to: 2,
                points: 60,
            },
            Query::HistoryEvents {
                from: 1,
                to: 2,
                limit: 20,
            },
            Query::HistoryProcesses {
                from: 1,
                to: 2,
                sort: HistorySort::Gpu,
                limit: 15,
            },
            Query::ProcessHistory {
                pid: 8,
                create_time: Some(123),
                name: Some("app.exe".into()),
                metrics: vec![ProcessMetric::Cpu, ProcessMetric::Memory],
                from: 1,
                to: 2,
                points: 60,
            },
            Query::HistoryMoment { at: 1, limit: 15 },
            Query::Services {
                state: Some("running".into()),
                name: None,
                limit: 50,
            },
            Query::Startup,
            Query::TrafficFlow {
                id: 7,
                scopes: vec![TrafficScope::Metadata, TrafficScope::ResponseBody],
                include_sensitive: false,
                offset: 0,
                limit: 50,
                max_chars: 4096,
            },
            Query::ProposeAction {
                pid: 1234,
                action: ProcessAction::EfficiencyMode { enabled: true },
                reason: "Reduce background CPU use.".into(),
            },
            Query::ProposeAction {
                pid: 1234,
                action: ProcessAction::Priority {
                    priority: ActionPriority::BelowNormal,
                },
                reason: "Keep the game responsive.".into(),
            },
            Query::ProposeAction {
                pid: 1234,
                action: ProcessAction::Affinity {
                    group: 0,
                    mask: 0x3,
                },
                reason: "Leave the other cores free.".into(),
            },
            Query::ProposeAction {
                pid: 1234,
                action: ProcessAction::Terminate,
                reason: "The program is not responding.".into(),
            },
            Query::ActionStatus {
                id: "proposal-1".into(),
            },
        ] {
            let request = Request {
                protocol: PROTOCOL,
                query,
            };
            let bytes = serde_json::to_vec(&request).unwrap();
            assert_eq!(read_request(&bytes).unwrap(), request);
        }
    }

    #[test]
    fn process_actions_have_a_stable_wire_shape() {
        assert_eq!(
            serde_json::to_value(ProcessAction::EfficiencyMode { enabled: true }).unwrap(),
            json!({"action": "efficiencyMode", "enabled": true})
        );
        assert_eq!(
            serde_json::to_value(ProcessAction::Priority {
                priority: ActionPriority::High
            })
            .unwrap(),
            json!({"action": "priority", "priority": "high"})
        );
        assert_eq!(
            serde_json::to_value(ProcessAction::Affinity { group: 1, mask: 3 }).unwrap(),
            json!({"action": "affinity", "group": 1, "mask": 3})
        );
        assert_eq!(
            serde_json::to_value(ProcessAction::Terminate).unwrap(),
            json!({"action": "terminate"})
        );
        // Realtime is not offered in the wire type either.
        assert!(serde_json::from_value::<ActionPriority>(json!("realtime")).is_err());
        let query = serde_json::from_value::<Query>(json!({
            "kind": "proposeAction",
            "pid": 8,
            "action": {"action": "priority", "priority": "realtime"},
            "reason": "faster",
        }));
        assert!(query.is_err());
        let status = ProposalStatus {
            status: ProposalState::Approved,
            action: Some(ProcessAction::Terminate),
            target: Some(TargetIdentity {
                pid: 8,
                create_time: 1_700_000_000_000,
                path: r"C:\Program Files\Example\example.exe".into(),
                name: "example.exe".into(),
            }),
        };
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(
            value,
            json!({
                "status": "approved",
                "action": {"action": "terminate"},
                "target": {
                    "pid": 8,
                    "createTime": 1_700_000_000_000_i64,
                    "path": r"C:\Program Files\Example\example.exe",
                    "name": "example.exe",
                },
            })
        );
        assert_eq!(
            serde_json::from_value::<ProposalStatus>(value).unwrap(),
            status
        );
        let pending = ProposalStatus {
            status: ProposalState::Pending,
            action: None,
            target: None,
        };
        assert_eq!(
            serde_json::to_value(&pending).unwrap(),
            json!({"status": "pending"})
        );
    }

    #[test]
    fn recent_queries_carry_only_the_tool_and_outcome() {
        let status = AccessStatus {
            recent: vec![RecentAccess {
                at: 1_700_000_000_000,
                client: Some("Example Client".into()),
                tool: "get_overview".into(),
                ok: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(
            value["recent"][0],
            json!({
                "at": 1_700_000_000_000_i64,
                "client": "Example Client",
                "tool": "get_overview",
                "ok": true,
            })
        );
        assert_eq!(Query::Overview.tool_name(), Some("get_overview"));
        assert_eq!(
            Query::ProposeAction {
                pid: 4,
                action: ProcessAction::Terminate,
                reason: "private reason".into(),
            }
            .tool_name(),
            Some("propose_process_action")
        );
        assert_eq!(Query::ActionStatus { id: "p".into() }.tool_name(), None);
    }

    #[test]
    fn there_is_no_npu_metric_to_serialize() {
        let bytes = serde_json::to_vec(&json!({
            "protocol": PROTOCOL,
            "query": {
                "kind": "processes",
                "sort": "npu",
                "limit": 5,
                "name": null,
                "byName": false,
                "path": null,
                "pid": null,
                "parentPid": null,
                "offset": 0,
            }
        }))
        .unwrap();
        let Err(Reply::Refused { reason, .. }) = read_request(&bytes) else {
            panic!("accepted an NPU sort");
        };
        assert_eq!(reason, Refusal::Invalid);
        // The sort values GoodGood does collect serialize in camelCase.
        for (value, expected) in [
            ("cpu", ProcessSort::Cpu),
            ("memory", ProcessSort::Memory),
            ("disk", ProcessSort::Disk),
            ("network", ProcessSort::Network),
            ("gpu", ProcessSort::Gpu),
        ] {
            assert_eq!(
                serde_json::from_value::<ProcessSort>(json!(value)).unwrap(),
                expected
            );
            assert_eq!(
                serde_json::from_value::<HistorySort>(json!(value)).unwrap(),
                match expected {
                    ProcessSort::Cpu => HistorySort::Cpu,
                    ProcessSort::Memory => HistorySort::Memory,
                    ProcessSort::Disk => HistorySort::Disk,
                    ProcessSort::Network => HistorySort::Network,
                    ProcessSort::Gpu => HistorySort::Gpu,
                }
            );
        }
        assert!(serde_json::from_value::<HistorySort>(json!("cpuPeak")).is_err());
    }

    #[test]
    fn requests_and_replies_have_size_limits() {
        assert_eq!(MAX_REQUEST, 64 * 1024);
        assert_eq!(MAX_REPLY, 1024 * 1024);
        let request = Request {
            protocol: PROTOCOL,
            query: Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 1,
                name: Some("x".repeat(MAX_REQUEST)),
                by_name: false,
                path: None,
                pid: None,
                parent_pid: None,
                offset: 0,
            },
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        assert!(bytes.len() > MAX_REQUEST);
        let Err(Reply::Refused { reason, message }) = read_request(&bytes) else {
            panic!("accepted an oversized request");
        };
        assert_eq!(reason, Refusal::Invalid);
        assert!(message.contains("too large"));
        // A reply is bounded by MAX_REPLY when the host sends it; the type
        // itself carries arbitrary JSON.
        let reply = Reply::Answer(json!({"ok": true}));
        let bytes = serde_json::to_vec(&reply).unwrap();
        assert!(bytes.len() <= MAX_REPLY);
    }

    #[test]
    fn malformed_json_and_unknown_queries_are_invalid() {
        for body in [
            "not json".to_owned(),
            format!(r#"{{"protocol": {PROTOCOL}, "query": {{"kind": "teleport"}}}}"#),
            format!(r#"{{"protocol": {PROTOCOL}, "query": {{"kind": "overview"}}, "extra": 1}}"#),
            format!(r#"{{"protocol": {PROTOCOL}}}"#),
        ] {
            let Err(Reply::Refused { reason, .. }) = read_request(body.as_bytes()) else {
                panic!("accepted {body}");
            };
            assert_eq!(reason, Refusal::Invalid);
        }
    }

    #[test]
    fn a_client_is_told_the_program_and_its_arguments() {
        let status = AccessStatus {
            program: r"C:\Program Files\GoodGood\GoodGood.exe".into(),
            args: vec!["--mcp".into()],
            ..Default::default()
        };
        assert_eq!(
            status.command_line(),
            r#""C:\Program Files\GoodGood\GoodGood.exe" --mcp"#
        );
        let config: Value = serde_json::from_str(&status.client_config()).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"goodgood": {"command": r"C:\Program Files\GoodGood\GoodGood.exe", "args": ["--mcp"]}}})
        );
    }
}
