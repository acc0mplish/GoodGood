//! Traffic diagnosis, host health and baseline comparison.
//!
//! The proxy sees HTTP(S) requests and their outcomes; it does not see
//! packets. Findings here therefore describe what the proxy observed: failed
//! upstream connections and TLS handshakes, repeated server errors, slow
//! responses above an explicit limit, and user rules. Every finding carries
//! its evidence row IDs and how firm it is (observed, inferred, unknown or
//! an insufficient sample). This module is pure: callers pass the rows and
//! configuration, so the interface, JSON export and AI answers share one
//! model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Version of the diagnosis document shared by the interface and exports.
pub const DIAGNOSIS_SCHEMA_VERSION: u32 = 1;
/// Format name written to a saved baseline file.
pub const BASELINE_FORMAT: &str = "goodgood-traffic-baseline";
/// Version of the baseline file format.
pub const BASELINE_VERSION: u32 = 1;
/// Fewer completed responses than this are an insufficient sample.
pub const MIN_LATENCY_SAMPLES: usize = 3;
/// A request slower than this is counted as slow.
pub const SLOW_REQUEST_MS: u64 = 1000;
/// Host p95 at or above this is a slow-response finding.
pub const SLOW_P95_MS: u64 = 2000;
/// Slow requests needed for a finding even when p95 is below the limit.
pub const SLOW_COUNT_LIMIT: usize = 3;
/// Fewer finished requests than this are an insufficient baseline sample.
pub const MIN_ROUTE_SAMPLES: usize = 3;
/// Limits on user rules.
pub const MAX_RULES: usize = 50;
pub const MAX_CONDITIONS: usize = 20;
/// Defaults for comparing against a baseline.
pub const DEFAULT_LATENCY_MS: u64 = 200;
pub const DEFAULT_LATENCY_PERCENT: f64 = 20.0;
pub const DEFAULT_ERROR_RATE: f64 = 0.05;
/// At most this many row IDs are carried in one finding.
const MAX_EVIDENCE: usize = 50;
/// The most routes a baseline file may carry.
const MAX_BASELINE_ROUTES: usize = 2000;

/// Why a captured flow ended, kept apart from the transport error code so a
/// timeout, an upstream TLS failure and a client cancellation stay distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EndReason {
    Normal,
    UpstreamError,
    UpstreamReadFailed,
    DownstreamWriteFailed,
    Timeout,
    ClientCancelled,
    Aborted,
    LocalError,
}

impl EndReason {
    pub fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::UpstreamError => "upstreamError",
            Self::UpstreamReadFailed => "upstreamReadFailed",
            Self::DownstreamWriteFailed => "downstreamWriteFailed",
            Self::Timeout => "timeout",
            Self::ClientCancelled => "clientCancelled",
            Self::Aborted => "aborted",
            Self::LocalError => "localError",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim() {
            "normal" => Some(Self::Normal),
            "upstreamError" => Some(Self::UpstreamError),
            "upstreamReadFailed" => Some(Self::UpstreamReadFailed),
            "downstreamWriteFailed" => Some(Self::DownstreamWriteFailed),
            "timeout" => Some(Self::Timeout),
            "clientCancelled" => Some(Self::ClientCancelled),
            "aborted" => Some(Self::Aborted),
            "localError" => Some(Self::LocalError),
            _ => None,
        }
    }
}

/// Classifies the observed end of a flow. A flow still in flight has no end
/// reason; an HTTP 5xx response is an upstream error even though the relay
/// itself completed.
pub fn end_reason(error: Option<&str>, finished: bool, status: Option<u16>) -> Option<EndReason> {
    if let Some(code) = error.map(str::trim).filter(|code| !code.is_empty()) {
        return Some(match code {
            "upstreamTimeout" | "tlsTimeout" | "replayTimeout" => EndReason::Timeout,
            "upstreamReadFailed" | "upstreamClosed" | "responseRelayFailed" => {
                EndReason::UpstreamReadFailed
            }
            "downstreamWriteFailed" | "clientWriteFailed" => EndReason::DownstreamWriteFailed,
            "clientCancelled" => EndReason::ClientCancelled,
            "aborted" => EndReason::Aborted,
            "tlsUnavailable" | "caUnavailable" | "runtimeUnavailable" | "storeUnavailable"
            | "installFailed" | "invalidPort" | "localError" => EndReason::LocalError,
            "upstreamTls"
            | "upstreamName"
            | "rootsUnavailable"
            | "tlsHandshakeFailed"
            | "upstreamUnavailable"
            | "upstreamWriteFailed"
            | "upstreamProtocol"
            | "bodyRelayFailed"
            | "replayConnectFailed"
            | "replayTlsFailed"
            | "replayResponseFailed"
            | "replayUnsupported"
            | "websocketRelayFailed" => EndReason::UpstreamError,
            _ => EndReason::LocalError,
        });
    }
    if !finished {
        return None;
    }
    if status.is_some_and(|status| (500..=599).contains(&status)) {
        return Some(EndReason::UpstreamError);
    }
    Some(EndReason::Normal)
}

/// Time spent in each measurable stage of one request, in milliseconds.
///
/// A stage that was not measured is `None`, never 0. A reused upstream
/// connection has `reused_connection` set and no connection stages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Timings {
    pub dns_ms: Option<u64>,
    pub tcp_ms: Option<u64>,
    pub tls_ms: Option<u64>,
    pub send_ms: Option<u64>,
    pub wait_ms: Option<u64>,
    pub receive_ms: Option<u64>,
    pub reused_connection: bool,
    /// Time until the local CONNECT tunnel answered 200.
    pub connect_tunnel_ms: Option<u64>,
    /// Time from response headers until the first upstream body byte.
    pub first_body_ms: Option<u64>,
    /// Time to write the response head downstream.
    pub first_write_ms: Option<u64>,
    /// Time to flush the first downstream write.
    pub flush_ms: Option<u64>,
    /// Local proxy processing before upstream I/O.
    pub local_ms: Option<u64>,
    /// Time rewriting rules took, when a rule engine is present.
    pub rule_ms: Option<u64>,
    /// Time a request waited at a breakpoint, when breakpoints are present.
    pub breakpoint_ms: Option<u64>,
    /// Time the request body finished sending upstream.
    pub request_body_done_ms: Option<u64>,
    /// Time from response headers until the first SSE event.
    pub sse_first_event_ms: Option<u64>,
    /// Time from response headers until the last SSE comment.
    pub sse_last_comment_ms: Option<u64>,
    /// Unix milliseconds when a WebSocket closed.
    pub websocket_closed_at: Option<u64>,
}

impl Timings {
    /// Whether any stage or a reused connection was recorded.
    pub fn is_empty(&self) -> bool {
        !self.reused_connection
            && self.dns_ms.is_none()
            && self.tcp_ms.is_none()
            && self.tls_ms.is_none()
            && self.send_ms.is_none()
            && self.wait_ms.is_none()
            && self.receive_ms.is_none()
            && self.connect_tunnel_ms.is_none()
            && self.first_body_ms.is_none()
            && self.first_write_ms.is_none()
            && self.flush_ms.is_none()
            && self.local_ms.is_none()
            && self.rule_ms.is_none()
            && self.breakpoint_ms.is_none()
            && self.request_body_done_ms.is_none()
            && self.sse_first_event_ms.is_none()
            && self.sse_last_comment_ms.is_none()
            && self.websocket_closed_at.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingKind {
    ConnectionFailed,
    TlsFailed,
    ServerError,
    SlowResponse,
    CertificateExpiring,
    UserRule,
}

impl FindingKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::ConnectionFailed => "connectionFailed",
            Self::TlsFailed => "tlsFailed",
            Self::ServerError => "serverError",
            Self::SlowResponse => "slowResponse",
            Self::CertificateExpiring => "certificateExpiring",
            Self::UserRule => "userRule",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    ActionNeeded,
    Attention,
    Note,
}

impl Severity {
    pub fn key(self) -> &'static str {
        match self {
            Self::ActionNeeded => "actionNeeded",
            Self::Attention => "attention",
            Self::Note => "note",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Certainty {
    Observed,
    Inferred,
    Unknown,
    InsufficientSample,
}

impl Certainty {
    pub fn key(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::Inferred => "inferred",
            Self::Unknown => "unknown",
            Self::InsufficientSample => "insufficientSample",
        }
    }
}

/// One finding in the diagnosis panel and the report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// Stable key for drawing, derived from the kind and host.
    pub id: String,
    pub kind: FindingKind,
    pub severity: Severity,
    pub certainty: Certainty,
    pub host: String,
    pub count: usize,
    pub evidence_ids: Vec<u64>,
    /// The proxy error code for connection and TLS failures.
    pub error: Option<String>,
    /// Numeric facts backing the finding (status, p95Ms, samples, ...).
    pub params: BTreeMap<String, Value>,
    pub known_service: bool,
    pub rule_name: Option<String>,
    pub rule_category: Option<String>,
    pub next_action: Option<String>,
}

/// Latency and outcome figures of one host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHealth {
    pub host: String,
    /// Every captured request for this host.
    pub requests: usize,
    /// Finished requests, including failed ones.
    pub finished: usize,
    /// Requests still in flight.
    pub active: usize,
    /// WebSocket requests, kept out of latency percentiles.
    pub websocket: usize,
    /// Finished HTTP responses used for the latency percentiles (proxy
    /// errors and WebSocket are excluded).
    pub completed: usize,
    pub proxy_errors: usize,
    pub status_2xx: usize,
    pub status_3xx: usize,
    pub status_4xx: usize,
    pub status_5xx: usize,
    /// Proxy errors plus 5xx responses.
    pub errors: usize,
    /// `errors / finished`, or `None` when nothing finished.
    pub error_rate: Option<f64>,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub p99_ms: Option<u64>,
    pub bytes: u64,
    pub first_time: Option<u64>,
    pub last_time: Option<u64>,
    pub sample_sufficient: bool,
    pub known_service: bool,
}

/// What the capture covers and its limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub rows: usize,
    pub limit: usize,
    pub dropped: u64,
    pub running: bool,
    pub proxy_only: bool,
    pub from: Option<u64>,
    pub to: Option<u64>,
}

/// Limits used for the slow-response finding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosisThresholds {
    pub slow_ms: u64,
    pub slow_p95_ms: u64,
    pub min_samples: usize,
}

impl Default for DiagnosisThresholds {
    fn default() -> Self {
        Self {
            slow_ms: SLOW_REQUEST_MS,
            slow_p95_ms: SLOW_P95_MS,
            min_samples: MIN_LATENCY_SAMPLES,
        }
    }
}

/// A malformed user rule and why it was skipped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleError {
    pub index: usize,
    pub reason: String,
}

/// The complete diagnosis shared by the interface, JSON export and AI access.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficDiagnosis {
    pub schema_version: u32,
    pub generated_at: u64,
    pub coverage: Coverage,
    pub thresholds: DiagnosisThresholds,
    pub hosts: Vec<HostHealth>,
    pub findings: Vec<Finding>,
    pub known_services: Vec<String>,
    pub rule_errors: Vec<RuleError>,
}

/// Configuration for one diagnosis run.
#[derive(Clone, Debug, Default)]
pub struct DiagnosisOptions {
    pub known_services: Vec<String>,
    pub rules: Vec<Value>,
    pub thresholds: DiagnosisThresholds,
}

/// Output figures of one host and route, also stored in a baseline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteHealth {
    pub host: String,
    pub method: String,
    /// The path without its query string.
    pub path: String,
    pub requests: usize,
    pub finished: usize,
    pub active: usize,
    pub websocket: usize,
    pub completed: usize,
    pub proxy_errors: usize,
    pub status_2xx: usize,
    pub status_3xx: usize,
    pub status_4xx: usize,
    pub status_5xx: usize,
    pub errors: usize,
    pub error_rate: Option<f64>,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub p99_ms: Option<u64>,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineCapture {
    pub from: Option<u64>,
    pub to: Option<u64>,
    pub finished: usize,
}

/// A normal capture saved without bodies, headers, cookies or query values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Baseline {
    pub format: String,
    pub version: u32,
    pub created_at: u64,
    pub capture: BaselineCapture,
    pub routes: Vec<RouteHealth>,
}

impl Baseline {
    /// Checks the format name, version and shape of a baseline read from a
    /// file. Returns a stable reason code on failure.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.format != BASELINE_FORMAT {
            return Err("notBaseline");
        }
        if self.version != BASELINE_VERSION {
            return Err("baselineVersion");
        }
        if self.routes.len() > MAX_BASELINE_ROUTES {
            return Err("baselineTooLarge");
        }
        for route in &self.routes {
            if route.host.is_empty() || route.method.is_empty() || route.path.len() > 2048 {
                return Err("baselineInvalid");
            }
            if route.host.len() > 512 || route.method.len() > 32 {
                return Err("baselineInvalid");
            }
        }
        Ok(())
    }
}

/// Tolerances for judging a route against a baseline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareLimits {
    /// Latency increase in milliseconds that is acceptable.
    pub latency_ms: u64,
    /// Latency increase in percent that is acceptable.
    pub latency_percent: f64,
    /// Error-rate increase that is acceptable (0..=1).
    pub error_rate: f64,
}

impl Default for CompareLimits {
    fn default() -> Self {
        Self {
            latency_ms: DEFAULT_LATENCY_MS,
            latency_percent: DEFAULT_LATENCY_PERCENT,
            error_rate: DEFAULT_ERROR_RATE,
        }
    }
}

impl CompareLimits {
    pub fn sanitized(mut self) -> Self {
        self.latency_ms = self.latency_ms.min(600_000);
        if !self.latency_percent.is_finite() || self.latency_percent < 0. {
            self.latency_percent = DEFAULT_LATENCY_PERCENT;
        }
        self.latency_percent = self.latency_percent.min(10_000.);
        if !self.error_rate.is_finite() || self.error_rate < 0. {
            self.error_rate = DEFAULT_ERROR_RATE;
        }
        self.error_rate = self.error_rate.min(1.);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    Same,
    Slower,
    ErrorIncreased,
    Disappeared,
    New,
    InsufficientSample,
}

impl Verdict {
    pub fn key(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Slower => "slower",
            Self::ErrorIncreased => "errorIncreased",
            Self::Disappeared => "disappeared",
            Self::New => "new",
            Self::InsufficientSample => "insufficientSample",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteVerdict {
    pub host: String,
    pub method: String,
    pub path: String,
    pub verdict: Verdict,
    pub baseline: Option<RouteHealth>,
    pub current: Option<RouteHealth>,
    pub latency_delta_ms: Option<i64>,
    pub latency_delta_percent: Option<f64>,
    pub error_rate_delta: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareCounts {
    pub same: usize,
    pub slower: usize,
    pub error_increased: usize,
    pub disappeared: usize,
    pub new: usize,
    pub insufficient_sample: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareReport {
    pub baseline_created_at: u64,
    pub limits: CompareLimits,
    pub counts: CompareCounts,
    pub routes: Vec<RouteVerdict>,
}

/// One parsed user rule.
#[derive(Clone, Debug, PartialEq)]
pub struct TrafficRule {
    pub name: String,
    pub severity: Severity,
    pub category: Option<String>,
    pub match_all: bool,
    pub conditions: Vec<RuleCondition>,
    pub action: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleCondition {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleField {
    Host,
    Method,
    Path,
    Status,
    Error,
    ErrorKind,
    EndReason,
    ElapsedMs,
    DnsMs,
    TcpMs,
    TlsMs,
    SendMs,
    WaitMs,
    ReceiveMs,
    ConnectTunnelMs,
    FirstBodyMs,
    FirstWriteMs,
    FlushMs,
    LocalMs,
    RuleMs,
    BreakpointMs,
    RequestBodyDoneMs,
    SseFirstEventMs,
    SseLastCommentMs,
    WebsocketClosedAt,
    RequestSize,
    ResponseSize,
}

impl RuleField {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "host" => Some(Self::Host),
            "method" => Some(Self::Method),
            "path" => Some(Self::Path),
            "status" => Some(Self::Status),
            "error" => Some(Self::Error),
            "errorKind" => Some(Self::ErrorKind),
            "endReason" => Some(Self::EndReason),
            "elapsedMs" => Some(Self::ElapsedMs),
            "dnsMs" => Some(Self::DnsMs),
            "tcpMs" => Some(Self::TcpMs),
            "tlsMs" => Some(Self::TlsMs),
            "sendMs" => Some(Self::SendMs),
            "waitMs" => Some(Self::WaitMs),
            "receiveMs" => Some(Self::ReceiveMs),
            "connectTunnelMs" => Some(Self::ConnectTunnelMs),
            "firstBodyMs" => Some(Self::FirstBodyMs),
            "firstWriteMs" => Some(Self::FirstWriteMs),
            "flushMs" => Some(Self::FlushMs),
            "localMs" => Some(Self::LocalMs),
            "ruleMs" => Some(Self::RuleMs),
            "breakpointMs" => Some(Self::BreakpointMs),
            "requestBodyDoneMs" => Some(Self::RequestBodyDoneMs),
            "sseFirstEventMs" => Some(Self::SseFirstEventMs),
            "sseLastCommentMs" => Some(Self::SseLastCommentMs),
            "websocketClosedAt" => Some(Self::WebsocketClosedAt),
            "requestSize" => Some(Self::RequestSize),
            "responseSize" => Some(Self::ResponseSize),
            _ => None,
        }
    }

    fn numeric(self) -> bool {
        !matches!(
            self,
            Self::Host
                | Self::Method
                | Self::Path
                | Self::Error
                | Self::ErrorKind
                | Self::EndReason
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleOp {
    Eq,
    Ne,
    Contains,
    Prefix,
    Suffix,
    In,
    Gte,
    Lte,
    Between,
}

impl RuleOp {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "eq" => Some(Self::Eq),
            "ne" => Some(Self::Ne),
            "contains" => Some(Self::Contains),
            "prefix" => Some(Self::Prefix),
            "suffix" => Some(Self::Suffix),
            "in" => Some(Self::In),
            "gte" => Some(Self::Gte),
            "lte" => Some(Self::Lte),
            "between" => Some(Self::Between),
            _ => None,
        }
    }

    fn numeric_only(self) -> bool {
        matches!(self, Self::Gte | Self::Lte | Self::Between)
    }

    fn text_only(self) -> bool {
        matches!(self, Self::Contains | Self::Prefix | Self::Suffix)
    }
}

/// What one exchange exposes to diagnosis. Kept separate from `Exchange` so
/// the pure functions can be tested without proxy sockets.
#[derive(Clone, Debug, Default)]
pub struct RowFacts {
    pub id: u64,
    pub time: u64,
    pub method: String,
    pub host: String,
    pub path: String,
    pub status: Option<u16>,
    pub elapsed_ms: Option<u64>,
    pub size: usize,
    pub request_size: usize,
    pub error: Option<String>,
    pub finished: bool,
    pub websocket: bool,
    pub timings: Timings,
    /// Classified end of the flow, if it finished or failed.
    pub end_reason: Option<EndReason>,
    /// Upstream TLS certificate notAfter, Unix milliseconds.
    pub certificate_expires_at: Option<u64>,
}

impl RowFacts {
    fn error_kind(&self) -> &'static str {
        match self.error.as_deref() {
            Some(code) if is_tls_error(code) => "tls",
            Some(code) if is_connection_error(code) => "connection",
            Some(_) => "other",
            None => "",
        }
    }

    fn completed(&self) -> bool {
        self.finished
            && !self.websocket
            && self.error.is_none()
            && self.status.is_some()
            && self.elapsed_ms.is_some()
    }

    fn failed(&self) -> bool {
        self.error.is_some()
    }

    fn status_5xx(&self) -> bool {
        self.status
            .is_some_and(|status| (500..=599).contains(&status))
    }
}

fn is_tls_error(code: &str) -> bool {
    matches!(code, "upstreamTls" | "upstreamName" | "rootsUnavailable")
        || code.eq_ignore_ascii_case("replayTlsFailed")
}

fn is_connection_error(code: &str) -> bool {
    matches!(
        code,
        "upstreamTimeout"
            | "upstreamUnavailable"
            | "upstreamClosed"
            | "upstreamProtocol"
            | "upstreamWriteFailed"
            | "bodyRelayFailed"
            | "responseRelayFailed"
            | "upstreamReadFailed"
            | "downstreamWriteFailed"
            | "clientCancelled"
            | "websocketRelayFailed"
    ) || matches!(code, "replayConnectFailed" | "replayTimeout")
}

fn normalize_host(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

fn path_without_query(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or(path)
}

/// Nearest-rank percentile: the value at `ceil(p * n)` in ascending order.
pub fn percentile(sorted: &[u64], p: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let p = p.clamp(0., 1.);
    let rank = ((p * sorted.len() as f64).ceil() as usize).max(1);
    sorted.get(rank.min(sorted.len()) - 1).copied()
}

fn percentiles(values: &mut [u64]) -> (Option<u64>, Option<u64>, Option<u64>) {
    values.sort_unstable();
    (
        percentile(values, 0.5),
        percentile(values, 0.95),
        percentile(values, 0.99),
    )
}

fn status_bucket(row: &RowFacts) -> StatusBucket {
    match row.status {
        Some(200..=299) => StatusBucket::Two,
        Some(300..=399) => StatusBucket::Three,
        Some(400..=499) => StatusBucket::Four,
        Some(500..=599) => StatusBucket::Five,
        _ => StatusBucket::Other,
    }
}

#[derive(Clone, Copy)]
enum StatusBucket {
    Two,
    Three,
    Four,
    Five,
    Other,
}

#[derive(Default)]
struct Accumulator {
    host: String,
    requests: usize,
    finished: usize,
    active: usize,
    websocket: usize,
    proxy_errors: usize,
    status_2xx: usize,
    status_3xx: usize,
    status_4xx: usize,
    status_5xx: usize,
    bytes: u64,
    latencies: Vec<u64>,
    first_time: Option<u64>,
    last_time: Option<u64>,
}

impl Accumulator {
    fn add(&mut self, row: &RowFacts) {
        self.requests += 1;
        if row.finished {
            self.finished += 1;
        } else {
            self.active += 1;
        }
        if row.websocket {
            self.websocket += 1;
        }
        if row.failed() {
            self.proxy_errors += 1;
        }
        match status_bucket(row) {
            StatusBucket::Two => self.status_2xx += 1,
            StatusBucket::Three => self.status_3xx += 1,
            StatusBucket::Four => self.status_4xx += 1,
            StatusBucket::Five => self.status_5xx += 1,
            StatusBucket::Other => {}
        }
        if row.completed()
            && let Some(elapsed) = row.elapsed_ms
        {
            self.latencies.push(elapsed);
        }
        self.bytes = self.bytes.saturating_add(row.size as u64);
        self.first_time = Some(self.first_time.map_or(row.time, |t| t.min(row.time)));
        self.last_time = Some(self.last_time.map_or(row.time, |t| t.max(row.time)));
    }

    fn health(mut self) -> HostHealth {
        let completed = self.latencies.len();
        let (p50_ms, p95_ms, p99_ms) = percentiles(&mut self.latencies);
        let errors = self.proxy_errors + self.status_5xx;
        HostHealth {
            host: self.host,
            requests: self.requests,
            finished: self.finished,
            active: self.active,
            websocket: self.websocket,
            completed,
            proxy_errors: self.proxy_errors,
            status_2xx: self.status_2xx,
            status_3xx: self.status_3xx,
            status_4xx: self.status_4xx,
            status_5xx: self.status_5xx,
            errors,
            error_rate: (self.finished > 0).then_some(errors as f64 / self.finished as f64),
            p50_ms,
            p95_ms,
            p99_ms,
            bytes: self.bytes,
            first_time: self.first_time,
            last_time: self.last_time,
            sample_sufficient: completed >= MIN_LATENCY_SAMPLES,
            known_service: false,
        }
    }
}

pub fn host_health(rows: &[RowFacts], known_services: &[String]) -> Vec<HostHealth> {
    let known: BTreeSet<String> = known_services
        .iter()
        .map(|host| normalize_host(host))
        .filter(|host| !host.is_empty())
        .collect();
    let mut hosts: BTreeMap<String, Accumulator> = BTreeMap::new();
    for row in rows {
        let key = normalize_host(&row.host);
        let entry = hosts.entry(key).or_insert_with(|| Accumulator {
            host: row.host.clone(),
            ..Accumulator::default()
        });
        entry.add(row);
    }
    let mut health: Vec<HostHealth> = hosts
        .into_iter()
        .map(|(key, acc)| {
            let mut health = acc.health();
            health.host = key;
            health.known_service = known.contains(&health.host);
            health
        })
        .collect();
    health.sort_by(|a, b| {
        b.errors
            .cmp(&a.errors)
            .then_with(|| b.finished.cmp(&a.finished))
            .then_with(|| a.host.cmp(&b.host))
    });
    health
}

pub fn route_health(rows: &[RowFacts]) -> Vec<RouteHealth> {
    let mut routes: BTreeMap<(String, String, String), Accumulator> = BTreeMap::new();
    for row in rows {
        let host = normalize_host(&row.host);
        let method = row.method.to_ascii_uppercase();
        let path = path_without_query(&row.path).to_owned();
        let entry = routes
            .entry((host, method, path))
            .or_insert_with(|| Accumulator {
                host: row.host.clone(),
                ..Accumulator::default()
            });
        entry.add(row);
    }
    routes
        .into_iter()
        .map(|((host, method, path), mut acc)| {
            let completed = acc.latencies.len();
            let (p50_ms, p95_ms, p99_ms) = percentiles(&mut acc.latencies);
            let errors = acc.proxy_errors + acc.status_5xx;
            RouteHealth {
                host,
                method,
                path,
                requests: acc.requests,
                finished: acc.finished,
                active: acc.active,
                websocket: acc.websocket,
                completed,
                proxy_errors: acc.proxy_errors,
                status_2xx: acc.status_2xx,
                status_3xx: acc.status_3xx,
                status_4xx: acc.status_4xx,
                status_5xx: acc.status_5xx,
                errors,
                error_rate: (acc.finished > 0).then_some(errors as f64 / acc.finished as f64),
                p50_ms,
                p95_ms,
                p99_ms,
                bytes: acc.bytes,
            }
        })
        .collect()
}

/// Builds the diagnosis for the captured rows.
pub fn diagnose(
    rows: &[RowFacts],
    options: &DiagnosisOptions,
    now: u64,
    running: bool,
    limit: usize,
    dropped: u64,
) -> TrafficDiagnosis {
    let known: BTreeSet<String> = options
        .known_services
        .iter()
        .map(|host| normalize_host(host))
        .filter(|host| !host.is_empty())
        .collect();
    let hosts = host_health(rows, &options.known_services);
    let thresholds = options.thresholds.clone();
    let mut findings = Vec::new();
    let mut errors: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
    let mut server_errors: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut slow_rows: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    let mut certificates: BTreeMap<String, (u64, Vec<u64>)> = BTreeMap::new();
    const CERT_WARN_MS: u64 = 14 * 24 * 3600 * 1000;
    const CERT_URGENT_MS: u64 = 3 * 24 * 3600 * 1000;
    for row in rows {
        let host = normalize_host(&row.host);
        if row.error.is_none()
            && let Some(expires) = row.certificate_expires_at
            && expires <= now.saturating_add(CERT_WARN_MS)
        {
            let entry = certificates
                .entry(host.clone())
                .or_insert((expires, Vec::new()));
            entry.0 = entry.0.min(expires);
            entry.1.push(row.id);
        }
        if let Some(code) = row.error.as_deref()
            && (is_tls_error(code) || is_connection_error(code))
        {
            errors
                .entry((host.clone(), code.to_owned()))
                .or_default()
                .push(row.id);
        }
        if row.finished && row.status_5xx() {
            server_errors.entry(host.clone()).or_default().push(row.id);
        }
        if row.completed()
            && let Some(elapsed) = row.elapsed_ms
            && elapsed >= thresholds.slow_ms
        {
            slow_rows
                .entry(host.clone())
                .or_default()
                .push((row.id, elapsed));
        }
    }
    for ((host, code), ids) in errors {
        let kind = if is_tls_error(&code) {
            FindingKind::TlsFailed
        } else {
            FindingKind::ConnectionFailed
        };
        let mut params = BTreeMap::new();
        if let Some(reason) = end_reason(Some(&code), true, None) {
            params.insert("endReason".into(), json!(reason.key()));
        }
        findings.push(Finding {
            id: format!("{}:{}:{}", kind.key(), host, code),
            kind,
            severity: Severity::ActionNeeded,
            certainty: Certainty::Observed,
            host,
            count: ids.len(),
            evidence_ids: evidence(ids),
            error: Some(code),
            params,
            known_service: false,
            rule_name: None,
            rule_category: None,
            next_action: None,
        });
    }
    for (host, ids) in server_errors {
        if ids.len() < 2 {
            continue;
        }
        let mut params = BTreeMap::new();
        params.insert("status".into(), json!(500));
        params.insert("count".into(), json!(ids.len()));
        findings.push(Finding {
            id: format!("{}:{}", FindingKind::ServerError.key(), host),
            kind: FindingKind::ServerError,
            severity: Severity::ActionNeeded,
            certainty: Certainty::Observed,
            host,
            count: ids.len(),
            evidence_ids: evidence(ids),
            error: None,
            params,
            known_service: false,
            rule_name: None,
            rule_category: None,
            next_action: None,
        });
    }
    for host in &hosts {
        if host.completed >= thresholds.min_samples {
            let Some(p95) = host.p95_ms else {
                continue;
            };
            let slow = slow_rows.get(&host.host).map_or(0, Vec::len);
            if p95 >= thresholds.slow_p95_ms || slow >= SLOW_COUNT_LIMIT {
                let ids: Vec<u64> = rows
                    .iter()
                    .filter(|row| {
                        normalize_host(&row.host) == host.host
                            && row.completed()
                            && row.elapsed_ms.is_some_and(|ms| ms >= thresholds.slow_ms)
                    })
                    .map(|row| row.id)
                    .collect();
                let mut params = BTreeMap::new();
                params.insert("p95Ms".into(), json!(p95));
                params.insert("samples".into(), json!(host.completed));
                params.insert("slowCount".into(), json!(slow));
                params.insert("slowMs".into(), json!(thresholds.slow_ms));
                findings.push(Finding {
                    id: format!("{}:{}", FindingKind::SlowResponse.key(), host.host),
                    kind: FindingKind::SlowResponse,
                    severity: Severity::Attention,
                    certainty: Certainty::Observed,
                    host: host.host.clone(),
                    count: slow,
                    evidence_ids: evidence(ids),
                    error: None,
                    params,
                    known_service: false,
                    rule_name: None,
                    rule_category: None,
                    next_action: None,
                });
            }
        } else if let Some(slow) = slow_rows.get(&host.host) {
            let ids: Vec<u64> = slow.iter().map(|(id, _)| *id).collect();
            let mut params = BTreeMap::new();
            params.insert("samples".into(), json!(host.completed));
            params.insert("slowMs".into(), json!(thresholds.slow_ms));
            findings.push(Finding {
                id: format!("{}:{}:sample", FindingKind::SlowResponse.key(), host.host),
                kind: FindingKind::SlowResponse,
                severity: Severity::Note,
                certainty: Certainty::InsufficientSample,
                host: host.host.clone(),
                count: ids.len(),
                evidence_ids: evidence(ids),
                error: None,
                params,
                known_service: false,
                rule_name: None,
                rule_category: None,
                next_action: None,
            });
        }
    }
    for (host, (expires, ids)) in certificates {
        let remaining = expires.saturating_sub(now);
        let mut params = BTreeMap::new();
        params.insert("expiresAt".into(), json!(expires));
        params.insert("daysLeft".into(), json!(remaining / (24 * 3600 * 1000)));
        findings.push(Finding {
            id: format!("{}:{}", FindingKind::CertificateExpiring.key(), host),
            kind: FindingKind::CertificateExpiring,
            severity: if remaining <= CERT_URGENT_MS {
                Severity::ActionNeeded
            } else {
                Severity::Attention
            },
            certainty: Certainty::Observed,
            host,
            count: ids.len(),
            evidence_ids: evidence(ids),
            error: None,
            params,
            known_service: false,
            rule_name: None,
            rule_category: None,
            next_action: None,
        });
    }
    let (rules, rule_errors) = parse_rules(&options.rules);
    for finding in &mut findings {
        finding.known_service = known.contains(&finding.host);
    }
    findings.extend(evaluate_rules(rows, &rules, &known));
    findings.sort_by(|a, b| {
        a.known_service
            .cmp(&b.known_service)
            .then_with(|| a.severity.cmp(&b.severity))
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.host.cmp(&b.host))
            .then_with(|| a.id.cmp(&b.id))
    });
    let from = rows.iter().map(|row| row.time).min();
    let to = rows.iter().map(|row| row.time).max();
    TrafficDiagnosis {
        schema_version: DIAGNOSIS_SCHEMA_VERSION,
        generated_at: now,
        coverage: Coverage {
            rows: rows.len(),
            limit,
            dropped,
            running,
            proxy_only: true,
            from,
            to,
        },
        thresholds,
        hosts,
        findings,
        known_services: options
            .known_services
            .iter()
            .map(|host| normalize_host(host))
            .filter(|host| !host.is_empty())
            .collect(),
        rule_errors,
    }
}

fn evidence(ids: Vec<u64>) -> Vec<u64> {
    ids.into_iter().take(MAX_EVIDENCE).collect()
}

pub fn parse_rules(raw: &[Value]) -> (Vec<TrafficRule>, Vec<RuleError>) {
    let mut rules = Vec::new();
    let mut errors = Vec::new();
    for (index, value) in raw.iter().enumerate() {
        if value.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        if rules.len() >= MAX_RULES {
            errors.push(RuleError {
                index,
                reason: "tooManyRules".into(),
            });
            continue;
        }
        match parse_rule(value) {
            Ok(rule) => rules.push(rule),
            Err(reason) => errors.push(RuleError {
                index,
                reason: reason.into(),
            }),
        }
    }
    (rules, errors)
}

fn bounded_text(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty() && text.chars().count() <= max).then(|| text.to_owned())
}

fn parse_rule(value: &Value) -> Result<TrafficRule, &'static str> {
    let object = value.as_object().ok_or("notObject")?;
    if object
        .get("enabled")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err("invalidEnabled");
    }
    let name = object
        .get("name")
        .and_then(|value| bounded_text(value, 200))
        .ok_or("missingName")?;
    let severity = match object
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("attention")
    {
        "actionNeeded" => Severity::ActionNeeded,
        "attention" => Severity::Attention,
        "note" => Severity::Note,
        _ => return Err("invalidSeverity"),
    };
    let category = match object.get("category") {
        None | Some(Value::Null) => None,
        Some(value) => Some(bounded_text(value, 60).ok_or("invalidCategory")?),
    };
    let action = match object.get("action") {
        None | Some(Value::Null) => None,
        Some(value) => Some(bounded_text(value, 200).ok_or("invalidAction")?),
    };
    let match_all = match object.get("match").and_then(Value::as_str).unwrap_or("all") {
        "all" => true,
        "any" => false,
        _ => return Err("invalidMatch"),
    };
    let conditions = object
        .get("conditions")
        .and_then(Value::as_array)
        .ok_or("missingConditions")?;
    if conditions.is_empty() || conditions.len() > MAX_CONDITIONS {
        return Err("invalidConditions");
    }
    let mut parsed = Vec::with_capacity(conditions.len());
    for condition in conditions {
        parsed.push(parse_condition(condition)?);
    }
    Ok(TrafficRule {
        name,
        severity,
        category,
        match_all,
        conditions: parsed,
        action,
    })
}

fn parse_condition(value: &Value) -> Result<RuleCondition, &'static str> {
    let object = value.as_object().ok_or("invalidCondition")?;
    let field = object
        .get("field")
        .and_then(Value::as_str)
        .and_then(RuleField::parse)
        .ok_or("invalidField")?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .and_then(RuleOp::parse)
        .ok_or("invalidOperator")?;
    let value = object.get("value").ok_or("missingValue")?;
    if field.numeric() && op.text_only() || !field.numeric() && op.numeric_only() {
        return Err("operatorForField");
    }
    validate_value(field, op, value)?;
    Ok(RuleCondition {
        field,
        op,
        value: value.clone(),
    })
}

fn validate_value(field: RuleField, op: RuleOp, value: &Value) -> Result<(), &'static str> {
    if op == RuleOp::In {
        let values = value.as_array().ok_or("invalidValue")?;
        if values.is_empty() || values.len() > 20 {
            return Err("invalidValue");
        }
        for item in values {
            validate_scalar(field, item)?;
        }
        return Ok(());
    }
    if op == RuleOp::Between {
        let values = value.as_array().ok_or("invalidValue")?;
        if values.len() != 2 {
            return Err("invalidValue");
        }
        let low = values[0].as_f64().ok_or("invalidValue")?;
        let high = values[1].as_f64().ok_or("invalidValue")?;
        if !number_ok(low) || !number_ok(high) || low > high {
            return Err("invalidValue");
        }
        return Ok(());
    }
    validate_scalar(field, value)
}

fn validate_scalar(field: RuleField, value: &Value) -> Result<(), &'static str> {
    if field.numeric() {
        let number = value.as_f64().ok_or("invalidValue")?;
        if !number_ok(number) {
            return Err("invalidValue");
        }
        if matches!(
            field,
            RuleField::ElapsedMs
                | RuleField::DnsMs
                | RuleField::TcpMs
                | RuleField::TlsMs
                | RuleField::SendMs
                | RuleField::WaitMs
                | RuleField::ReceiveMs
                | RuleField::ConnectTunnelMs
                | RuleField::FirstBodyMs
                | RuleField::FirstWriteMs
                | RuleField::FlushMs
                | RuleField::LocalMs
                | RuleField::RuleMs
                | RuleField::BreakpointMs
                | RuleField::RequestBodyDoneMs
                | RuleField::SseFirstEventMs
                | RuleField::SseLastCommentMs
                | RuleField::WebsocketClosedAt
                | RuleField::RequestSize
                | RuleField::ResponseSize
        ) && number < 0.
        {
            return Err("invalidValue");
        }
    } else {
        let text = value.as_str().ok_or("invalidValue")?;
        if text.chars().count() > 200 {
            return Err("invalidValue");
        }
    }
    Ok(())
}

fn number_ok(value: f64) -> bool {
    value.is_finite() && value.abs() <= 1e15
}

fn evaluate_rules(
    rows: &[RowFacts],
    rules: &[TrafficRule],
    known: &BTreeSet<String>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for rule in rules {
        let mut matches: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for row in rows {
            if !row.finished || !rule_matches(rule, row) {
                continue;
            }
            matches
                .entry(normalize_host(&row.host))
                .or_default()
                .push(row.id);
        }
        for (host, ids) in matches {
            findings.push(Finding {
                id: format!(
                    "{}:{}:{}",
                    FindingKind::UserRule.key(),
                    host,
                    rule.name.to_ascii_lowercase()
                ),
                kind: FindingKind::UserRule,
                severity: rule.severity,
                certainty: Certainty::Observed,
                host: host.clone(),
                count: ids.len(),
                evidence_ids: evidence(ids),
                error: None,
                params: BTreeMap::new(),
                known_service: known.contains(&host),
                rule_name: Some(rule.name.clone()),
                rule_category: rule.category.clone(),
                next_action: rule.action.clone(),
            });
        }
    }
    findings
}

fn rule_matches(rule: &TrafficRule, row: &RowFacts) -> bool {
    let test = |condition: &RuleCondition| condition_matches(condition, row);
    if rule.match_all {
        rule.conditions.iter().all(test)
    } else {
        rule.conditions.iter().any(test)
    }
}

fn condition_matches(condition: &RuleCondition, row: &RowFacts) -> bool {
    if condition.field.numeric() {
        let Some(actual) = numeric_field(condition.field, row) else {
            return false;
        };
        match condition.op {
            RuleOp::Eq => condition.value.as_f64() == Some(actual),
            RuleOp::Ne => condition
                .value
                .as_f64()
                .is_some_and(|value| value != actual),
            RuleOp::Gte => condition
                .value
                .as_f64()
                .is_some_and(|value| actual >= value),
            RuleOp::Lte => condition
                .value
                .as_f64()
                .is_some_and(|value| actual <= value),
            RuleOp::Between => condition.value.as_array().is_some_and(|bounds| {
                bounds.len() == 2
                    && bounds[0].as_f64().is_some_and(|low| actual >= low)
                    && bounds[1].as_f64().is_some_and(|high| actual <= high)
            }),
            RuleOp::In => condition
                .value
                .as_array()
                .is_some_and(|values| values.iter().any(|value| value.as_f64() == Some(actual))),
            _ => false,
        }
    } else {
        let actual = text_field(condition.field, row);
        let same = |value: &str| {
            if condition.field == RuleField::Path {
                actual == value
            } else {
                actual.eq_ignore_ascii_case(value)
            }
        };
        match condition.op {
            RuleOp::Eq => condition.value.as_str().is_some_and(same),
            RuleOp::Ne => condition.value.as_str().is_some_and(|value| !same(value)),
            RuleOp::Contains => condition
                .value
                .as_str()
                .is_some_and(|value| actual.to_lowercase().contains(&value.to_lowercase())),
            RuleOp::Prefix => condition
                .value
                .as_str()
                .is_some_and(|value| actual.to_lowercase().starts_with(&value.to_lowercase())),
            RuleOp::Suffix => condition
                .value
                .as_str()
                .is_some_and(|value| actual.to_lowercase().ends_with(&value.to_lowercase())),
            RuleOp::In => condition.value.as_array().is_some_and(|values| {
                let actual = actual.to_lowercase();
                values.iter().any(|value| {
                    value
                        .as_str()
                        .is_some_and(|text| text.to_lowercase() == actual)
                })
            }),
            _ => false,
        }
    }
}

fn numeric_field(field: RuleField, row: &RowFacts) -> Option<f64> {
    let value = match field {
        RuleField::Status => row.status.map(f64::from),
        RuleField::ElapsedMs => row.elapsed_ms.map(|value| value as f64),
        RuleField::DnsMs => row.timings.dns_ms.map(|value| value as f64),
        RuleField::TcpMs => row.timings.tcp_ms.map(|value| value as f64),
        RuleField::TlsMs => row.timings.tls_ms.map(|value| value as f64),
        RuleField::SendMs => row.timings.send_ms.map(|value| value as f64),
        RuleField::WaitMs => row.timings.wait_ms.map(|value| value as f64),
        RuleField::ReceiveMs => row.timings.receive_ms.map(|value| value as f64),
        RuleField::ConnectTunnelMs => row.timings.connect_tunnel_ms.map(|value| value as f64),
        RuleField::FirstBodyMs => row.timings.first_body_ms.map(|value| value as f64),
        RuleField::FirstWriteMs => row.timings.first_write_ms.map(|value| value as f64),
        RuleField::FlushMs => row.timings.flush_ms.map(|value| value as f64),
        RuleField::LocalMs => row.timings.local_ms.map(|value| value as f64),
        RuleField::RuleMs => row.timings.rule_ms.map(|value| value as f64),
        RuleField::BreakpointMs => row.timings.breakpoint_ms.map(|value| value as f64),
        RuleField::RequestBodyDoneMs => row.timings.request_body_done_ms.map(|value| value as f64),
        RuleField::SseFirstEventMs => row.timings.sse_first_event_ms.map(|value| value as f64),
        RuleField::SseLastCommentMs => row.timings.sse_last_comment_ms.map(|value| value as f64),
        RuleField::WebsocketClosedAt => row.timings.websocket_closed_at.map(|value| value as f64),
        RuleField::RequestSize => Some(row.request_size as f64),
        RuleField::ResponseSize => Some(row.size as f64),
        _ => None,
    }?;
    Some(value)
}

fn text_field(field: RuleField, row: &RowFacts) -> String {
    match field {
        RuleField::Host => normalize_host(&row.host),
        RuleField::Method => row.method.to_ascii_uppercase(),
        RuleField::Path => path_without_query(&row.path).to_owned(),
        RuleField::Error => row.error.clone().unwrap_or_default(),
        RuleField::ErrorKind => row.error_kind().to_owned(),
        RuleField::EndReason => row
            .end_reason
            .map(|reason| reason.key().to_owned())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Builds a baseline from the captured rows. Query values, headers, bodies
/// and cookies are not included; only host, method and path identify routes.
pub fn baseline_from(rows: &[RowFacts], created_at: u64) -> Baseline {
    let routes = route_health(rows);
    let finished = rows.iter().filter(|row| row.finished).count();
    Baseline {
        format: BASELINE_FORMAT.to_owned(),
        version: BASELINE_VERSION,
        created_at,
        capture: BaselineCapture {
            from: rows.iter().map(|row| row.time).min(),
            to: rows.iter().map(|row| row.time).max(),
            finished,
        },
        routes,
    }
}

pub fn compare_baseline(
    baseline: &Baseline,
    rows: &[RowFacts],
    limits: &CompareLimits,
) -> CompareReport {
    let limits = limits.clone().sanitized();
    let current = route_health(rows);
    let mut current_map: BTreeMap<(String, String, String), RouteHealth> = current
        .into_iter()
        .map(|route| {
            (
                (route.host.clone(), route.method.clone(), route.path.clone()),
                route,
            )
        })
        .collect();
    let mut verdicts = Vec::new();
    for route in &baseline.routes {
        let key = (route.host.clone(), route.method.clone(), route.path.clone());
        let now = current_map.remove(&key);
        let verdict = judge_route(Some(route), now.as_ref(), &limits);
        verdicts.push(verdict);
    }
    for (_, route) in current_map {
        verdicts.push(RouteVerdict {
            host: route.host.clone(),
            method: route.method.clone(),
            path: route.path.clone(),
            verdict: Verdict::New,
            baseline: None,
            latency_delta_ms: None,
            latency_delta_percent: None,
            error_rate_delta: None,
            current: Some(route),
        });
    }
    verdicts.sort_by(|a, b| {
        verdict_rank(a.verdict)
            .cmp(&verdict_rank(b.verdict))
            .then_with(|| a.host.cmp(&b.host))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.method.cmp(&b.method))
    });
    let mut counts = CompareCounts {
        same: 0,
        slower: 0,
        error_increased: 0,
        disappeared: 0,
        new: 0,
        insufficient_sample: 0,
    };
    for verdict in &verdicts {
        match verdict.verdict {
            Verdict::Same => counts.same += 1,
            Verdict::Slower => counts.slower += 1,
            Verdict::ErrorIncreased => counts.error_increased += 1,
            Verdict::Disappeared => counts.disappeared += 1,
            Verdict::New => counts.new += 1,
            Verdict::InsufficientSample => counts.insufficient_sample += 1,
        }
    }
    CompareReport {
        baseline_created_at: baseline.created_at,
        limits,
        counts,
        routes: verdicts,
    }
}

fn verdict_rank(verdict: Verdict) -> u8 {
    match verdict {
        Verdict::ErrorIncreased => 0,
        Verdict::Slower => 1,
        Verdict::Disappeared => 2,
        Verdict::New => 3,
        Verdict::InsufficientSample => 4,
        Verdict::Same => 5,
    }
}

fn judge_route(
    baseline: Option<&RouteHealth>,
    current: Option<&RouteHealth>,
    limits: &CompareLimits,
) -> RouteVerdict {
    let Some(base) = baseline else {
        return RouteVerdict {
            host: current.map(|r| r.host.clone()).unwrap_or_default(),
            method: current.map(|r| r.method.clone()).unwrap_or_default(),
            path: current.map(|r| r.path.clone()).unwrap_or_default(),
            verdict: Verdict::New,
            baseline: None,
            current: current.cloned(),
            latency_delta_ms: None,
            latency_delta_percent: None,
            error_rate_delta: None,
        };
    };
    let host = base.host.clone();
    let method = base.method.clone();
    let path = base.path.clone();
    let Some(cur) = current else {
        return RouteVerdict {
            host,
            method,
            path,
            verdict: Verdict::Disappeared,
            baseline: Some(base.clone()),
            current: None,
            latency_delta_ms: None,
            latency_delta_percent: None,
            error_rate_delta: None,
        };
    };
    let latency_delta_ms = match (base.p95_ms, cur.p95_ms) {
        (Some(before), Some(after)) => Some(after as i64 - before as i64),
        _ => None,
    };
    let latency_delta_percent = match (base.p95_ms, cur.p95_ms) {
        (Some(before), Some(after)) if before > 0 => {
            Some((after as f64 - before as f64) / before as f64 * 100.)
        }
        _ => None,
    };
    let error_rate_delta = match (base.error_rate, cur.error_rate) {
        (Some(before), Some(after)) => Some(after - before),
        _ => None,
    };
    let verdict = if base.finished < MIN_ROUTE_SAMPLES || cur.finished < MIN_ROUTE_SAMPLES {
        Verdict::InsufficientSample
    } else if cur.error_rate.unwrap_or(0.) > base.error_rate.unwrap_or(0.) + limits.error_rate
        || (base.errors == 0 && cur.errors > 0)
    {
        Verdict::ErrorIncreased
    } else if let (Some(delta_ms), Some(delta_percent)) = (latency_delta_ms, latency_delta_percent)
        && delta_ms as f64 >= limits.latency_ms as f64
        && delta_percent >= limits.latency_percent
    {
        Verdict::Slower
    } else {
        Verdict::Same
    };
    RouteVerdict {
        host,
        method,
        path,
        verdict,
        baseline: Some(base.clone()),
        current: Some(cur.clone()),
        latency_delta_ms,
        latency_delta_percent,
        error_rate_delta,
    }
}

fn percent_decoded_query_key(key: &str) -> String {
    let bytes = key.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(if bytes[index] == b'+' {
                b' '
            } else {
                bytes[index]
            });
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn sensitive_query_key(key: &str) -> bool {
    let decoded = percent_decoded_query_key(key);
    let key = decoded
        .trim_matches(|c: char| c.is_whitespace() || c.is_control())
        .to_ascii_lowercase();
    matches!(
        key.as_str(),
        "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "api_key"
            | "apikey"
            | "key"
            | "signature"
            | "sig"
            | "password"
            | "passwd"
            | "pwd"
            | "secret"
            | "auth"
            | "authorization"
    ) || key.ends_with("_token")
        || key.ends_with("_key")
        || key.ends_with("_secret")
        || key.ends_with("_password")
}

/// Masks the values of sensitive query parameters in a path or URL.
pub fn mask_query(path: &str) -> String {
    let (head, fragment) = match path.split_once('#') {
        Some((head, fragment)) => (head, Some(fragment)),
        None => (path, None),
    };
    let Some((prefix_path, query)) = head.split_once('?') else {
        return path.to_owned();
    };
    let masked = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, _)) if sensitive_query_key(key) => format!("{key}=•••"),
            _ => pair.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("&");
    let mut out = format!("{prefix_path}?{masked}");
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

/// Masks the sensitive query parameters in a full URL.
pub fn mask_url(url: &str) -> String {
    mask_query(url)
}

/// The header names whose values diagnosis exports and baselines never carry.
fn sensitive_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "x-auth-token"
    )
}

/// Returns headers with sensitive values replaced by a mask.
pub fn mask_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            if sensitive_header(name) {
                (name.clone(), "•••".to_owned())
            } else {
                (name.clone(), value.clone())
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64, host: &str, path: &str, status: Option<u16>, elapsed: Option<u64>) -> RowFacts {
        RowFacts {
            id,
            time: 1000 + id,
            method: "GET".into(),
            host: host.into(),
            path: path.into(),
            status,
            elapsed_ms: elapsed,
            size: 100,
            request_size: 10,
            error: None,
            finished: true,
            websocket: false,
            timings: Timings::default(),
            end_reason: None,
            certificate_expires_at: None,
        }
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let values = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
        assert_eq!(percentile(&values, 0.5), Some(50));
        assert_eq!(percentile(&values, 0.95), Some(100));
        assert_eq!(percentile(&values, 0.0), Some(10));
        assert_eq!(percentile(&[], 0.5), None);
    }

    #[test]
    fn host_health_separates_errors_and_latency_samples() {
        let mut rows = vec![
            row(1, "Example.com", "/a", Some(200), Some(100)),
            row(2, "example.com", "/a", Some(200), Some(300)),
            row(3, "EXAMPLE.COM", "/a", Some(200), Some(500)),
            row(4, "example.com", "/a", Some(404), Some(900)),
            row(5, "example.com", "/a", Some(502), Some(50)),
        ];
        rows.push(RowFacts {
            error: Some("upstreamTimeout".into()),
            status: None,
            elapsed_ms: Some(500),
            ..row(6, "example.com", "/a", None, Some(500))
        });
        rows.push(RowFacts {
            finished: false,
            status: None,
            elapsed_ms: None,
            ..row(7, "example.com", "/a", None, None)
        });
        rows.push(RowFacts {
            websocket: true,
            status: Some(101),
            elapsed_ms: Some(5000),
            ..row(8, "example.com", "/ws", Some(101), Some(5000))
        });
        let health = host_health(&rows, &[]);
        assert_eq!(health.len(), 1);
        let host = &health[0];
        assert_eq!(host.requests, 8);
        assert_eq!(host.finished, 7);
        assert_eq!(host.active, 1);
        assert_eq!(host.websocket, 1);
        assert_eq!(host.completed, 5);
        assert_eq!(host.proxy_errors, 1);
        assert_eq!(host.status_4xx, 1);
        assert_eq!(host.status_5xx, 1);
        assert_eq!(host.errors, 2);
        assert_eq!(host.p50_ms, Some(300));
        assert_eq!(host.p95_ms, Some(900));
        assert!(host.sample_sufficient);
        assert!((host.error_rate.unwrap() - 2. / 7.).abs() < 1e-9);
    }

    #[test]
    fn diagnosis_finds_failures_with_observed_evidence_and_limits_noise() {
        let mut rows = vec![
            row(1, "api.test", "/ok", Some(404), Some(20)),
            row(2, "api.test", "/ok", Some(200), Some(20)),
            row(3, "api.test", "/ok", Some(200), Some(20)),
        ];
        rows.push(RowFacts {
            error: Some("upstreamTls".into()),
            status: None,
            elapsed_ms: Some(40),
            ..row(4, "tls.test", "/", None, Some(40))
        });
        let diagnosis = diagnose(&rows, &DiagnosisOptions::default(), 9000, true, 400, 0);
        assert!(diagnosis.findings.iter().any(|f| {
            f.kind == FindingKind::TlsFailed
                && f.host == "tls.test"
                && f.certainty == Certainty::Observed
                && f.severity == Severity::ActionNeeded
                && f.evidence_ids == vec![4]
        }));
        assert!(
            diagnosis
                .findings
                .iter()
                .all(|f| f.kind != FindingKind::ServerError)
        );
        assert_eq!(diagnosis.coverage.rows, 4);
        assert!(diagnosis.coverage.proxy_only);
    }

    #[test]
    fn repeated_5xx_is_a_server_finding_but_single_is_not() {
        let rows = vec![
            row(1, "api.test", "/a", Some(500), Some(10)),
            row(2, "api.test", "/a", Some(503), Some(10)),
        ];
        let diagnosis = diagnose(&rows, &DiagnosisOptions::default(), 0, true, 400, 0);
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.kind == FindingKind::ServerError)
            .expect("server error finding");
        assert_eq!(finding.count, 2);
        assert_eq!(finding.evidence_ids, vec![1, 2]);
        let single = vec![row(1, "api.test", "/a", Some(500), Some(10))];
        let diagnosis = diagnose(&single, &DiagnosisOptions::default(), 0, true, 400, 0);
        assert!(
            diagnosis
                .findings
                .iter()
                .all(|f| f.kind != FindingKind::ServerError)
        );
    }

    #[test]
    fn slow_finding_requires_enough_samples_and_marks_small_samples() {
        let slow = [1000, 1200, 2500];
        let rows: Vec<RowFacts> = slow
            .iter()
            .enumerate()
            .map(|(index, elapsed)| {
                row(
                    index as u64 + 1,
                    "slow.test",
                    "/a",
                    Some(200),
                    Some(*elapsed),
                )
            })
            .collect();
        let diagnosis = diagnose(&rows, &DiagnosisOptions::default(), 0, true, 400, 0);
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.kind == FindingKind::SlowResponse)
            .expect("slow finding");
        assert_eq!(finding.certainty, Certainty::Observed);
        assert_eq!(finding.severity, Severity::Attention);
        assert_eq!(finding.count, 3);
        let small = vec![row(1, "slow.test", "/a", Some(200), Some(1500))];
        let diagnosis = diagnose(&small, &DiagnosisOptions::default(), 0, true, 400, 0);
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.kind == FindingKind::SlowResponse)
            .expect("small sample slow note");
        assert_eq!(finding.certainty, Certainty::InsufficientSample);
        assert_eq!(finding.severity, Severity::Note);
    }

    #[test]
    fn known_services_keep_findings_but_mark_them() {
        let mut rows = vec![row(1, "cdn.test", "/a", Some(200), Some(10))];
        rows.push(RowFacts {
            error: Some("upstreamUnavailable".into()),
            status: None,
            ..row(2, "cdn.test", "/a", None, None)
        });
        let diagnosis = diagnose(
            &rows,
            &DiagnosisOptions {
                known_services: vec!["CDN.test".into()],
                ..Default::default()
            },
            0,
            true,
            400,
            0,
        );
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.kind == FindingKind::ConnectionFailed)
            .expect("connection finding");
        assert!(finding.known_service);
        assert_eq!(finding.count, 1);
    }

    #[test]
    fn baseline_has_no_query_values_and_compare_judges_routes() {
        let mut before = vec![
            row(
                1,
                "api.test",
                "/items?token=secret&page=1",
                Some(200),
                Some(100),
            ),
            row(
                2,
                "api.test",
                "/items?token=secret&page=2",
                Some(200),
                Some(100),
            ),
            row(
                3,
                "api.test",
                "/items?token=secret&page=3",
                Some(200),
                Some(100),
            ),
        ];
        let baseline = baseline_from(&before, 5000);
        assert_eq!(baseline.format, BASELINE_FORMAT);
        assert_eq!(baseline.routes[0].path, "/items");
        let text = serde_json::to_string(&baseline).unwrap();
        assert!(!text.contains("secret"));
        let limits = CompareLimits::default();
        let report = compare_baseline(&baseline, &before, &limits);
        assert_eq!(report.counts.same, 1);

        before.push(row(4, "api.test", "/items", Some(200), Some(400)));
        before.retain(|row| row.id >= 1);
        let slower: Vec<RowFacts> = vec![
            row(11, "api.test", "/items", Some(200), Some(500)),
            row(12, "api.test", "/items", Some(200), Some(500)),
            row(13, "api.test", "/items", Some(200), Some(500)),
            row(14, "api.test", "/other", Some(200), Some(50)),
        ];
        let report = compare_baseline(&baseline, &slower, &limits);
        assert!(
            report
                .routes
                .iter()
                .any(|route| route.path == "/items" && route.verdict == Verdict::Slower)
        );
        assert_eq!(report.counts.new, 1);

        let errors = vec![
            row(21, "api.test", "/items", Some(500), Some(100)),
            row(22, "api.test", "/items", Some(502), Some(100)),
            row(23, "api.test", "/items", Some(503), Some(100)),
        ];
        let report = compare_baseline(&baseline, &errors, &limits);
        assert_eq!(report.routes[0].verdict, Verdict::ErrorIncreased);

        let few = vec![row(31, "api.test", "/items", Some(200), Some(100))];
        let report = compare_baseline(&baseline, &few, &limits);
        assert_eq!(report.routes[0].verdict, Verdict::InsufficientSample);
        let report = compare_baseline(&baseline, &[], &limits);
        assert_eq!(report.routes[0].verdict, Verdict::Disappeared);
    }

    #[test]
    fn user_rules_parse_validate_and_match() {
        let raw = vec![
            json!({
                "name": "Slow API error",
                "severity": "actionNeeded",
                "category": "api",
                "match": "all",
                "conditions": [
                    {"field": "host", "op": "eq", "value": "API.test"},
                    {"field": "status", "op": "between", "value": [500, 599]},
                    {"field": "elapsedMs", "op": "gte", "value": 100}
                ],
                "action": "Check the upstream service."
            }),
            json!({"name": "", "conditions": []}),
            json!({
                "name": "Bad field",
                "conditions": [{"field": "nope", "op": "eq", "value": "x"}]
            }),
        ];
        let (rules, errors) = parse_rules(&raw);
        assert_eq!(rules.len(), 1);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].index, 1);
        assert_eq!(errors[1].reason, "invalidField");
        let rows = vec![row(1, "api.test", "/x", Some(503), Some(500))];
        let diagnosis = diagnose(
            &rows,
            &DiagnosisOptions {
                rules: raw,
                ..Default::default()
            },
            0,
            true,
            400,
            0,
        );
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.kind == FindingKind::UserRule)
            .expect("user rule finding");
        assert_eq!(finding.rule_name.as_deref(), Some("Slow API error"));
        assert_eq!(finding.severity, Severity::ActionNeeded);
        assert_eq!(finding.evidence_ids, vec![1]);
        assert_eq!(
            finding.next_action.as_deref(),
            Some("Check the upstream service.")
        );
        assert_eq!(diagnosis.rule_errors.len(), 2);
    }

    #[test]
    fn masking_hides_sensitive_headers_and_query_values() {
        let headers = vec![
            ("Authorization".to_owned(), "Bearer secret".to_owned()),
            ("Cookie".to_owned(), "sid=secret".to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ];
        let masked = mask_headers(&headers);
        assert_eq!(masked[0].1, "•••");
        assert_eq!(masked[1].1, "•••");
        assert_eq!(masked[2].1, "application/json");
        let masked = mask_query("https://x.test/a?token=abc&page=2&api_key=xyz#frag");
        assert!(masked.contains("token=•••"));
        assert!(masked.contains("api_key=•••"));
        assert!(masked.contains("page=2"));
        assert!(!masked.contains("abc"));
        assert!(!masked.contains("xyz"));
    }

    #[test]
    fn percent_encoded_sensitive_query_names_are_masked_but_keep_their_spelling() {
        for key in [
            "%74oken",
            "%61pi%5Fkey",
            "API%5FKEY",
            "%54OKEN",
            "token%20",
            "+token+",
            "%00secret%00",
            "user%5Fpassword",
        ] {
            assert!(sensitive_query_key(key), "{key}");
        }
        for key in ["%70age", "page", "api%2Dkey", "monkey"] {
            assert!(!sensitive_query_key(key), "{key}");
        }
        assert_eq!(
            mask_query("/a?%74oken=abc&%70age=2&Api%5FKey=xyz"),
            "/a?%74oken=•••&%70age=2&Api%5FKey=•••"
        );
        assert_eq!(
            mask_url("https://x.test/a?%74oken=abc#frag"),
            "https://x.test/a?%74oken=•••#frag"
        );
    }

    #[test]
    fn expiring_certificates_become_observed_findings() {
        let now = 10_000_000_000;
        let day = 24 * 3600 * 1000;
        let mut soon = row(1, "tls.test", "/", Some(200), Some(10));
        soon.certificate_expires_at = Some(now + 2 * day);
        let mut later = row(2, "far.test", "/", Some(200), Some(10));
        later.certificate_expires_at = Some(now + 30 * day);
        let diagnosis = diagnose(
            &[soon, later],
            &DiagnosisOptions::default(),
            now,
            true,
            400,
            0,
        );
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.kind == FindingKind::CertificateExpiring)
            .expect("certificate finding");
        assert_eq!(finding.host, "tls.test");
        assert_eq!(finding.severity, Severity::ActionNeeded);
        assert_eq!(finding.certainty, Certainty::Observed);
        assert_eq!(finding.evidence_ids, vec![1]);
        assert_eq!(finding.params["daysLeft"], json!(2));
        assert!(diagnosis.findings.iter().all(|f| f.host != "far.test"));
    }

    #[test]
    fn end_reason_keeps_timeout_tls_and_client_cancellation_distinct() {
        assert_eq!(
            end_reason(Some("upstreamTimeout"), true, None),
            Some(EndReason::Timeout)
        );
        assert_eq!(
            end_reason(Some("upstreamTls"), true, None),
            Some(EndReason::UpstreamError)
        );
        assert_eq!(
            end_reason(Some("clientCancelled"), true, None),
            Some(EndReason::ClientCancelled)
        );
        assert_eq!(
            end_reason(Some("clientWriteFailed"), true, None),
            Some(EndReason::DownstreamWriteFailed)
        );
        assert_eq!(
            end_reason(Some("upstreamReadFailed"), true, None),
            Some(EndReason::UpstreamReadFailed)
        );
        assert_eq!(
            end_reason(None, true, Some(502)),
            Some(EndReason::UpstreamError)
        );
        assert_eq!(end_reason(None, true, Some(200)), Some(EndReason::Normal));
        assert_eq!(end_reason(None, false, None), None);
        let rows = vec![RowFacts {
            error: Some("upstreamTimeout".into()),
            status: None,
            ..row(1, "api.test", "/a", None, Some(1500))
        }];
        let diagnosis = diagnose(&rows, &DiagnosisOptions::default(), 0, true, 400, 0);
        let finding = diagnosis
            .findings
            .iter()
            .find(|finding| finding.kind == FindingKind::ConnectionFailed)
            .expect("timeout finding");
        assert_eq!(finding.params["endReason"], json!("timeout"));
    }

    #[test]
    fn rule_fields_cover_end_reason_and_extended_timing_stages() {
        let mut facts = row(1, "api.test", "/slow", Some(200), Some(500));
        facts.timings.connect_tunnel_ms = Some(12);
        facts.timings.first_body_ms = Some(40);
        facts.timings.first_write_ms = Some(5);
        facts.timings.flush_ms = Some(2);
        facts.timings.sse_first_event_ms = Some(60);
        facts.timings.sse_last_comment_ms = Some(70);
        facts.timings.websocket_closed_at = Some(1_700_000_000_000);
        facts.end_reason = Some(EndReason::Timeout);
        let raw = vec![
            json!({
                "name": "Timeout with first body",
                "conditions": [
                    {"field": "endReason", "op": "eq", "value": "timeout"},
                    {"field": "firstBodyMs", "op": "gte", "value": 20},
                    {"field": "connectTunnelMs", "op": "lte", "value": 20},
                    {"field": "websocketClosedAt", "op": "gte", "value": 1}
                ],
                "match": "all"
            }),
            json!({
                "name": "Bad timing value",
                "conditions": [{"field": "firstWriteMs", "op": "gte", "value": -1}]
            }),
            json!({
                "name": "Bad end reason op",
                "conditions": [{"field": "endReason", "op": "gte", "value": 1}]
            }),
        ];
        let (rules, errors) = parse_rules(&raw);
        assert_eq!(rules.len(), 1);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].reason, "invalidValue");
        assert_eq!(errors[1].reason, "operatorForField");
        let diagnosis = diagnose(
            &[facts],
            &DiagnosisOptions {
                rules: raw,
                ..Default::default()
            },
            0,
            true,
            400,
            0,
        );
        let finding = diagnosis
            .findings
            .iter()
            .find(|finding| finding.kind == FindingKind::UserRule)
            .expect("rule finding");
        assert_eq!(
            finding.rule_name.as_deref(),
            Some("Timeout with first body")
        );
    }

    #[test]
    fn baseline_validation_rejects_wrong_format_or_version() {
        let mut baseline = baseline_from(&[row(1, "a.test", "/", Some(200), Some(1))], 0);
        assert!(baseline.validate().is_ok());
        baseline.format = "other".into();
        assert_eq!(baseline.validate(), Err("notBaseline"));
        baseline.format = BASELINE_FORMAT.into();
        baseline.version = 99;
        assert_eq!(baseline.validate(), Err("baselineVersion"));
    }
}
