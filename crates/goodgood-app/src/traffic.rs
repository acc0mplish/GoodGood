//! Local HTTP, HTTPS and WebSocket capture proxy for the connections page.
//!
//! The proxy listens on loopback only. HTTP requests are relayed in the clear;
//! a `CONNECT` tunnel is intercepted with a locally generated CA so that HTTPS
//! requests and responses can be shown in the interface. Nothing is persisted:
//! the history is a bounded in-memory list and every byte stays on this machine.
use rcgen::{
    BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader, ReadHalf, WriteHalf,
    },
    net::{TcpListener, TcpStream},
    sync::oneshot,
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{
        ClientConfig, RootCertStore, ServerConfig,
        crypto::{CryptoProvider, ring},
        pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    },
};

pub mod ai;
mod breakpoint;
pub mod ca_trust;
mod capture;
mod compose;
mod diagnosis;
mod frames;
pub mod kind;
mod rewrite;
pub mod scope;
mod sse;
pub use breakpoint::{
    BREAKPOINT_BODY_LIMIT, BreakpointRule, DEFAULT_BREAKPOINT_TIMEOUT_MS, HeaderCondition,
    MAX_ABORT_BODY_BYTES, MAX_BREAKPOINT_RULES, MAX_BREAKPOINT_TIMEOUT_MS, MAX_PENDING_BREAKPOINTS,
    MIN_BREAKPOINT_TIMEOUT_MS, MatchContext, MatchRule, PathRegex, has_wildcard, parse_breakpoints,
    parse_match_rule, valid_token, wildcard_match,
};
pub use ca_trust::{CaTrust, TrustState};
pub use capture::{CAPTURE_DEFAULT, CAPTURE_MAX, CAPTURE_MIN};
pub use compose::{MAX_REPLAY_HEADERS, ReplayRequest, RequestOrigin};
pub use diagnosis::{
    BASELINE_FORMAT, BASELINE_VERSION, Baseline, Certainty, CompareCounts, CompareLimits,
    CompareReport, Coverage, DEFAULT_ERROR_RATE, DEFAULT_LATENCY_MS, DEFAULT_LATENCY_PERCENT,
    DIAGNOSIS_SCHEMA_VERSION, DiagnosisOptions, DiagnosisThresholds, EndReason, Finding,
    FindingKind, HostHealth, MAX_RULES, MIN_LATENCY_SAMPLES, RouteHealth, RouteVerdict, RuleError,
    Severity, Timings, TrafficDiagnosis, TrafficRule, Verdict, baseline_from, compare_baseline,
    diagnose, end_reason, host_health, mask_headers, mask_query, mask_url, parse_rules,
    route_health,
};
pub use frames::{Frame, FrameStats};
pub use kind::{FlowKind, KindInput, classify};
pub use rewrite::{
    AppliedRule, HeaderOp, MAX_REWRITE_CHANGES, MAX_REWRITE_DELAY_MS, MAX_REWRITE_GROUPS,
    MAX_REWRITE_RULES, MatchedRewrite, MockResponse, REWRITE_BODY_LIMIT, RewriteActions,
    RewriteChange, RewriteError, RewriteGroup, RewriteRule, RewriteSet, RewriteTrace,
    apply_header_ops, parse_rewrites, record_change, record_header_changes, set_header,
};
pub use scope::{CaptureScope, HostAction, ScopeMode};
pub use sse::{SseItem, SseView};

/// The longest body preview kept for a request or response.
const PREVIEW_LIMIT: usize = 64 * 1024;
/// The longest body kept for a request or response, for saving it to a file.
const BODY_LIMIT: usize = 32 * 1024 * 1024;
/// The largest decoded body written to a file.
const DOWNLOAD_LIMIT: usize = 64 * 1024 * 1024;
/// The longest WebSocket frame preview kept, and how many frames one exchange
/// imports from a HAR document.
const FRAME_LIMIT: usize = 64 * 1024;
const MAX_FRAMES: usize = frames::MAX_FRAMES;
/// The default number of exchanges kept in memory; older ones are dropped.
const MAX_ROWS: usize = capture::CAPTURE_DEFAULT;
/// A request or response header block larger than this is refused.
const HEAD_LIMIT: usize = 64 * 1024;
/// Bodies are relayed in chunks of this size.
const CHUNK: usize = 16 * 1024;
/// How long an upstream TLS handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The default port the proxy listens on when the page starts it. It avoids
/// the ports development servers and common proxies usually take.
pub const DEFAULT_PORT: u16 = 4663;
/// The largest HAR document read from disk, in bytes.
pub const HAR_FILE_LIMIT: usize = 32 * 1024 * 1024;
/// The most entries imported from one HAR document.
pub const HAR_ENTRY_LIMIT: usize = 1000;
/// The longest request or response body kept from one HAR entry.
const HAR_BODY_LIMIT: usize = 2 * 1024 * 1024;
/// The most lines each side of a body comparison keeps before falling back
/// to a simple pairing.
const DIFF_LINE_LIMIT: usize = 2000;

/// Reads a port number or an address such as `127.0.0.1:8080` or
/// `[::1]:8080`, ignoring leading and trailing whitespace. The port must be
/// between 1 and 65535.
pub fn parse_port(text: &str) -> Option<u16> {
    let trimmed = text.trim();
    let digits = match trimmed.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !host.ends_with(':') => port.trim(),
        Some(_) => return None,
        None => trimmed,
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let port = digits.parse::<u32>().ok()?;
    (1..=65_535).contains(&port).then_some(port as u16)
}

/// Reads a saved port preference: an integer in range or a string accepted by
/// [`parse_port`]. Other types and out-of-range numbers return `None`.
pub fn port_from_value(value: &serde_json::Value) -> Option<u16> {
    match value {
        serde_json::Value::Number(number) => {
            let port = number
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .or_else(|| number.as_i64().and_then(|port| u16::try_from(port).ok()))?;
            (port != 0).then_some(port)
        }
        serde_json::Value::String(text) => parse_port(text),
        _ => None,
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub running: bool,
    pub port: u16,
    pub address: String,
    pub ca_path: String,
    pub ca_dir: String,
    pub ca_fingerprint: String,
    pub ca_trust: String,
    pub ca_trust_reason: Option<String>,
    pub ca_ready: bool,
    pub ca_trusted: bool,
    pub ca_error: Option<String>,
    pub error: Option<String>,
    pub count: usize,
    pub revision: u64,
    pub max_rows: usize,
    /// Oldest exchanges dropped after the capture reached `max_rows`.
    pub dropped: u64,
    /// Whether new exchanges are currently kept out of the history; traffic
    /// is still relayed while paused.
    pub paused: bool,
    /// Arrival time of the last recorded exchange, Unix ms.
    pub last_recorded_at: Option<u64>,
    /// Requested port when the proxy moved to another free port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_from: Option<u16>,
    /// The existing `NO_PROXY` value, kept for copyable environment guidance.
    pub no_proxy: String,
    /// Active or recently connected processes, resolved by the host.
    pub clients: Vec<crate::proxy_app::ClientProcess>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Summary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<TrafficDiagnosis>,
    /// Flows currently held at a breakpoint, oldest first.
    pub pending: Vec<PendingBreakpoint>,
}

/// A flow waiting at a breakpoint, described for the pending list.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingBreakpoint {
    pub id: u64,
    pub flow_id: u64,
    pub phase: String,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub rule_id: String,
    pub rule_name: String,
    pub created_at: u64,
    pub timeout_ms: u64,
    pub remaining_ms: u64,
    pub body_size: usize,
    pub binary: bool,
    pub encoding: String,
    pub editable: bool,
    pub abort_status: u16,
    pub abort_body: String,
}

/// The editable contents of one pending breakpoint.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointDetail {
    pub pending: PendingBreakpoint,
    pub headers: Vec<(String, String)>,
    pub body_text: String,
    pub binary: bool,
    pub truncated: bool,
    pub decoded: bool,
    pub decode_error: bool,
    pub status: Option<u16>,
    pub reason: String,
}

/// How the user resumes or aborts a pending breakpoint.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BreakpointResolve {
    /// `continue`, `abort` or `release` (continue with the original request or response).
    pub action: String,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<String>,
    pub status: Option<u16>,
    pub reason: Option<String>,
    pub abort_status: Option<u16>,
    pub abort_body: Option<String>,
}

/// The breakpoint outcome recorded on the flow row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakpointTrace {
    pub phase: String,
    pub rule_id: String,
    pub rule_name: String,
    /// `continued`, `edited`, `aborted`, `timedOut` or `proxyStopped`.
    pub outcome: String,
    pub edited: bool,
    pub abort_status: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiRead {
    pub at: u64,
    pub scopes: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: u64,
    pub time: u64,
    pub method: String,
    pub url: String,
    pub host: String,
    pub path: String,
    pub version: String,
    pub content_type: String,
    pub status: Option<u16>,
    pub reason: String,
    pub response_version: String,
    pub elapsed_ms: Option<u64>,
    pub size: usize,
    pub error: Option<String>,
    pub finished: bool,
    pub websocket: bool,
    pub request_size: usize,
    pub response_size: usize,
    pub frames: usize,
    /// Frames seen in both directions, including dropped ones.
    pub frame_total: u64,
    /// Whether the response is a `text/event-stream` stream.
    pub sse: bool,
    /// Data events seen in an SSE stream, including dropped items.
    pub sse_events: u64,
    /// Comment lines seen in an SSE stream, including dropped items.
    pub sse_comments: u64,
    pub timings: Timings,
    /// Set when the connection was tunneled without TLS interception:
    /// `bypass` (bypass host list) or `outOfScope` (outside the target list).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunneled: Option<String>,
    /// The latest AI read of this flow, when one has happened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_read: Option<AiRead>,
    pub end_reason: Option<EndReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breakpoint: Option<BreakpointTrace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewrite: Option<RewriteTrace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<RequestOrigin>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadView {
    pub headers: Vec<(String, String)>,
    pub text: String,
    pub size: usize,
    pub truncated: bool,
    pub complete: bool,
    pub binary: bool,
    pub encoding: String,
    pub decoded: bool,
    pub decode_error: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub summary: Summary,
    pub request: PayloadView,
    pub response: PayloadView,
    pub frames: Vec<Frame>,
    /// Direction counts and truncation state for the WebSocket frames.
    pub frame_stats: FrameStats,
    /// Parsed server-sent events when the response is `text/event-stream`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sse: Option<SseView>,
}

/// One aligned line of a side-by-side comparison. `kind` is `same`, `changed`,
/// `removed` (left only) or `added` (right only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRow {
    pub left: Option<String>,
    pub right: Option<String>,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffSection {
    pub changed: bool,
    pub rows: Vec<DiffRow>,
}

/// Status, timing and size differences between two compared exchanges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExchangeDelta {
    pub status_a: Option<u16>,
    pub status_b: Option<u16>,
    pub status_changed: bool,
    pub elapsed_a: Option<u64>,
    pub elapsed_b: Option<u64>,
    pub elapsed_delta_ms: Option<i64>,
    pub size_a: usize,
    pub size_b: usize,
    pub size_delta: i64,
    pub error_a: Option<String>,
    pub error_b: Option<String>,
    pub error_changed: bool,
    pub slower: bool,
}

/// Two exchanges compared side by side, with JSON bodies formatted and
/// headers ordered by name so only real differences remain.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestDiff {
    pub a: Summary,
    pub b: Summary,
    pub request_headers: DiffSection,
    pub response_headers: DiffSection,
    pub request_body: DiffSection,
    pub response_body: DiffSection,
    pub delta: ExchangeDelta,
}

/// A captured request or response body ready to be written to a file.
pub struct BodyFile {
    pub bytes: Vec<u8>,
    pub filename: String,
}

#[derive(Default)]
struct Payload {
    headers: Vec<(String, String)>,
    bytes: Vec<u8>,
    size: usize,
    complete: bool,
    ended: bool,
}

impl Payload {
    fn append(&mut self, data: &[u8]) {
        self.size += data.len();
        let room = BODY_LIMIT.saturating_sub(self.bytes.len());
        if room > 0 {
            self.bytes.extend_from_slice(&data[..data.len().min(room)]);
        }
    }
    fn view(&self) -> PayloadView {
        let encoding = header_value(&self.headers, "content-encoding").unwrap_or_default();
        let content_type = header_value(&self.headers, "content-type").unwrap_or_default();
        let preview = preview(&encoding, &self.bytes, &content_type);
        PayloadView {
            headers: self.headers.clone(),
            text: preview.text,
            size: self.size,
            truncated: self.size > self.bytes.len() || self.size > PREVIEW_LIMIT,
            complete: self.complete,
            binary: preview.binary,
            encoding,
            decoded: preview.decoded,
            decode_error: preview.decode_error,
        }
    }
}

struct Exchange {
    id: u64,
    time: u64,
    method: String,
    url: String,
    host: String,
    path: String,
    version: String,
    content_type: String,
    status: Option<u16>,
    reason: String,
    response_version: String,
    elapsed_ms: Option<u64>,
    error: Option<String>,
    websocket: bool,
    finished: bool,
    started: Instant,
    response_start: Option<Instant>,
    timings: Timings,
    certificate_expires_at: Option<u64>,
    tunneled: Option<String>,
    ai_read: Option<AiRead>,
    request: Payload,
    response: Payload,
    frames: frames::FrameStore,
    sse: Option<sse::SseStream>,
    breakpoint: Option<BreakpointTrace>,
    rewrite: Option<RewriteTrace>,
    origin: Option<RequestOrigin>,
}

impl Exchange {
    fn summary(&self) -> Summary {
        Summary {
            id: self.id,
            time: self.time,
            method: self.method.clone(),
            url: self.url.clone(),
            host: self.host.clone(),
            path: self.path.clone(),
            version: self.version.clone(),
            content_type: self.content_type.clone(),
            status: self.status,
            reason: self.reason.clone(),
            response_version: self.response_version.clone(),
            elapsed_ms: self.elapsed_ms,
            size: self.response.size,
            error: self.error.clone(),
            finished: self.finished,
            websocket: self.websocket,
            request_size: self.request.size,
            response_size: self.response.size,
            frames: self.frames.len(),
            frame_total: self.frames.stats().total,
            sse: self.is_sse(),
            sse_events: self.sse.as_ref().map_or(0, sse::SseStream::events),
            sse_comments: self.sse.as_ref().map_or(0, sse::SseStream::comments),
            timings: self.timings.clone(),
            tunneled: self.tunneled.clone(),
            ai_read: self.ai_read.clone(),
            end_reason: diagnosis::end_reason(self.error.as_deref(), self.finished, self.status),
            breakpoint: self.breakpoint.clone(),
            rewrite: self.rewrite.clone(),
            origin: self.origin.clone(),
        }
    }
    fn is_sse(&self) -> bool {
        self.sse.is_some() || self.content_type.eq_ignore_ascii_case("text/event-stream")
    }
    /// Appends relayed response bytes and feeds the SSE parser when active.
    fn append_response(&mut self, data: &[u8]) {
        self.response.append(data);
        if let Some(sse) = self.sse.as_mut() {
            sse.feed(data, now_ms());
        }
    }
    fn detail(&self) -> Detail {
        Detail {
            summary: self.summary(),
            request: self.request.view(),
            response: self.response.view(),
            frames: self.frames.frames().to_vec(),
            frame_stats: self.frames.stats(),
            sse: self.sse.as_ref().map(sse::SseStream::view),
        }
    }
    fn facts(&self) -> diagnosis::RowFacts {
        diagnosis::RowFacts {
            id: self.id,
            time: self.time,
            method: self.method.clone(),
            host: self.host.clone(),
            path: self.path.clone(),
            status: self.status,
            elapsed_ms: self.elapsed_ms,
            size: self.response.size,
            request_size: self.request.size,
            error: self.error.clone(),
            finished: self.finished,
            websocket: self.websocket,
            timings: self.timings.clone(),
            end_reason: diagnosis::end_reason(self.error.as_deref(), self.finished, self.status),
            certificate_expires_at: self.certificate_expires_at,
        }
    }
}

fn facts_of(rows: &VecDeque<Exchange>) -> Vec<diagnosis::RowFacts> {
    rows.iter().map(Exchange::facts).collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn clip_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn request_metadata(row: &Exchange) -> serde_json::Value {
    json!({
        "id": row.id,
        "time": row.time,
        "method": row.method,
        "url": clip_text(&mask_url(&row.url), 2048),
        "host": clip_text(&row.host, 253),
        "path": clip_text(&mask_query(&row.path), 1024),
        "status": row.status,
        "elapsedMs": row.elapsed_ms,
        "error": row.error.as_deref().map(|error| clip_text(error, 64)),
        "finished": row.finished,
        "websocket": row.websocket,
        "requestSize": row.request.size,
        "responseSize": row.response.size,
        "timings": row.timings,
        "tunneled": row.tunneled.as_deref(),
        "endReason": diagnosis::end_reason(row.error.as_deref(), row.finished, row.status)
            .map(EndReason::key),
    })
}

struct History {
    rows: VecDeque<Exchange>,
    next_id: u64,
    revision: u64,
    error: Option<String>,
    /// How many rows the list holds; the capture limit while capturing, the
    /// imported count for an offline HAR view.
    limit: usize,
    /// Oldest rows dropped since the capture started or was last cleared.
    dropped: u64,
    /// True while the rows came from an imported HAR document.
    imported: bool,
    capture: capture::CaptureState,
}

impl Default for History {
    fn default() -> Self {
        Self {
            rows: VecDeque::new(),
            next_id: 0,
            revision: 0,
            error: None,
            limit: MAX_ROWS,
            dropped: 0,
            imported: false,
            capture: capture::CaptureState::default(),
        }
    }
}

struct Ca {
    issuer: Issuer<'static, KeyPair>,
    der: Vec<u8>,
    configs: Mutex<HashMap<String, Arc<ServerConfig>>>,
    provider: Arc<CryptoProvider>,
}

enum BreakpointDecision {
    Continue {
        headers: Option<Vec<(String, String)>>,
        body: Option<String>,
        status: Option<u16>,
        reason: Option<String>,
    },
    Abort {
        status: u16,
        body: Vec<u8>,
    },
    TimedOut,
    ProxyStopped,
}

impl BreakpointDecision {
    fn unchanged() -> Self {
        Self::Continue {
            headers: None,
            body: None,
            status: None,
            reason: None,
        }
    }
}

struct NewPending {
    flow_id: u64,
    phase: String,
    method: String,
    url: String,
    status: Option<u16>,
    reason: String,
    rule_id: String,
    rule_name: String,
    abort_status: u16,
    abort_body: String,
    headers: Vec<(String, String)>,
    body_text: String,
    body_binary: bool,
    body_size: usize,
    encoding: String,
    body_decoded: bool,
    body_decode_error: bool,
    body_truncated: bool,
    body_editable: bool,
}

struct PendingEntry {
    id: u64,
    flow_id: u64,
    phase: String,
    method: String,
    url: String,
    status: Option<u16>,
    reason: String,
    rule_id: String,
    rule_name: String,
    abort_status: u16,
    abort_body: String,
    created_at: u64,
    started: Instant,
    timeout_ms: u64,
    headers: Vec<(String, String)>,
    body_text: String,
    body_binary: bool,
    body_size: usize,
    encoding: String,
    body_decoded: bool,
    body_decode_error: bool,
    body_truncated: bool,
    body_editable: bool,
    sender: Option<oneshot::Sender<BreakpointDecision>>,
}

struct BreakpointState {
    rules: Vec<BreakpointRule>,
    pending: HashMap<u64, PendingEntry>,
    next_id: u64,
    timeout_ms: u64,
}

impl Default for BreakpointState {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            pending: HashMap::new(),
            next_id: 0,
            timeout_ms: DEFAULT_BREAKPOINT_TIMEOUT_MS,
        }
    }
}

struct Inner {
    history: Mutex<History>,
    ca: Option<Ca>,
    ca_path: PathBuf,
    ca_error: Option<String>,
    client: Option<Arc<ClientConfig>>,
    live: Mutex<Option<Live>>,
    /// Capture scope and bypass hosts, read for each new connection so that
    /// a settings change applies without stopping the proxy.
    scope: Mutex<CaptureScope>,
    /// Client ephemeral ports seen on the proxy, with a generation token,
    /// last activity and whether the connection is still open.
    client_ports: Mutex<HashMap<u16, (u64, Instant, bool)>>,
    next_client: AtomicU64,
    breakpoints: Mutex<BreakpointState>,
    rewrites: Mutex<RewriteSet>,
    replay_timeout_ms: Mutex<u64>,
}

struct Live {
    port: u16,
    fallback_from: Option<u16>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    error: Arc<Mutex<Option<String>>>,
}

pub struct Traffic {
    inner: Arc<Inner>,
}

impl Traffic {
    /// Loads the local CA from `data_dir/traffic`, generating one on first
    /// use. No trust store is changed here.
    pub fn new(data_dir: &Path) -> Self {
        Self::open(data_dir, false)
    }

    /// A proxy that also trusts its own CA upstream, for the HTTPS test's
    /// loopback origin. Production upstreams use the system roots only.
    #[cfg(test)]
    fn new_trusting(data_dir: &Path) -> Self {
        Self::open(data_dir, true)
    }

    fn open(data_dir: &Path, trust_own_ca: bool) -> Self {
        let directory = data_dir.join("traffic");
        let ca_path = directory.join("ca.crt");
        let mut ca = None;
        let mut ca_error = None;
        if let Err(error) = std::fs::create_dir_all(&directory) {
            log::warn!("traffic CA directory unavailable: {}", error.kind());
            ca_error = Some("caUnavailable".into());
        } else {
            match load_ca(&directory) {
                Ok((issuer, der)) => {
                    ca = Some(Ca {
                        issuer,
                        der,
                        configs: Mutex::new(HashMap::new()),
                        provider: Arc::new(ring::default_provider()),
                    });
                }
                Err(error) => {
                    log::warn!("traffic CA unavailable: {}", error.kind());
                    ca_error = Some("caUnavailable".into());
                }
            }
        }
        let trusted = if trust_own_ca {
            ca.as_ref()
                .map(|ca| vec![ca.der.clone()])
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let client = match client_config(&trusted) {
            Ok(config) => Some(Arc::new(config)),
            Err(error) => {
                log::warn!("traffic upstream roots unavailable: {}", error.kind());
                None
            }
        };
        let history = Mutex::new(History {
            error: ca_error
                .clone()
                .or_else(|| client.is_none().then(|| "rootsUnavailable".to_owned())),
            ..History::default()
        });
        Self {
            inner: Arc::new(Inner {
                history,
                ca,
                ca_path,
                ca_error,
                client,
                live: Mutex::new(None),
                scope: Mutex::new(CaptureScope::default()),
                client_ports: Mutex::new(HashMap::new()),
                next_client: AtomicU64::new(1),
                breakpoints: Mutex::new(BreakpointState::default()),
                rewrites: Mutex::new(RewriteSet::default()),
                replay_timeout_ms: Mutex::new(CONNECT_TIMEOUT.as_millis() as u64),
            }),
        }
    }

    /// Client ports that are still connected or were seen within
    /// `retention`, for resolving to owning processes.
    pub fn client_ports(&self, retention: Duration) -> Vec<u16> {
        let now = Instant::now();
        let mut ports = self.inner.client_ports.lock().unwrap();
        ports.retain(|_, (_, seen, active)| {
            *active || now.saturating_duration_since(*seen) <= retention
        });
        ports.keys().copied().collect()
    }

    /// Replaces the capture scope. The proxy keeps running; connections
    /// already in progress keep their current handling and every new
    /// connection or request reads the updated configuration.
    pub fn set_scope(&self, scope: CaptureScope) {
        *self.inner.scope.lock().unwrap() = scope;
    }

    /// The capture scope currently in effect.
    pub fn scope(&self) -> CaptureScope {
        self.inner.scope.lock().unwrap().clone()
    }

    /// Starts the proxy on `127.0.0.1:port`.
    pub fn start(&self, port: u16) -> Result<Status, &'static str> {
        let mut live = self.inner.live.lock().unwrap();
        if live.is_some() {
            drop(live);
            return Ok(self.status());
        }
        if self.inner.ca.is_none() {
            log::warn!("traffic proxy start failed; reason=caUnavailable");
            return Err("caUnavailable");
        }
        if self.inner.client.is_none() {
            log::warn!("traffic proxy start failed; reason=rootsUnavailable");
            return Err("rootsUnavailable");
        }
        let bind = |candidate: u16| std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, candidate));
        let mut fallback_from = None;
        let listener = match bind(port) {
            Ok(listener) => listener,
            Err(error) => {
                log::warn!("traffic proxy bind failed; port={port}; error={error}");
                let mut next = None;
                for step in 1..=50u16 {
                    let Some(candidate) = port.checked_add(step) else {
                        break;
                    };
                    if let Ok(listener) = bind(candidate) {
                        next = Some(listener);
                        break;
                    }
                }
                let listener = next.or_else(|| bind(0).ok());
                let Some(listener) = listener else {
                    return Err("portUnavailable");
                };
                fallback_from = Some(port);
                listener
            }
        };
        if let Err(error) = listener.set_nonblocking(true) {
            log::warn!(
                "traffic proxy listener setup failed; port={port}; error={}",
                error.kind()
            );
            return Err("portUnavailable");
        }
        let bound = match listener.local_addr() {
            Ok(address) => address.port(),
            Err(_) => port,
        };
        let fallback_from = fallback_from.filter(|requested| *requested != bound);
        if let Some(requested) = fallback_from {
            log::info!("traffic proxy port fallback; requested={requested}; bound={bound}");
        }
        let (shutdown, done) = oneshot::channel();
        let error_slot = Arc::new(Mutex::new(None));
        let slot = error_slot.clone();
        let inner = self.inner.clone();
        let thread = std::thread::Builder::new()
            .name("goodgood-traffic".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        log::warn!("traffic runtime unavailable: {}", error.kind());
                        *slot.lock().unwrap() = Some("runtimeUnavailable".into());
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match TcpListener::from_std(listener) {
                        Ok(listener) => listener,
                        Err(error) => {
                            log::warn!("traffic listener unavailable: {}", error.kind());
                            *slot.lock().unwrap() = Some("portUnavailable".into());
                            return;
                        }
                    };
                    let mut done = done;
                    loop {
                        tokio::select! {
                            _ = &mut done => break,
                            accepted = listener.accept() => {
                                match accepted {
                                    Ok((stream, peer)) => {
                                        let inner = inner.clone();
                                        tokio::spawn(async move {
                                            serve_connection(stream, peer, inner).await;
                                        });
                                    }
                                    Err(error) => {
                                        log::warn!("traffic proxy accept failed: {}", error.kind());
                                        tokio::time::sleep(Duration::from_millis(50)).await;
                                    }
                                }
                            }
                        }
                    }
                });
            })
            .map_err(|_| "runtimeUnavailable")?;
        *live = Some(Live {
            port: bound,
            fallback_from,
            shutdown: Some(shutdown),
            thread: Some(thread),
            error: error_slot,
        });
        drop(live);
        if let Some(error) = self.inner.live_error() {
            let _ = self.stop();
            return Err(if error == "portUnavailable" {
                "portUnavailable"
            } else {
                "runtimeUnavailable"
            });
        }
        {
            let mut history = self.inner.history.lock().unwrap();
            let resumed = history.capture.resumed();
            let cleared = if history.capture.clear_on_start {
                history.rows.clear();
                history.dropped = 0;
                history.limit = history.capture.limit;
                history.imported = false;
                history.capture.cleared();
                true
            } else {
                false
            };
            if resumed || cleared {
                history.revision = history.revision.wrapping_add(1);
            }
        }
        log::info!("traffic proxy started; address=127.0.0.1:{bound}");
        Ok(self.status())
    }

    pub fn stop(&self) -> Status {
        let live = self.inner.live.lock().unwrap().take();
        if let Some(mut live) = live {
            let port = live.port;
            self.inner.stop_breakpoints();
            if let Some(shutdown) = live.shutdown.take() {
                let _ = shutdown.send(());
            }
            if let Some(thread) = live.thread.take() {
                let _ = thread.join();
            }
            log::info!("traffic proxy stopped; port={port}");
        }
        {
            let mut history = self.inner.history.lock().unwrap();
            if history.capture.resumed() {
                history.revision = history.revision.wrapping_add(1);
            }
        }
        self.status()
    }

    pub fn clear(&self) -> Status {
        {
            let mut history = self.inner.history.lock().unwrap();
            history.rows.clear();
            history.limit = history.capture.limit;
            history.dropped = 0;
            history.imported = false;
            history.capture.cleared();
            history.revision = history.revision.wrapping_add(1);
        }
        self.status()
    }

    /// Pauses or resumes recording new exchanges without touching the proxy
    /// listener or the connections already being relayed.
    pub fn set_paused(&self, paused: bool) -> Status {
        {
            let mut history = self.inner.history.lock().unwrap();
            if history.capture.set_paused(paused) {
                history.revision = history.revision.wrapping_add(1);
            }
        }
        self.status()
    }

    /// Applies the configured history limit and clear-on-start option. The
    /// limit is clamped to the offered range; clearing on start takes effect
    /// the next time the proxy starts.
    pub fn configure_capture(&self, limit: usize, clear_on_start: bool) -> Status {
        {
            let mut history = self.inner.history.lock().unwrap();
            let limit = history.capture.configure(limit, clear_on_start);
            if !history.imported {
                history.limit = limit;
                while history.rows.len() > limit {
                    history.rows.pop_front();
                    history.dropped = history.dropped.saturating_add(1);
                }
                history.revision = history.revision.wrapping_add(1);
            }
        }
        self.status()
    }

    pub fn status(&self) -> Status {
        let (count, revision, limit, dropped, paused, last_recorded_at) = {
            let history = self.inner.history.lock().unwrap();
            (
                history.rows.len(),
                history.revision,
                history.limit,
                history.dropped,
                history.capture.paused,
                history.capture.last_recorded_at,
            )
        };
        self.inner
            .status_at(count, revision, limit, dropped, paused, last_recorded_at)
    }

    /// The history as of `since`; rows are sent only when it changed.
    pub fn snapshot(&self, since: u64) -> Snapshot {
        let (rows, count, revision, limit, dropped, paused, last_recorded_at) = {
            let history = self.inner.history.lock().unwrap();
            let revision = history.revision;
            let rows = (revision != since || since == 0 && !history.rows.is_empty())
                .then(|| history.rows.iter().rev().map(Exchange::summary).collect());
            (
                rows,
                history.rows.len(),
                revision,
                history.limit,
                history.dropped,
                history.capture.paused,
                history.capture.last_recorded_at,
            )
        };
        Snapshot {
            status: self
                .inner
                .status_at(count, revision, limit, dropped, paused, last_recorded_at),
            rows,
            diagnosis: None,
            pending: self.pending_breakpoints(),
        }
    }

    /// The history and its diagnosis when it changed, computed under one
    /// lock so the findings and rows describe the same snapshot.
    pub fn snapshot_with(&self, since: u64, options: &DiagnosisOptions, now: u64) -> Snapshot {
        let running = self.inner.live.lock().unwrap().is_some();
        let (rows, diagnosis, count, revision, limit, dropped, paused, last_recorded_at) = {
            let history = self.inner.history.lock().unwrap();
            let revision = history.revision;
            let send = revision != since || since == 0 && !history.rows.is_empty();
            let rows = send.then(|| history.rows.iter().rev().map(Exchange::summary).collect());
            let diagnosis = Some(diagnose(
                &facts_of(&history.rows),
                options,
                now,
                running,
                history.limit,
                history.dropped,
            ));
            (
                rows,
                diagnosis,
                history.rows.len(),
                revision,
                history.limit,
                history.dropped,
                history.capture.paused,
                history.capture.last_recorded_at,
            )
        };
        Snapshot {
            status: self
                .inner
                .status_at(count, revision, limit, dropped, paused, last_recorded_at),
            rows,
            diagnosis,
            pending: self.pending_breakpoints(),
        }
    }

    /// Diagnosis of the current capture for the given settings.
    pub fn diagnosis(&self, options: &DiagnosisOptions, now: u64) -> TrafficDiagnosis {
        let running = self.inner.live.lock().unwrap().is_some();
        let history = self.inner.history.lock().unwrap();
        diagnose(
            &facts_of(&history.rows),
            options,
            now,
            running,
            history.limit,
            history.dropped,
        )
    }

    /// The structured diagnosis document: the diagnosis plus request
    /// metadata with sensitive query values masked and no bodies or headers.
    pub fn diagnosis_document(&self, options: &DiagnosisOptions, now: u64) -> serde_json::Value {
        let running = self.inner.live.lock().unwrap().is_some();
        let history = self.inner.history.lock().unwrap();
        let diagnosis = diagnose(
            &facts_of(&history.rows),
            options,
            now,
            running,
            history.limit,
            history.dropped,
        );
        let requests: Vec<serde_json::Value> = history.rows.iter().map(request_metadata).collect();
        json!({
            "format": "goodgood-traffic-diagnosis",
            "version": DIAGNOSIS_SCHEMA_VERSION,
            "generatedAt": now,
            "diagnosis": diagnosis,
            "requests": requests,
        })
    }

    /// Saves the current capture's route figures as a baseline without query
    /// values, headers, bodies or cookies.
    pub fn baseline(&self, created_at: u64) -> Result<Baseline, &'static str> {
        let history = self.inner.history.lock().unwrap();
        if history.rows.is_empty() {
            return Err("noTraffic");
        }
        Ok(baseline_from(&facts_of(&history.rows), created_at))
    }

    /// Compares the current capture with a baseline.
    pub fn compare_baseline(
        &self,
        baseline: &Baseline,
        limits: &CompareLimits,
    ) -> Result<CompareReport, &'static str> {
        baseline.validate()?;
        let history = self.inner.history.lock().unwrap();
        Ok(compare_baseline(baseline, &facts_of(&history.rows), limits))
    }

    pub fn detail(&self, id: u64) -> Option<Detail> {
        let history = self.inner.history.lock().unwrap();
        let at = history.rows.partition_point(|row| row.id < id);
        history
            .rows
            .get(at)
            .filter(|row| row.id == id)
            .map(Exchange::detail)
    }

    /// One captured flow with the scopes, masking and paging the AI client
    /// asked for. Returns `notFound` when the flow is no longer in memory.
    pub fn ai_flow(
        &self,
        id: u64,
        request: &ai::FlowRequest,
    ) -> Result<serde_json::Value, &'static str> {
        let history = self.inner.history.lock().unwrap();
        let at = history.rows.partition_point(|row| row.id < id);
        let row = history
            .rows
            .get(at)
            .filter(|row| row.id == id)
            .ok_or("notFound")?;
        Ok(ai::flow_document(&row.detail(), request))
    }

    /// Marks a flow as read by AI clients so the interface can show which
    /// scopes were read and when. Unknown flows are ignored.
    pub fn record_ai_read(&self, id: u64, scopes: &[String], at: u64) -> bool {
        let mut history = self.inner.history.lock().unwrap();
        let index = history.rows.partition_point(|row| row.id < id);
        let Some(row) = history.rows.get_mut(index).filter(|row| row.id == id) else {
            return false;
        };
        row.ai_read = Some(AiRead {
            at,
            scopes: scopes.to_vec(),
        });
        history.revision = history.revision.wrapping_add(1);
        true
    }

    /// The captured request or response body decoded from its content
    /// encoding, with a filename suggested for the save dialog.
    pub fn body_file(&self, id: u64, side: &str) -> Result<BodyFile, &'static str> {
        let history = self.inner.history.lock().unwrap();
        let at = history.rows.partition_point(|row| row.id < id);
        let row = history
            .rows
            .get(at)
            .filter(|row| row.id == id)
            .ok_or("notFound")?;
        let payload = match side {
            "request" => &row.request,
            "response" => &row.response,
            _ => return Err("notFound"),
        };
        if payload.size == 0 {
            return Err("emptyBody");
        }
        if !payload.complete && !payload.ended {
            return Err("bodyIncomplete");
        }
        if payload.size > payload.bytes.len() {
            return Err("bodyTooLarge");
        }
        let encoding = header_value(&payload.headers, "content-encoding").unwrap_or_default();
        let encodings = encodings_of(&encoding);
        let (bytes, truncated) = if encodings.is_empty() {
            (payload.bytes.clone(), false)
        } else {
            decode_chain(&encodings, &payload.bytes, DOWNLOAD_LIMIT)
                .map_err(|_| "bodyDecodeFailed")?
        };
        if truncated {
            return Err("bodyTooLarge");
        }
        let content_type = header_value(&payload.headers, "content-type").unwrap_or_default();
        let filename = download_filename(&row.url, payload, &content_type, side);
        Ok(BodyFile { bytes, filename })
    }

    /// One WebSocket frame as a file: binary frames keep their preview bytes,
    /// text frames are UTF-8 encoded.
    pub fn frame_file(&self, id: u64, index: usize) -> Result<BodyFile, &'static str> {
        let history = self.inner.history.lock().unwrap();
        let at = history.rows.partition_point(|row| row.id < id);
        let row = history
            .rows
            .get(at)
            .filter(|row| row.id == id)
            .ok_or("notFound")?;
        let frame = row.frames.frame(index).ok_or("notFound")?;
        let (bytes, extension) = if frame.binary || frame.kind.eq_ignore_ascii_case("BINARY") {
            (frame.bytes.clone(), "bin")
        } else {
            (frame.text.as_bytes().to_vec(), "txt")
        };
        if bytes.is_empty() {
            return Err("emptyBody");
        }
        Ok(BodyFile {
            bytes,
            filename: format!("frame-{index}.{extension}"),
        })
    }

    /// The captured history as a HAR 1.2 document, oldest first.
    pub fn har(&self) -> serde_json::Value {
        self.har_with(false)
    }

    /// The HAR document, optionally masking authorization, cookie and
    /// sensitive query values. Unmasked output is the default and unchanged.
    pub fn har_with(&self, redact: bool) -> serde_json::Value {
        let history = self.inner.history.lock().unwrap();
        let entries: Vec<_> = history
            .rows
            .iter()
            .map(|row| har_entry(row, redact))
            .collect();
        json!({
            "log": {
                "version": "1.2",
                "creator": {"name": "GoodGood", "version": env!("CARGO_PKG_VERSION")},
                "entries": entries,
            }
        })
    }

    /// Replaces the history with the entries of a HAR 1.2 document so that an
    /// exported or shared capture can be inspected without starting the proxy.
    /// Documents larger than `HAR_FILE_LIMIT` or with more than
    /// `HAR_ENTRY_LIMIT` entries are refused.
    pub fn import_har(&self, text: &str) -> Result<usize, &'static str> {
        if text.len() > HAR_FILE_LIMIT {
            return Err("harTooLarge");
        }
        let value: serde_json::Value = serde_json::from_str(text).map_err(|_| "harInvalid")?;
        let mut history = self.inner.history.lock().unwrap();
        let mut next = history.next_id;
        let rows = har_exchanges(&value, &mut next)?;
        if rows.is_empty() {
            return Err("harEmpty");
        }
        let count = rows.len();
        history.next_id = next;
        history.rows = rows.into_iter().collect();
        history.limit = count;
        history.dropped = 0;
        history.imported = true;
        history.revision = history.revision.wrapping_add(1);
        log::info!("traffic HAR loaded; entries={count}");
        Ok(count)
    }

    /// Sets how long a replay or composed request waits for connecting, writing
    /// and reading a response.
    pub fn set_replay_timeout_ms(&self, ms: u64) {
        let ms = ms.clamp(100, 120_000);
        *self.inner.replay_timeout_ms.lock().unwrap() = ms;
    }

    fn send_plan(&self, plan: ReplayPlan) -> u64 {
        let timeout = Duration::from_millis(*self.inner.replay_timeout_ms.lock().unwrap());
        let started = Instant::now();
        let outcome = send_replay(&plan, self.inner.client.as_ref(), timeout);
        let elapsed = started.elapsed().as_millis() as u64;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let (host, path) = split_url(&plan.url);
        let request = Payload {
            headers: plan.capture_headers.clone(),
            bytes: plan.body.clone(),
            size: plan.body.len(),
            complete: true,
            ended: true,
        };
        let mut history = self.inner.history.lock().unwrap();
        history.next_id += 1;
        let new_id = history.next_id;
        let exchange = match outcome {
            Ok((head, payload)) => {
                let content_type = header_value(&head.headers, "content-type")
                    .and_then(|value| value.split(';').next().map(|part| part.trim().to_owned()))
                    .unwrap_or_default();
                log::info!(
                    "traffic replay finished; status={}; elapsed_ms={elapsed}",
                    head.status
                );
                Exchange {
                    id: new_id,
                    time,
                    method: plan.method.clone(),
                    url: plan.url.clone(),
                    host,
                    path,
                    version: "HTTP/1.1".into(),
                    content_type,
                    status: Some(head.status),
                    reason: head.reason,
                    response_version: head.version,
                    elapsed_ms: Some(elapsed),
                    error: None,
                    websocket: false,
                    finished: true,
                    started: Instant::now(),
                    response_start: None,
                    timings: Timings::default(),
                    certificate_expires_at: None,
                    tunneled: None,
                    ai_read: None,
                    request,
                    response: payload,
                    frames: frames::FrameStore::default(),
                    sse: None,
                    breakpoint: None,
                    rewrite: None,
                    origin: Some(plan.origin.clone()),
                }
            }
            Err(code) => {
                log::info!("traffic replay failed; reason={code}");
                Exchange {
                    id: new_id,
                    time,
                    method: plan.method.clone(),
                    url: plan.url.clone(),
                    host,
                    path,
                    version: "HTTP/1.1".into(),
                    content_type: String::new(),
                    status: None,
                    reason: String::new(),
                    response_version: String::new(),
                    elapsed_ms: Some(elapsed),
                    error: Some(code.to_owned()),
                    websocket: false,
                    finished: true,
                    started: Instant::now(),
                    response_start: None,
                    timings: Timings::default(),
                    certificate_expires_at: None,
                    tunneled: None,
                    ai_read: None,
                    request,
                    response: Payload::default(),
                    frames: frames::FrameStore::default(),
                    sse: None,
                    breakpoint: None,
                    rewrite: None,
                    origin: Some(plan.origin.clone()),
                }
            }
        };
        history.rows.push_back(exchange);
        let cap = history.capture.limit.saturating_add(HAR_ENTRY_LIMIT);
        while history.rows.len() > cap {
            history.rows.pop_front();
            history.dropped = history.dropped.saturating_add(1);
        }
        history.limit = history.limit.max(history.rows.len()).min(cap);
        history.capture.recorded(time);
        history.revision = history.revision.wrapping_add(1);
        new_id
    }

    /// Sends a captured request again on the user's behalf and appends the
    /// response as a new row. Network failures are recorded as an error row so
    /// the attempt stays visible; only unsupported requests return an error.
    pub fn replay(&self, id: u64) -> Result<u64, &'static str> {
        let plan = {
            let history = self.inner.history.lock().unwrap();
            let at = history.rows.partition_point(|row| row.id < id);
            let row = history
                .rows
                .get(at)
                .filter(|row| row.id == id)
                .ok_or("notFound")?;
            replay_plan(row)?
        };
        Ok(self.send_plan(plan))
    }

    /// A draft of a captured request for the edit-and-replay screen. Transport
    /// headers are omitted because sending regenerates them.
    pub fn replay_request(&self, id: u64) -> Option<ReplayRequest> {
        let history = self.inner.history.lock().unwrap();
        let at = history.rows.partition_point(|row| row.id < id);
        let row = history.rows.get(at).filter(|row| row.id == id)?;
        if row.websocket || row.method.eq_ignore_ascii_case("CONNECT") {
            return None;
        }
        let body = if row.request.size == row.request.bytes.len() {
            String::from_utf8(row.request.bytes.clone()).unwrap_or_default()
        } else {
            String::new()
        };
        Some(ReplayRequest {
            method: if row.method.trim().is_empty() {
                "GET".into()
            } else {
                row.method.clone()
            },
            url: row.url.clone(),
            headers: compose::replay_headers(&row.request.headers),
            body,
            source_id: Some(id),
            kind: Some("replay".into()),
        })
    }

    /// Sends an edited captured request or a newly composed request and appends
    /// the result as a new row related to its source. Validation errors return
    /// a stable code; network failures are recorded as an error row.
    pub fn send_request(&self, request: ReplayRequest) -> Result<u64, &'static str> {
        let plan = replay_plan_from_request(&request)?;
        Ok(self.send_plan(plan))
    }

    /// Compares two captured exchanges side by side. Headers are ordered by
    /// name and JSON bodies are formatted so only real differences remain.
    pub fn diff(&self, a: u64, b: u64) -> Result<RequestDiff, &'static str> {
        self.diff_with(a, b, &CompareLimits::default())
    }

    /// Compares two captured exchanges, marking timing regressions against
    /// `limits`.
    pub fn diff_with(
        &self,
        a: u64,
        b: u64,
        limits: &CompareLimits,
    ) -> Result<RequestDiff, &'static str> {
        let history = self.inner.history.lock().unwrap();
        let find = |id: u64| {
            let at = history.rows.partition_point(|row| row.id < id);
            history
                .rows
                .get(at)
                .filter(|row| row.id == id)
                .map(Exchange::detail)
        };
        let left = find(a).ok_or("notFound")?;
        let right = find(b).ok_or("notFound")?;
        Ok(diff_details(&left, &right, limits))
    }

    /// Replaces the breakpoint rules. Invalid rules are reported and leave the
    /// previous rules in place. A running proxy uses the new rules at once.
    pub fn configure_breakpoints(&self, raw: &[serde_json::Value]) -> Vec<RuleError> {
        let (rules, errors) = parse_breakpoints(raw);
        if errors.is_empty() {
            self.inner.breakpoints.lock().unwrap().rules = rules;
        }
        errors
    }

    /// Replaces the rewrite rule groups. Invalid rules are reported and leave
    /// the previous groups in place. A running proxy uses the new rules at once.
    pub fn configure_rewrites(&self, raw: &[serde_json::Value]) -> Vec<RewriteError> {
        let (set, errors) = parse_rewrites(raw);
        if errors.is_empty() {
            *self.inner.rewrites.lock().unwrap() = set;
        }
        errors
    }

    /// Sets how long a flow waits at a breakpoint before continuing unchanged.
    pub fn set_breakpoint_timeout_ms(&self, ms: u64) {
        let ms = ms.clamp(MIN_BREAKPOINT_TIMEOUT_MS, MAX_BREAKPOINT_TIMEOUT_MS);
        self.inner.breakpoints.lock().unwrap().timeout_ms = ms;
    }

    /// The flows currently held at breakpoints, oldest first.
    pub fn pending_breakpoints(&self) -> Vec<PendingBreakpoint> {
        let now = Instant::now();
        let state = self.inner.breakpoints.lock().unwrap();
        let mut pending: Vec<PendingBreakpoint> = state
            .pending
            .values()
            .map(|entry| entry.summary(now))
            .collect();
        pending.sort_by_key(|entry| entry.id);
        pending
    }

    /// The editable contents of one pending breakpoint.
    pub fn breakpoint_detail(&self, id: u64) -> Option<BreakpointDetail> {
        let now = Instant::now();
        let state = self.inner.breakpoints.lock().unwrap();
        state.pending.get(&id).map(|entry| entry.detail(now))
    }

    /// Resumes or aborts one pending breakpoint with the user's edits.
    pub fn resolve_breakpoint(
        &self,
        id: u64,
        resolve: BreakpointResolve,
    ) -> Result<(), &'static str> {
        let mut state = self.inner.breakpoints.lock().unwrap();
        let entry = state.pending.get(&id).ok_or("notFound")?;
        let action = resolve.action.trim().to_ascii_lowercase();
        let decision = match action.as_str() {
            "continue" => {
                if let Some(headers) = &resolve.headers {
                    validate_headers(headers)?;
                }
                if let Some(body) = &resolve.body {
                    if !entry.body_editable {
                        return Err("bodyNotEditable");
                    }
                    if body.len() > BREAKPOINT_BODY_LIMIT {
                        return Err("bodyTooLarge");
                    }
                }
                if let Some(status) = resolve.status
                    && !(100..=599).contains(&status)
                {
                    return Err("invalidStatus");
                }
                if let Some(reason) = &resolve.reason
                    && (reason.len() > 256
                        || reason.contains('\r')
                        || reason.contains('\n')
                        || reason.contains('\0'))
                {
                    return Err("invalidReason");
                }
                BreakpointDecision::Continue {
                    headers: resolve.headers.clone(),
                    body: resolve.body.clone(),
                    status: resolve.status,
                    reason: resolve.reason.clone(),
                }
            }
            "release" => BreakpointDecision::unchanged(),
            "abort" => {
                let status = resolve.abort_status.unwrap_or(entry.abort_status);
                if !(400..=599).contains(&status) {
                    return Err("invalidStatus");
                }
                let body = resolve
                    .abort_body
                    .clone()
                    .unwrap_or_else(|| entry.abort_body.clone());
                if body.len() > MAX_ABORT_BODY_BYTES || body.contains('\0') {
                    return Err("bodyTooLarge");
                }
                BreakpointDecision::Abort {
                    status,
                    body: body.into_bytes(),
                }
            }
            _ => return Err("invalidAction"),
        };
        let Some(entry) = state.pending.remove(&id) else {
            return Err("notFound");
        };
        let sender = entry.sender.ok_or("notFound")?;
        drop(state);
        let _ = sender.send(decision);
        Ok(())
    }

    /// The CA certificate as DER, for checking or installing it in the
    /// current user's root store. Reading the store is the caller's choice;
    /// nothing here writes to it.
    pub fn certificate_der(&self) -> Option<Vec<u8>> {
        self.inner.ca.as_ref().map(|ca| ca.der.clone())
    }

    /// The public CA certificate PEM for saving. The private key is never
    /// included here or written by the export command.
    pub fn certificate_pem(&self) -> Option<String> {
        self.inner.ca.as_ref()?;
        std::fs::read_to_string(&self.inner.ca_path).ok()
    }
}

impl PendingEntry {
    fn summary(&self, now: Instant) -> PendingBreakpoint {
        let remaining_ms = self
            .timeout_ms
            .saturating_sub(now.saturating_duration_since(self.started).as_millis() as u64);
        PendingBreakpoint {
            id: self.id,
            flow_id: self.flow_id,
            phase: self.phase.clone(),
            method: self.method.clone(),
            url: self.url.clone(),
            status: self.status,
            rule_id: self.rule_id.clone(),
            rule_name: self.rule_name.clone(),
            created_at: self.created_at,
            timeout_ms: self.timeout_ms,
            remaining_ms,
            body_size: self.body_size,
            binary: self.body_binary,
            encoding: self.encoding.clone(),
            editable: self.body_editable,
            abort_status: self.abort_status,
            abort_body: self.abort_body.clone(),
        }
    }

    fn detail(&self, now: Instant) -> BreakpointDetail {
        BreakpointDetail {
            pending: self.summary(now),
            headers: self.headers.clone(),
            body_text: self.body_text.clone(),
            binary: self.body_binary,
            truncated: self.body_truncated,
            decoded: self.body_decoded,
            decode_error: self.body_decode_error,
            status: self.status,
            reason: self.reason.clone(),
        }
    }
}

impl Inner {
    fn stop_breakpoints(&self) {
        let entries: Vec<PendingEntry> = {
            let mut state = self.breakpoints.lock().unwrap();
            state.pending.drain().map(|(_, entry)| entry).collect()
        };
        if entries.is_empty() {
            return;
        }
        log::info!(
            "traffic breakpoints released on stop; pending={}",
            entries.len()
        );
        for entry in entries {
            let trace = BreakpointTrace {
                phase: entry.phase.clone(),
                rule_id: entry.rule_id.clone(),
                rule_name: entry.rule_name.clone(),
                outcome: "proxyStopped".into(),
                edited: false,
                abort_status: None,
            };
            let _ = self.row_mut(entry.flow_id, |row| {
                row.breakpoint = Some(trace);
                row.request.ended = true;
                row.request.complete = true;
                row.finished = true;
                row.error.get_or_insert_with(|| "breakpointStopped".into());
                row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
            });
            if let Some(sender) = entry.sender {
                let _ = sender.send(BreakpointDecision::ProxyStopped);
            }
        }
    }

    fn match_breakpoint(&self, ctx: &MatchContext<'_>, phase: &str) -> Option<BreakpointRule> {
        let state = self.breakpoints.lock().unwrap();
        state
            .rules
            .iter()
            .find(|rule| rule.matches(ctx, phase))
            .cloned()
    }

    fn match_rewrites(&self, ctx: &MatchContext<'_>) -> Vec<MatchedRewrite> {
        self.rewrites.lock().unwrap().matched(ctx)
    }

    fn register_breakpoint(
        &self,
        new: NewPending,
    ) -> Option<(u64, oneshot::Receiver<BreakpointDecision>, u64)> {
        let mut state = self.breakpoints.lock().unwrap();
        if state.pending.len() >= MAX_PENDING_BREAKPOINTS {
            return None;
        }
        state.next_id = state.next_id.wrapping_add(1);
        let id = state.next_id;
        let timeout_ms = state.timeout_ms;
        let (sender, receiver) = oneshot::channel();
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let entry = PendingEntry {
            id,
            flow_id: new.flow_id,
            phase: new.phase,
            method: new.method,
            url: new.url,
            status: new.status,
            reason: new.reason,
            rule_id: new.rule_id,
            rule_name: new.rule_name,
            abort_status: new.abort_status,
            abort_body: new.abort_body,
            created_at,
            started: Instant::now(),
            timeout_ms,
            headers: new.headers,
            body_text: new.body_text,
            body_binary: new.body_binary,
            body_size: new.body_size,
            encoding: new.encoding,
            body_decoded: new.body_decoded,
            body_decode_error: new.body_decode_error,
            body_truncated: new.body_truncated,
            body_editable: new.body_editable,
            sender: Some(sender),
        };
        state.pending.insert(id, entry);
        Some((id, receiver, timeout_ms))
    }

    /// Removes a pending entry only if it is still waiting. Returns false when
    /// a resume or abort already claimed it, so the waiting task reads that
    /// decision instead of timing out.
    fn timeout_breakpoint(&self, id: u64) -> bool {
        let mut state = self.breakpoints.lock().unwrap();
        state.pending.remove(&id).is_some()
    }

    fn live_error(&self) -> Option<String> {
        let live = self.live.lock().unwrap();
        let live_error = live
            .as_ref()
            .and_then(|live| live.error.lock().unwrap().clone());
        drop(live);
        live_error.or_else(|| self.history.lock().unwrap().error.clone())
    }
    #[allow(clippy::too_many_arguments)]
    fn status_at(
        &self,
        count: usize,
        revision: u64,
        max_rows: usize,
        dropped: u64,
        paused: bool,
        last_recorded_at: Option<u64>,
    ) -> Status {
        let (running, port, fallback_from) = {
            let live = self.live.lock().unwrap();
            live.as_ref().map_or((false, DEFAULT_PORT, None), |live| {
                (true, live.port, live.fallback_from)
            })
        };
        let ca_dir = self
            .ca_path
            .parent()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (ca_fingerprint, ca_trust, ca_trust_reason) = match &self.ca {
            Some(ca) => (
                ca_trust::fingerprint(&ca.der),
                TrustState::Untrusted.key().to_owned(),
                None,
            ),
            None => (
                String::new(),
                TrustState::Unknown.key().to_owned(),
                self.ca_error.clone(),
            ),
        };
        Status {
            running,
            port,
            address: format!("127.0.0.1:{port}"),
            ca_path: self.ca_path.to_string_lossy().into_owned(),
            ca_dir,
            ca_fingerprint,
            ca_trust,
            ca_trust_reason,
            ca_ready: self.ca.is_some(),
            ca_trusted: false,
            ca_error: self.ca_error.clone(),
            error: self.live_error(),
            count,
            revision,
            max_rows,
            dropped,
            paused,
            last_recorded_at,
            fallback_from,
            no_proxy: String::new(),
            clients: Vec::new(),
        }
    }
    fn begin(&self, head: &RequestHead, url: &str, scheme: &str, peer: SocketAddr) -> u64 {
        let mut history = self.inner_history();
        let time = now_ms();
        if !history.capture.recording() {
            let _ = scheme;
            let _ = peer;
            return 0;
        }
        history.next_id += 1;
        let id = history.next_id;
        let (host, path) = split_url(url);
        history.rows.push_back(Exchange {
            id,
            time,
            method: head.method.clone(),
            url: url.into(),
            host,
            path,
            version: if head.version.is_empty() {
                "HTTP/1.1".into()
            } else {
                head.version.clone()
            },
            content_type: String::new(),
            status: None,
            reason: String::new(),
            response_version: String::new(),
            elapsed_ms: None,
            error: None,
            websocket: false,
            finished: false,
            started: Instant::now(),
            response_start: None,
            timings: Timings::default(),
            certificate_expires_at: None,
            tunneled: None,
            ai_read: None,
            request: Payload {
                headers: head.headers.clone(),
                ..Payload::default()
            },
            response: Payload::default(),
            frames: frames::FrameStore::default(),
            sse: None,
            breakpoint: None,
            rewrite: None,
            origin: None,
        });
        let limit = history.capture.limit;
        while history.rows.len() > limit {
            history.rows.pop_front();
            history.dropped = history.dropped.saturating_add(1);
        }
        history.limit = limit;
        history.imported = false;
        history.capture.recorded(time);
        history.revision = history.revision.wrapping_add(1);
        let _ = scheme;
        let _ = peer;
        id
    }
    /// Records a tunneled CONNECT with only its host, time and outcome.
    fn begin_tunnel(&self, host: &str, port: u16, peer: SocketAddr, reason: &str) -> u64 {
        let mut history = self.inner_history();
        history.next_id += 1;
        let id = history.next_id;
        let authority = header_host(host, port, 443);
        let url = format!("https://{authority}/");
        history.rows.push_back(Exchange {
            id,
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            method: "CONNECT".into(),
            url,
            host: host.to_owned(),
            path: "/".into(),
            version: "HTTP/1.1".into(),
            content_type: String::new(),
            status: None,
            reason: String::new(),
            response_version: String::new(),
            elapsed_ms: None,
            error: None,
            websocket: false,
            finished: false,
            started: Instant::now(),
            response_start: None,
            timings: Timings::default(),
            certificate_expires_at: None,
            tunneled: Some(reason.to_owned()),
            ai_read: None,
            request: Payload::default(),
            response: Payload::default(),
            frames: frames::FrameStore::default(),
            sse: None,
            breakpoint: None,
            rewrite: None,
            origin: None,
        });
        while history.rows.len() > MAX_ROWS {
            history.rows.pop_front();
            history.dropped = history.dropped.saturating_add(1);
        }
        history.limit = MAX_ROWS;
        history.revision = history.revision.wrapping_add(1);
        let _ = peer;
        id
    }
    fn inner_history(&self) -> std::sync::MutexGuard<'_, History> {
        self.history.lock().unwrap()
    }
    fn row_mut<T>(&self, id: u64, change: impl FnOnce(&mut Exchange) -> T) -> Option<T> {
        let mut history = self.history.lock().unwrap();
        let at = history.rows.partition_point(|row| row.id < id);
        let row = history.rows.get_mut(at).filter(|row| row.id == id)?;
        let result = change(row);
        history.revision = history.revision.wrapping_add(1);
        Some(result)
    }

    fn server_config(&self, host: &str) -> Option<Arc<ServerConfig>> {
        let ca = self.ca.as_ref()?;
        if let Some(config) = ca.configs.lock().unwrap().get(host) {
            return Some(config.clone());
        }
        let provider = ca.provider.clone();
        let key = KeyPair::generate().ok()?;
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(DnType::CommonName, host.to_owned());
        match host.parse::<IpAddr>() {
            Ok(address) => params.subject_alt_names.push(SanType::IpAddress(address)),
            Err(_) => {
                let name = rcgen::string::Ia5String::try_from(host).ok()?;
                params.subject_alt_names.push(SanType::DnsName(name));
            }
        }
        let cert = params.signed_by(&key, &ca.issuer).ok()?;
        let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .ok()?
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], private)
            .ok()?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let config = Arc::new(config);
        ca.configs
            .lock()
            .unwrap()
            .insert(host.to_owned(), config.clone());
        Some(config)
    }
}

struct ReplayPlan {
    method: String,
    url: String,
    host: String,
    port: u16,
    tls: bool,
    path: String,
    headers: Vec<(String, String)>,
    capture_headers: Vec<(String, String)>,
    body: Vec<u8>,
    origin: RequestOrigin,
}

fn capture_replay_headers(
    authority: &str,
    headers: &[(String, String)],
    method: &str,
    body_len: usize,
) -> Vec<(String, String)> {
    let mut capture = Vec::with_capacity(headers.len() + 3);
    capture.push(("Host".into(), authority.to_owned()));
    capture.extend(headers.iter().cloned());
    if body_len > 0 || matches!(method, "POST" | "PUT" | "PATCH") {
        capture.push(("Content-Length".into(), body_len.to_string()));
    }
    capture
}

fn replay_plan(row: &Exchange) -> Result<ReplayPlan, &'static str> {
    if row.websocket || row.method.eq_ignore_ascii_case("CONNECT") {
        return Err("replayUnsupported");
    }
    let parsed = url::Url::parse(&row.url).map_err(|_| "replayUnsupported")?;
    let tls = match parsed.scheme() {
        "http" => false,
        "https" => true,
        _ => return Err("replayUnsupported"),
    };
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or("replayUnsupported")?
        .to_owned();
    let port = parsed.port_or_known_default().ok_or("replayUnsupported")?;
    if row.request.size > row.request.bytes.len() {
        // The stored request body is only a prefix; sending it would change
        // the request.
        return Err("replayBodyTooLarge");
    }
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    let method = if row.method.trim().is_empty() {
        "GET".to_owned()
    } else {
        row.method.clone()
    };
    let headers = compose::replay_headers(&row.request.headers);
    let authority = header_host(&host, port, if tls { 443 } else { 80 });
    let capture_headers =
        capture_replay_headers(&authority, &headers, &method, row.request.bytes.len());
    Ok(ReplayPlan {
        method,
        url: row.url.clone(),
        host,
        port,
        tls,
        path,
        headers,
        capture_headers,
        body: row.request.bytes.clone(),
        origin: RequestOrigin {
            kind: "replay".into(),
            source_id: Some(row.id),
        },
    })
}

fn replay_plan_from_request(request: &ReplayRequest) -> Result<ReplayPlan, &'static str> {
    let method = compose::replay_method(&request.method)?;
    let trimmed_url = request.url.trim().to_owned();
    let parsed = compose::replay_url(&trimmed_url)?;
    let tls = parsed.scheme() == "https";
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or("invalidUrl")?
        .to_owned();
    let port = parsed.port_or_known_default().ok_or("invalidUrl")?;
    validate_headers(&request.headers)?;
    let headers = compose::replay_headers(&request.headers);
    let body = request.body.as_bytes().to_vec();
    if body.len() > BODY_LIMIT {
        return Err("requestBodyTooLarge");
    }
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    let authority = header_host(&host, port, if tls { 443 } else { 80 });
    let capture_headers = capture_replay_headers(&authority, &headers, &method, body.len());
    Ok(ReplayPlan {
        method,
        url: trimmed_url,
        host,
        port,
        tls,
        path,
        headers,
        capture_headers,
        body,
        origin: compose::origin_for(request),
    })
}

trait SyncStream: Read + Write {}
impl<T: Read + Write> SyncStream for T {}

fn sync_read_error(error: &io::Error, tls: bool) -> &'static str {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "replayTimeout",
        _ if tls => "replayTlsFailed",
        _ => "replayResponseFailed",
    }
}

fn sync_write_error(error: &io::Error, tls: bool) -> &'static str {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "replayTimeout",
        _ if tls => "replayTlsFailed",
        _ => "replayConnectFailed",
    }
}

fn sync_fill(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    tls: bool,
) -> Result<usize, &'static str> {
    let mut chunk = [0u8; CHUNK];
    match stream.read(&mut chunk) {
        Ok(read) => {
            buffer.extend_from_slice(&chunk[..read]);
            Ok(read)
        }
        Err(error) => Err(sync_read_error(&error, tls)),
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
        return Some(index + 4);
    }
    buffer
        .windows(2)
        .position(|window| window == b"\n\n")
        .map(|index| index + 2)
}

fn read_sync_head(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    tls: bool,
) -> Result<Vec<u8>, &'static str> {
    loop {
        if let Some(end) = find_head_end(buffer) {
            let head = buffer[..end].to_vec();
            buffer.drain(..end);
            return Ok(head);
        }
        if buffer.len() > HEAD_LIMIT {
            return Err("replayResponseFailed");
        }
        if sync_fill(stream, buffer, tls)? == 0 {
            return Err(if tls {
                "replayTlsFailed"
            } else {
                "replayResponseFailed"
            });
        }
    }
}

fn sync_take_line(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    tls: bool,
) -> Result<Vec<u8>, &'static str> {
    loop {
        if let Some(index) = buffer.iter().position(|&byte| byte == b'\n') {
            let line = buffer[..=index].to_vec();
            buffer.drain(..=index);
            return Ok(line);
        }
        if buffer.len() > HEAD_LIMIT {
            return Err("replayResponseFailed");
        }
        if sync_fill(stream, buffer, tls)? == 0 {
            return Err("replayResponseFailed");
        }
    }
}

fn sync_take(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    count: usize,
    tls: bool,
) -> Result<Vec<u8>, &'static str> {
    while buffer.len() < count {
        if sync_fill(stream, buffer, tls)? == 0 {
            return Err("replayResponseFailed");
        }
    }
    let bytes = buffer[..count].to_vec();
    buffer.drain(..count);
    Ok(bytes)
}

struct SyncBody {
    bytes: Vec<u8>,
    size: usize,
    complete: bool,
}

impl SyncBody {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            size: 0,
            complete: true,
        }
    }
    fn push(&mut self, data: &[u8]) {
        self.size = self.size.saturating_add(data.len());
        let room = BODY_LIMIT.saturating_sub(self.bytes.len());
        if room > 0 {
            self.bytes.extend_from_slice(&data[..data.len().min(room)]);
        }
    }
}

fn read_sync_exact(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    length: usize,
    tls: bool,
) -> Result<SyncBody, &'static str> {
    let mut body = SyncBody::new();
    let mut remaining = length;
    while remaining > 0 {
        if body.bytes.len() >= BODY_LIMIT {
            body.size = length;
            body.complete = false;
            return Ok(body);
        }
        if buffer.is_empty() && sync_fill(stream, buffer, tls)? == 0 {
            return Err("replayResponseFailed");
        }
        let take = remaining
            .min(buffer.len())
            .min(BODY_LIMIT - body.bytes.len());
        body.bytes.extend_from_slice(&buffer[..take]);
        buffer.drain(..take);
        body.size += take;
        remaining -= take;
    }
    Ok(body)
}

fn read_sync_chunked(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    tls: bool,
) -> Result<SyncBody, &'static str> {
    let mut body = SyncBody::new();
    loop {
        let line = sync_take_line(stream, buffer, tls)?;
        let size = parse_chunk_size(&line).map_err(|_| "replayResponseFailed")?;
        if size == 0 {
            loop {
                let line = sync_take_line(stream, buffer, tls)?;
                if line == b"\r\n" || line == b"\n" {
                    break;
                }
            }
            return Ok(body);
        }
        let mut remaining = size;
        while remaining > 0 {
            if buffer.is_empty() && sync_fill(stream, buffer, tls)? == 0 {
                return Err("replayResponseFailed");
            }
            let take = remaining.min(buffer.len());
            body.push(&buffer[..take]);
            buffer.drain(..take);
            remaining -= take;
        }
        if body.bytes.len() >= BODY_LIMIT {
            body.complete = false;
            return Ok(body);
        }
        let _ = sync_take(stream, buffer, 2, tls)?;
    }
}

fn read_sync_to_end(
    stream: &mut dyn SyncStream,
    buffer: &mut Vec<u8>,
    tls: bool,
) -> Result<SyncBody, &'static str> {
    let mut body = SyncBody::new();
    if !buffer.is_empty() {
        body.push(buffer);
        buffer.clear();
    }
    if body.bytes.len() >= BODY_LIMIT {
        body.complete = false;
        return Ok(body);
    }
    let mut chunk = [0u8; CHUNK];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(body),
            Ok(read) => {
                body.push(&chunk[..read]);
                if body.bytes.len() >= BODY_LIMIT {
                    body.complete = false;
                    return Ok(body);
                }
            }
            Err(error) => return Err(sync_read_error(&error, tls)),
        }
    }
}

fn send_replay(
    plan: &ReplayPlan,
    client: Option<&Arc<ClientConfig>>,
    timeout: Duration,
) -> Result<(ResponseHead, Payload), &'static str> {
    use std::net::ToSocketAddrs;
    let addresses = (plan.host.as_str(), plan.port)
        .to_socket_addrs()
        .map_err(|_| "replayConnectFailed")?;
    let mut connected = None;
    for address in addresses {
        if let Ok(stream) = std::net::TcpStream::connect_timeout(&address, timeout) {
            connected = Some(stream);
            break;
        }
    }
    let tcp = connected.ok_or("replayConnectFailed")?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));
    let mut stream: Box<dyn SyncStream> = if plan.tls {
        let config = client.ok_or("rootsUnavailable")?.clone();
        let name = ServerName::try_from(plan.host.clone()).map_err(|_| "replayTlsFailed")?;
        let connection =
            rustls::ClientConnection::new(config, name).map_err(|_| "replayTlsFailed")?;
        Box::new(rustls::StreamOwned::new(connection, tcp))
    } else {
        Box::new(tcp)
    };
    let authority = header_host(&plan.host, plan.port, if plan.tls { 443 } else { 80 });
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {authority}\r\n",
        plan.method, plan.path
    );
    for (name, value) in &plan.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if !plan.body.is_empty() || matches!(plan.method.as_str(), "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", plan.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream
        .write_all(head.as_bytes())
        .map_err(|error| sync_write_error(&error, plan.tls))?;
    if !plan.body.is_empty() {
        stream
            .write_all(&plan.body)
            .map_err(|error| sync_write_error(&error, plan.tls))?;
    }
    let _ = stream.flush();
    let mut buffer = Vec::new();
    let response = loop {
        let raw = read_sync_head(&mut *stream, &mut buffer, plan.tls)?;
        let response = parse_response_head(&raw).map_err(|_| "replayResponseFailed")?;
        if response.status < 200 && response.status != 101 {
            continue;
        }
        break response;
    };
    let no_body = plan.method.eq_ignore_ascii_case("HEAD")
        || matches!(response.status, 101 | 204 | 304)
        || (100..200).contains(&response.status);
    let chunked = header_value(&response.headers, "transfer-encoding").is_some_and(|value| {
        value
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
    });
    let length = header_value(&response.headers, "content-length")
        .and_then(|value| value.trim().parse::<usize>().ok());
    let body = if no_body {
        SyncBody::new()
    } else if chunked {
        read_sync_chunked(&mut *stream, &mut buffer, plan.tls)?
    } else if let Some(length) = length {
        read_sync_exact(&mut *stream, &mut buffer, length, plan.tls)?
    } else {
        read_sync_to_end(&mut *stream, &mut buffer, plan.tls)?
    };
    let payload = Payload {
        headers: response.headers.clone(),
        bytes: body.bytes,
        size: body.size,
        complete: body.complete,
        ended: true,
    };
    Ok((response, payload))
}

fn har_exchanges(
    value: &serde_json::Value,
    next_id: &mut u64,
) -> Result<Vec<Exchange>, &'static str> {
    let entries = value
        .get("log")
        .and_then(|log| log.get("entries"))
        .and_then(serde_json::Value::as_array)
        .ok_or("harInvalid")?;
    if entries.len() > HAR_ENTRY_LIMIT {
        return Err("harTooManyEntries");
    }
    let mut rows = Vec::new();
    let mut id = *next_id;
    for entry in entries {
        let candidate = id.saturating_add(1);
        if let Some(row) = har_exchange(entry, candidate) {
            id = candidate;
            rows.push(row);
        }
    }
    *next_id = id;
    Ok(rows)
}

fn har_headers_of(value: Option<&serde_json::Value>) -> Vec<(String, String)> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|headers| {
            headers
                .iter()
                .filter_map(|header| {
                    let name = header.get("name")?.as_str()?.trim();
                    let value = header
                        .get("value")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    (!name.is_empty()).then(|| (name.to_owned(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn har_body_bytes(text: &str, encoding: Option<&str>) -> Vec<u8> {
    let bytes = if encoding == Some("base64") {
        decode_base64(text).unwrap_or_else(|| text.as_bytes().to_vec())
    } else {
        text.as_bytes().to_vec()
    };
    let room = bytes.len().min(HAR_BODY_LIMIT);
    bytes[..room].to_vec()
}

fn har_ms(value: Option<&serde_json::Value>) -> Option<u64> {
    value
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.)
        .map(|value| value.round() as u64)
}

/// Reads a HAR `timings` object. HAR's `connect` includes `ssl`, so the TCP
/// portion subtracts it and neither is counted twice.
fn har_timings(entry: &serde_json::Value) -> Timings {
    let timings = entry.get("timings");
    let field = |name: &str| har_ms(timings.and_then(|value| value.get(name)));
    let dns_ms = field("dns");
    let connect = field("connect");
    let ssl = field("ssl");
    let (tcp_ms, tls_ms) = match (connect, ssl) {
        (Some(connect), Some(ssl)) => (Some(connect.saturating_sub(ssl)), Some(ssl)),
        (Some(connect), None) => (Some(connect), None),
        (None, Some(ssl)) => (None, Some(ssl)),
        (None, None) => (None, None),
    };
    Timings {
        dns_ms,
        tcp_ms,
        tls_ms,
        send_ms: field("send"),
        wait_ms: field("wait"),
        receive_ms: field("receive"),
        reused_connection: entry
            .get("_reusedConnection")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        ..Timings::default()
    }
}

fn har_timings_value(row: &Exchange) -> serde_json::Value {
    let millis = |value: Option<u64>| value.map_or(-1.0, |value| value as f64);
    let connect = match (row.timings.tcp_ms, row.timings.tls_ms) {
        (Some(tcp), Some(tls)) => Some(tcp.saturating_add(tls)),
        (Some(tcp), None) => Some(tcp),
        (None, Some(tls)) => Some(tls),
        (None, None) => None,
    };
    json!({
        "blocked": -1.0,
        "dns": millis(row.timings.dns_ms),
        "connect": millis(connect),
        "ssl": millis(row.timings.tls_ms),
        "send": millis(row.timings.send_ms),
        "wait": millis(row.timings.wait_ms),
        "receive": millis(row.timings.receive_ms),
    })
}

fn har_exchange(entry: &serde_json::Value, id: u64) -> Option<Exchange> {
    let request = entry.get("request")?;
    let url = request.get("url")?.as_str()?.trim().to_owned();
    let method = request.get("method")?.as_str()?.trim().to_owned();
    if url.is_empty() || method.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(&url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let request_headers = har_headers_of(request.get("headers"));
    let mut request_bytes = Vec::new();
    if let Some(post) = request.get("postData")
        && let Some(text) = post.get("text").and_then(serde_json::Value::as_str)
    {
        request_bytes = har_body_bytes(
            text,
            post.get("encoding").and_then(serde_json::Value::as_str),
        );
    }
    let request_body_size = request
        .get("bodySize")
        .and_then(serde_json::Value::as_u64)
        .map(|size| size as usize)
        .unwrap_or(0);
    let request_payload = Payload {
        headers: request_headers,
        size: request_body_size.max(request_bytes.len()),
        bytes: request_bytes,
        complete: true,
        ended: true,
    };
    let response = entry.get("response")?;
    let status = response
        .get("status")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .filter(|&status| status > 0);
    let reason = response
        .get("statusText")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut response_headers = har_headers_of(response.get("headers"));
    // HAR content text is already decoded, so a Content-Encoding header
    // would be applied twice when the preview decodes it.
    response_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
    let mut response_bytes = Vec::new();
    let mut declared_size = 0usize;
    let mut mime = String::new();
    if let Some(content) = response.get("content") {
        mime = content
            .get("mimeType")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if let Some(text) = content.get("text").and_then(serde_json::Value::as_str) {
            declared_size = content
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .map(|size| size as usize)
                .unwrap_or(0);
            response_bytes = har_body_bytes(
                text,
                content.get("encoding").and_then(serde_json::Value::as_str),
            );
        }
    }
    if mime.is_empty() {
        mime = header_from(&response_headers, "content-type")
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .unwrap_or_default();
    }
    let response_body_size = response
        .get("bodySize")
        .and_then(serde_json::Value::as_u64)
        .map(|size| size as usize)
        .unwrap_or(0);
    let response_size = declared_size
        .max(response_bytes.len())
        .max(response_body_size);
    let mut frames = frames::FrameStore::default();
    if let Some(messages) = entry
        .get("_webSocketMessages")
        .and_then(serde_json::Value::as_array)
    {
        for message in messages.iter().take(MAX_FRAMES) {
            let kind = message
                .get("opcode")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("TEXT")
                .to_owned();
            let text = message
                .get("data")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let size = text.len();
            let truncated = size > FRAME_LIMIT;
            let shown: String = if truncated {
                text.chars().take(FRAME_LIMIT).collect()
            } else {
                text
            };
            let time = message
                .get("time")
                .and_then(serde_json::Value::as_f64)
                .map(|value| value.max(0.) as u64)
                .unwrap_or(0);
            let direction =
                if message.get("type").and_then(serde_json::Value::as_str) == Some("send") {
                    "sent"
                } else {
                    "received"
                };
            let frame = if kind.eq_ignore_ascii_case("BINARY") {
                Frame::binary(
                    time,
                    direction,
                    &kind,
                    shown.as_bytes().to_vec(),
                    size,
                    truncated,
                )
            } else {
                Frame::text(time, direction, &kind, shown, size, truncated)
            };
            frames.push(frame);
        }
    }
    let websocket = !frames.is_empty() || matches!(parsed.scheme(), "ws" | "wss");
    let status = status.or(websocket.then_some(101));
    let elapsed_ms = entry
        .get("time")
        .and_then(serde_json::Value::as_f64)
        .filter(|time| time.is_finite() && *time >= 0.)
        .map(|time| time.round() as u64);
    let finished = !entry
        .get("_pending")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let error = entry
        .get("_error")
        .and_then(serde_json::Value::as_str)
        .filter(|error| !error.is_empty())
        .map(str::to_owned);
    let time = entry
        .get("startedDateTime")
        .and_then(serde_json::Value::as_str)
        .and_then(parse_iso8601)
        .unwrap_or(0);
    let version = request
        .get("httpVersion")
        .and_then(serde_json::Value::as_str)
        .filter(|version| !version.is_empty())
        .unwrap_or("HTTP/1.1")
        .to_owned();
    let response_version = response
        .get("httpVersion")
        .and_then(serde_json::Value::as_str)
        .filter(|version| !version.is_empty())
        .unwrap_or("HTTP/1.1")
        .to_owned();
    let (host, path) = split_url(&url);
    Some(Exchange {
        id,
        time,
        method,
        url,
        host,
        path,
        version,
        content_type: mime,
        status,
        reason,
        response_version,
        elapsed_ms,
        error,
        websocket,
        finished,
        started: Instant::now(),
        response_start: None,
        timings: har_timings(entry),
        certificate_expires_at: None,
        tunneled: None,
        ai_read: None,
        request: request_payload,
        response: Payload {
            headers: response_headers,
            bytes: response_bytes,
            size: response_size,
            complete: finished,
            ended: true,
        },
        frames,
        sse: None,
        breakpoint: None,
        rewrite: None,
        origin: None,
    })
}

fn parse_iso8601(text: &str) -> Option<u64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let hour: u32 = text.get(11..13)?.parse().ok()?;
    let minute: u32 = text.get(14..16)?.parse().ok()?;
    let second: u32 = text.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = &text[19..];
    let mut millis = 0u64;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits: String = fraction.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }
        let scaled: String = digits
            .chars()
            .chain(std::iter::repeat_n('0', 3))
            .take(3)
            .collect();
        millis = scaled.parse().ok()?;
        rest = &fraction[digits.len()..];
    }
    let offset: i64 = if rest.is_empty() || rest.eq_ignore_ascii_case("z") {
        0
    } else {
        let sign = match rest.as_bytes()[0] {
            b'+' => 1i64,
            b'-' => -1,
            _ => return None,
        };
        let body = rest.get(1..)?;
        let (hours, minutes) = if let Some((hours, minutes)) = body.split_once(':') {
            (hours, minutes)
        } else if body.len() == 4 {
            (body.get(..2)?, body.get(2..)?)
        } else if body.len() == 2 {
            (body, "0")
        } else {
            return None;
        };
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        sign * (hours * 3600 + minutes * 60)
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64 - offset;
    if seconds < 0 {
        return None;
    }
    Some(seconds as u64 * 1000 + millis)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn diff_details(left: &Detail, right: &Detail, limits: &CompareLimits) -> RequestDiff {
    let limits = limits.clone().sanitized();
    let elapsed_delta_ms = match (left.summary.elapsed_ms, right.summary.elapsed_ms) {
        (Some(a), Some(b)) => Some(b as i64 - a as i64),
        _ => None,
    };
    let slower = match (left.summary.elapsed_ms, right.summary.elapsed_ms) {
        (Some(a), Some(b)) if elapsed_delta_ms.unwrap_or(0) as f64 >= limits.latency_ms as f64 => {
            if a == 0 {
                b > 0
            } else {
                (b as f64 - a as f64) / a as f64 * 100. >= limits.latency_percent
            }
        }
        _ => false,
    };
    let request_headers = diff_headers(&left.request.headers, &right.request.headers);
    let response_headers = diff_headers(&left.response.headers, &right.response.headers);
    let request_body = diff_bodies(&left.request, &right.request);
    let response_body = diff_bodies(&left.response, &right.response);
    let status_changed = left.summary.status != right.summary.status;
    let error_changed = left.summary.error != right.summary.error;
    let delta = ExchangeDelta {
        status_a: left.summary.status,
        status_b: right.summary.status,
        status_changed,
        elapsed_a: left.summary.elapsed_ms,
        elapsed_b: right.summary.elapsed_ms,
        elapsed_delta_ms,
        size_a: left.summary.response_size,
        size_b: right.summary.response_size,
        size_delta: right.summary.response_size as i64 - left.summary.response_size as i64,
        error_a: left.summary.error.clone(),
        error_b: right.summary.error.clone(),
        error_changed,
        slower,
    };
    RequestDiff {
        a: left.summary.clone(),
        b: right.summary.clone(),
        request_headers,
        response_headers,
        request_body,
        response_body,
        delta,
    }
}

fn header_lines(headers: &[(String, String)]) -> Vec<String> {
    let mut lines: Vec<String> = headers
        .iter()
        .map(|(name, value)| format!("{}: {}", name.trim().to_ascii_lowercase(), value.trim()))
        .collect();
    lines.sort();
    lines
}

fn diff_headers(left: &[(String, String)], right: &[(String, String)]) -> DiffSection {
    diff_lines(
        &header_lines(left).join("\n"),
        &header_lines(right).join("\n"),
    )
}

fn body_text(payload: &PayloadView) -> String {
    if payload.binary {
        return format!("[binary {} bytes]", payload.size);
    }
    if payload.text.is_empty() {
        return String::new();
    }
    match serde_json::from_str::<serde_json::Value>(&payload.text) {
        Ok(value) => serde_json::to_string_pretty(&sorted_json(value))
            .unwrap_or_else(|_| payload.text.clone()),
        Err(_) => payload.text.clone(),
    }
}

/// Object keys in sorted order, so formatting does not depend on the order
/// they came in or on the map implementation's order.
fn sorted_json(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<(String, serde_json::Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| (key, sorted_json(item)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sorted_json).collect())
        }
        other => other,
    }
}

fn diff_bodies(left: &PayloadView, right: &PayloadView) -> DiffSection {
    diff_lines(&body_text(left), &body_text(right))
}

fn diff_lines(left: &str, right: &str) -> DiffSection {
    let left_lines: Vec<&str> = if left.is_empty() {
        Vec::new()
    } else {
        left.lines().collect()
    };
    let right_lines: Vec<&str> = if right.is_empty() {
        Vec::new()
    } else {
        right.lines().collect()
    };
    let changed = left_lines != right_lines;
    if !changed {
        let rows = left_lines
            .iter()
            .map(|line| DiffRow {
                left: Some((*line).to_owned()),
                right: Some((*line).to_owned()),
                kind: "same".into(),
            })
            .collect();
        return DiffSection { changed, rows };
    }
    if left_lines.len() > DIFF_LINE_LIMIT || right_lines.len() > DIFF_LINE_LIMIT {
        return DiffSection {
            changed,
            rows: pair_lines(&left_lines, &right_lines),
        };
    }
    let n = left_lines.len();
    let m = right_lines.len();
    let mut table = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if left_lines[i] == right_lines[j] {
                table[i + 1][j + 1].saturating_add(1)
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut rows = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && left_lines[i] == right_lines[j] {
            rows.push(DiffRow {
                left: Some(left_lines[i].to_owned()),
                right: Some(right_lines[j].to_owned()),
                kind: "same".into(),
            });
            i += 1;
            j += 1;
        } else if j < m && (i == n || table[i][j + 1] >= table[i + 1][j]) {
            rows.push(DiffRow {
                left: None,
                right: Some(right_lines[j].to_owned()),
                kind: "added".into(),
            });
            j += 1;
        } else {
            rows.push(DiffRow {
                left: Some(left_lines[i].to_owned()),
                right: None,
                kind: "removed".into(),
            });
            i += 1;
        }
    }
    DiffSection {
        changed,
        rows: pair_changes(rows),
    }
}

fn pair_lines(left: &[&str], right: &[&str]) -> Vec<DiffRow> {
    let count = left.len().max(right.len());
    let mut rows = Vec::with_capacity(count);
    for index in 0..count {
        let left = left.get(index).map(|line| (*line).to_owned());
        let right = right.get(index).map(|line| (*line).to_owned());
        let kind = match (&left, &right) {
            (Some(a), Some(b)) if a == b => "same",
            (Some(_), Some(_)) => "changed",
            (Some(_), None) => "removed",
            (None, Some(_)) => "added",
            (None, None) => continue,
        };
        rows.push(DiffRow {
            left,
            right,
            kind: kind.into(),
        });
    }
    rows
}

fn pair_changes(rows: Vec<DiffRow>) -> Vec<DiffRow> {
    let mut out = Vec::new();
    let mut run: Vec<DiffRow> = Vec::new();
    for row in rows {
        if row.kind == "same" {
            flush_changes(&mut run, &mut out);
            out.push(row);
        } else {
            run.push(row);
        }
    }
    flush_changes(&mut run, &mut out);
    out
}

fn flush_changes(run: &mut Vec<DiffRow>, out: &mut Vec<DiffRow>) {
    if run.is_empty() {
        return;
    }
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for row in run.drain(..) {
        match row.kind.as_str() {
            "removed" => {
                if let Some(left) = row.left {
                    removed.push(left);
                }
            }
            "added" => {
                if let Some(right) = row.right {
                    added.push(right);
                }
            }
            _ => {}
        }
    }
    let count = removed.len().max(added.len());
    for index in 0..count {
        let left = removed.get(index).cloned();
        let right = added.get(index).cloned();
        let kind = match (&left, &right) {
            (Some(_), Some(_)) => "changed",
            (Some(_), None) => "removed",
            (None, Some(_)) => "added",
            (None, None) => continue,
        };
        out.push(DiffRow {
            left,
            right,
            kind: kind.into(),
        });
    }
}

fn har_entry(row: &Exchange, redact: bool) -> serde_json::Value {
    let detail = row.detail();
    let masked_request = mask_headers(&detail.request.headers);
    let masked_response = mask_headers(&detail.response.headers);
    let request_headers = har_headers(if redact {
        &masked_request
    } else {
        &detail.request.headers
    });
    let response_headers = har_headers(if redact {
        &masked_response
    } else {
        &detail.response.headers
    });
    let query: Vec<_> = row
        .url
        .split_once('?')
        .map(|(_, query)| {
            query
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| {
                    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                    let hidden = redact && diagnosis::sensitive_query_key(name);
                    json!({
                        "name": percent_decode(name),
                        "value": if hidden { "•••".to_owned() } else { percent_decode(value) },
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let request_mime = header_from(&detail.request.headers, "content-type");
    let response_mime = header_from(&detail.response.headers, "content-type")
        .or_else(|| (!row.content_type.is_empty()).then(|| row.content_type.clone()))
        .unwrap_or_default();
    let cookies = |headers: &[(String, String)], response: bool| {
        if redact {
            har_cookies(&mask_headers(headers), response)
        } else {
            har_cookies(headers, response)
        }
    };
    let mut request = json!({
        "method": row.method,
        "url": if redact { mask_url(&row.url) } else { row.url.clone() },
        "httpVersion": row.version,
        "headers": request_headers,
        "queryString": query,
        "cookies": cookies(&detail.request.headers, false),
        "headersSize": -1,
        "bodySize": detail.request.size,
    });
    if !detail.request.binary && !detail.request.text.is_empty() {
        request["postData"] = json!({
            "mimeType": request_mime.unwrap_or_default(),
            "text": detail.request.text,
        });
    }
    let mut content = json!({
        "size": detail.response.size,
        "mimeType": response_mime,
    });
    if !detail.response.binary && !detail.response.text.is_empty() {
        content["text"] = json!(detail.response.text);
    }
    if detail.response.truncated {
        content["_truncated"] = json!(true);
    }
    let elapsed = row.elapsed_ms.unwrap_or(0);
    let timings = har_timings_value(row);
    let mut entry = json!({
        "startedDateTime": iso8601(row.time),
        "time": elapsed as f64,
        "request": request,
        "response": {
            "status": row.status.unwrap_or(0),
            "statusText": row.reason,
            "httpVersion": if row.response_version.is_empty() {
                "HTTP/1.1"
            } else {
                row.response_version.as_str()
            },
            "headers": response_headers,
            "cookies": cookies(&detail.response.headers, true),
            "content": content,
            "redirectURL": header_from(&detail.response.headers, "location").unwrap_or_default(),
            "headersSize": -1,
            "bodySize": detail.response.size,
        },
        "cache": {},
        "timings": timings,
    });
    if row.timings.reused_connection {
        entry["_reusedConnection"] = json!(true);
    }
    if let Some(error) = &row.error {
        entry["_error"] = json!(error);
    }
    if !row.finished {
        entry["_pending"] = json!(true);
    }
    if !detail.frames.is_empty() {
        entry["_webSocketMessages"] = detail
            .frames
            .iter()
            .map(|frame| {
                json!({
                    "type": if frame.direction == "sent" { "send" } else { "receive" },
                    "time": frame.time as f64,
                    "opcode": frame.kind,
                    "data": if frame.binary { frame.hex.clone() } else { frame.text.clone() },
                })
            })
            .collect();
    }
    entry
}

fn har_headers(headers: &[(String, String)]) -> Vec<serde_json::Value> {
    headers
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect()
}

fn har_cookies(headers: &[(String, String)], response: bool) -> Vec<serde_json::Value> {
    let mut cookies = Vec::new();
    for (name, value) in headers {
        if response && name.eq_ignore_ascii_case("set-cookie") {
            if let Some(first) = value.split(';').next()
                && let Some((cookie_name, cookie_value)) = first.split_once('=')
            {
                cookies.push(json!({
                    "name": cookie_name.trim(),
                    "value": cookie_value.trim(),
                }));
            }
        } else if !response && name.eq_ignore_ascii_case("cookie") {
            for pair in value.split(';') {
                if let Some((cookie_name, cookie_value)) = pair.split_once('=') {
                    cookies.push(json!({
                        "name": cookie_name.trim(),
                        "value": cookie_value.trim(),
                    }));
                }
            }
        }
    }
    cookies
}

fn header_from(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

fn download_filename(url: &str, payload: &Payload, content_type: &str, side: &str) -> String {
    let from_header = header_from(&payload.headers, "content-disposition")
        .and_then(|value| disposition_filename(&value));
    let from_url = || {
        let path = url.split(['?', '#']).next().unwrap_or_default();
        let segment = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        percent_decode(segment)
    };
    let raw = from_header.unwrap_or_else(from_url);
    let mut name = sanitize_filename(&raw);
    if name.is_empty() {
        name = if side == "request" {
            "request".to_owned()
        } else {
            "download".to_owned()
        };
    }
    if !name.contains('.')
        && let Some(extension) = extension_for(content_type)
    {
        name.push('.');
        name.push_str(extension);
    }
    name
}

fn disposition_filename(value: &str) -> Option<String> {
    for part in value.split(';') {
        let part = part.trim();
        if part.is_char_boundary(10)
            && part.len() > 10
            && part[..10].eq_ignore_ascii_case("filename*=")
        {
            let rest = part[10..].trim().trim_matches('"');
            let encoded = rest
                .split_once("''")
                .map(|(_, value)| value)
                .unwrap_or(rest);
            return Some(percent_decode(encoded));
        }
    }
    for part in value.split(';') {
        let part = part.trim();
        if part.is_char_boundary(9) && part.len() > 9 && part[..9].eq_ignore_ascii_case("filename=")
        {
            return Some(part[9..].trim().trim_matches('"').to_owned());
        }
    }
    None
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|character| {
            !character.is_control()
                && !matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
        })
        .collect();
    let mut cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.chars().count() > 120 {
        cleaned = cleaned.chars().take(120).collect();
    }
    cleaned
}

fn extension_for(content_type: &str) -> Option<&'static str> {
    let media = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match media.as_str() {
        "text/html" | "application/xhtml+xml" => Some("html"),
        "text/css" => Some("css"),
        "text/plain" => Some("txt"),
        "application/javascript" | "text/javascript" => Some("js"),
        "application/json" | "text/json" => Some("json"),
        "application/xml" | "text/xml" => Some("xml"),
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/svg+xml" => Some("svg"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("ico"),
        "application/pdf" => Some("pdf"),
        "application/zip" => Some("zip"),
        "application/gzip" | "application/x-gzip" => Some("gz"),
        "application/wasm" => Some("wasm"),
        "application/octet-stream" => Some("bin"),
        _ => None,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(if bytes[index] == b'+' {
                b' '
            } else {
                bytes[index]
            });
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn iso8601(unix_ms: u64) -> String {
    let seconds = (unix_ms / 1000) as i64;
    let millis = unix_ms % 1000;
    let days = seconds.div_euclid(86_400);
    let day = seconds.rem_euclid(86_400);
    let (year, month, date) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        day / 3600,
        (day % 3600) / 60,
        day % 60
    )
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let date = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month as u32, date as u32)
}

fn der_tlv(data: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (&tag, rest) = data.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, header) = if first < 0x80 {
        (first as usize, 2)
    } else if first == 0x80 {
        return None;
    } else {
        let count = (first & 0x7f) as usize;
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let mut length = 0usize;
        for &byte in &rest[..count] {
            length = (length << 8) | usize::from(byte);
        }
        (length, 2 + count)
    };
    let body = data.get(header..header.checked_add(length)?)?;
    Some((tag, body, header + length))
}

fn der_digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0u32, |acc, &byte| {
        byte.is_ascii_digit()
            .then_some(acc * 10 + u32::from(byte - b'0'))
    })
}

fn der_time_ms(tag: u8, body: &[u8]) -> Option<u64> {
    if body.last() != Some(&b'Z') {
        return None;
    }
    let digits = &body[..body.len().checked_sub(1)?];
    let (year, rest) = match tag {
        0x17 if digits.len() == 12 => {
            let two = der_digits(&digits[..2])?;
            let year = if two >= 50 { 1900 + two } else { 2000 + two };
            (i64::from(year), &digits[2..])
        }
        0x18 if digits.len() == 14 => (i64::from(der_digits(&digits[..4])?), &digits[4..]),
        _ => return None,
    };
    let month = der_digits(&rest[0..2])?;
    let day = der_digits(&rest[2..4])?;
    let hour = der_digits(&rest[4..6])?;
    let minute = der_digits(&rest[6..8])?;
    let second = der_digits(&rest[8..10])?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    u64::try_from(seconds).ok().map(|seconds| seconds * 1000)
}

fn validity_not_after(validity: &[u8]) -> Option<u64> {
    let (tag, content, _) = der_tlv(validity)?;
    if tag != 0x30 {
        return None;
    }
    let (_, _, first) = der_tlv(content)?;
    let (tag, body, _) = der_tlv(content.get(first..)?)?;
    der_time_ms(tag, body)
}

fn certificate_not_after(der: &[u8]) -> Option<u64> {
    let (tag, outer, _) = der_tlv(der)?;
    if tag != 0x30 {
        return None;
    }
    let (tag, tbs, _) = der_tlv(outer)?;
    if tag != 0x30 {
        return None;
    }
    let mut rest = tbs;
    let (first_tag, _, used) = der_tlv(rest)?;
    if first_tag == 0xA0 {
        rest = rest.get(used..)?;
    }
    for _ in 0..3 {
        let (_, _, used) = der_tlv(rest)?;
        rest = rest.get(used..)?;
    }
    let (tag, _, used) = der_tlv(rest)?;
    if tag != 0x30 {
        return None;
    }
    validity_not_after(rest.get(..used)?)
}

fn load_ca(directory: &Path) -> io::Result<(Issuer<'static, KeyPair>, Vec<u8>)> {
    let cert_path = directory.join("ca.crt");
    let key_path = directory.join("ca.key");
    if !cert_path.exists() && !key_path.exists() {
        let key = KeyPair::generate().map_err(|_| io::Error::other("CA generation failed"))?;
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(DnType::CommonName, "GoodGood Local CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let cert = params
            .self_signed(&key)
            .map_err(|_| io::Error::other("CA signing failed"))?;
        let key_pem = key.serialize_pem();
        let cert_pem = cert.pem();
        write_private(&key_path, key_pem.as_bytes())?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        let mut file = options.open(&cert_path)?;
        file.write_all(cert_pem.as_bytes())?;
    }
    let pem = std::fs::read_to_string(&cert_path)?;
    let key_pem = std::fs::read_to_string(&key_path)?;
    let key = KeyPair::from_pem(&key_pem).map_err(|_| io::Error::other("CA key unreadable"))?;
    let issuer =
        Issuer::from_ca_cert_pem(&pem, key).map_err(|_| io::Error::other("CA unreadable"))?;
    let der = certificate_der(&pem)?;
    Ok((issuer, der))
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::fs::OpenOptions;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        // The directory is under the current user's local app data.
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)
}

fn certificate_der(pem: &str) -> io::Result<Vec<u8>> {
    let body = pem
        .lines()
        .filter(|line| !line.trim_start().starts_with("-----"))
        .collect::<String>();
    decode_base64(&body).ok_or_else(|| io::Error::other("CA certificate unreadable"))
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut group = [0u8; 4];
    let mut used = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        group[used] = value;
        used += 1;
        if used == 4 {
            out.push((group[0] << 2) | (group[1] >> 4));
            out.push((group[1] << 4) | (group[2] >> 2));
            out.push((group[2] << 6) | group[3]);
            used = 0;
        }
    }
    match used {
        0 => {}
        2 => out.push((group[0] << 2) | (group[1] >> 4)),
        3 => {
            out.push((group[0] << 2) | (group[1] >> 4));
            out.push((group[1] << 4) | (group[2] >> 2));
        }
        _ => return None,
    }
    Some(out)
}

fn client_config(extra: &[Vec<u8>]) -> io::Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in extra {
        let _ = roots.add(rustls::pki_types::CertificateDer::from(cert.clone()));
    }
    let provider = Arc::new(ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| io::Error::other("TLS versions"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
type AsyncStream = Box<dyn Stream>;

struct Upstream {
    key: String,
    reader: BufReader<AsyncStream>,
    certificate_expires_at: Option<u64>,
}

/// Tracks one proxy client connection until it ends so the interface can
/// show which programs are using the proxy.
struct ClientMark {
    inner: Arc<Inner>,
    port: u16,
    token: u64,
}

impl ClientMark {
    fn open(inner: Arc<Inner>, port: u16) -> Self {
        let token = inner.next_client.fetch_add(1, Ordering::Relaxed);
        inner
            .client_ports
            .lock()
            .unwrap()
            .insert(port, (token, Instant::now(), true));
        Self { inner, port, token }
    }
}

impl Drop for ClientMark {
    fn drop(&mut self) {
        let mut ports = self.inner.client_ports.lock().unwrap();
        if let Some(entry) = ports.get_mut(&self.port)
            && entry.0 == self.token
        {
            entry.1 = Instant::now();
            entry.2 = false;
        }
    }
}

async fn serve_connection(stream: TcpStream, peer: SocketAddr, inner: Arc<Inner>) {
    let _client = ClientMark::open(inner.clone(), peer.port());
    let _ = stream.set_nodelay(true);
    let reader = BufReader::new(stream);
    let (read, mut write) = tokio::io::split(reader);
    let mut read = BufReader::new(read);
    let Some(raw) = read_head_raw(&mut read).await else {
        return;
    };
    let Ok(head) = parse_request_head(&raw) else {
        let _ = write
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
        return;
    };
    if head.method == "CONNECT" {
        let tunnel_start = Instant::now();
        let Some((host, port)) = split_host_port(&head.target, 443) else {
            let _ = write
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
            return;
        };
        let action = scope::classify(&inner.scope.lock().unwrap().clone(), &host);
        if action != HostAction::Capture {
            let reason = match action {
                HostAction::Bypass => "bypass",
                HostAction::OutOfScope => "outOfScope",
                HostAction::Capture => unreachable!(),
            };
            let id = inner.begin_tunnel(&host, port, peer, reason);
            let upstream = match connect_plain(&host, port).await {
                Ok(upstream) => upstream,
                Err(error) => {
                    finish(&inner, id, Some(error));
                    let _ = write
                        .write_all(
                            b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                        )
                        .await;
                    return;
                }
            };
            if write
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .is_err()
            {
                finish(&inner, id, Some("clientWriteFailed"));
                return;
            }
            let buffered = read.into_inner().unsplit(write);
            let mut stream = buffered.into_inner();
            let mut upstream = upstream;
            let error = match tokio::io::copy_bidirectional(&mut stream, &mut upstream).await {
                Ok(_) => None,
                Err(_) => Some("upstreamClosed"),
            };
            finish(&inner, id, error);
            return;
        }
        if inner.server_config(&host).is_none() {
            record_tunnel_failure(
                &inner,
                &head,
                &host,
                port,
                peer,
                "tlsUnavailable",
                Some(tunnel_start.elapsed().as_millis() as u64),
            );
            let _ = write
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
            return;
        }
        if write
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }
        let tunnel_ms = tunnel_start.elapsed().as_millis() as u64;
        let authority = header_host(&host, port, 443);
        let buffered = read.into_inner().unsplit(write);
        let stream = buffered.into_inner();
        if let Err(error) = accept_tunnel(
            stream,
            host.clone(),
            authority,
            peer,
            inner.clone(),
            Some(tunnel_ms),
        )
        .await
        {
            record_tunnel_failure(&inner, &head, &host, port, peer, error, Some(tunnel_ms));
        }
        return;
    }
    serve_loop(
        read,
        write,
        Some(head),
        inner,
        Target {
            peer,
            fixed: None,
            scheme: "http",
            tls: false,
            tunnel_ms: None,
        },
    )
    .await;
}

async fn serve_https(
    stream: BufReader<tokio_rustls::server::TlsStream<TcpStream>>,
    authority: String,
    peer: SocketAddr,
    inner: Arc<Inner>,
    tunnel_ms: Option<u64>,
) {
    let (read, write) = tokio::io::split(stream);
    let read = BufReader::new(read);
    serve_loop(
        read,
        write,
        None,
        inner,
        Target {
            peer,
            fixed: Some(authority),
            scheme: "https",
            tls: true,
            tunnel_ms,
        },
    )
    .await;
}

struct Target {
    peer: SocketAddr,
    fixed: Option<String>,
    scheme: &'static str,
    tls: bool,
    tunnel_ms: Option<u64>,
}

async fn serve_loop<S>(
    mut read: BufReader<ReadHalf<BufReader<S>>>,
    mut write: WriteHalf<BufReader<S>>,
    mut first: Option<RequestHead>,
    inner: Arc<Inner>,
    target: Target,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut upstream = None;
    loop {
        let head = match first.take() {
            Some(head) => head,
            None => {
                let Some(raw) = read_head_raw(&mut read).await else {
                    break;
                };
                match parse_request_head(&raw) {
                    Ok(head) => head,
                    Err(_) => {
                        let _ = write
                            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        break;
                    }
                }
            }
        };
        let keep = serve_request(&mut read, &mut write, &mut upstream, head, &inner, &target).await;
        if !keep {
            break;
        }
    }
    let _ = write.shutdown().await;
}

fn record_tunnel_failure(
    inner: &Arc<Inner>,
    head: &RequestHead,
    host: &str,
    port: u16,
    peer: SocketAddr,
    error: &str,
    tunnel_ms: Option<u64>,
) {
    let authority = header_host(host, port, 443);
    let url = format!("https://{authority}/");
    let id = inner.begin(head, &url, "https", peer);
    let _ = inner.row_mut(id, |row| {
        row.timings.connect_tunnel_ms = tunnel_ms;
    });
    finish(inner, id, Some(error));
}

async fn accept_tunnel(
    stream: TcpStream,
    host: String,
    authority: String,
    peer: SocketAddr,
    inner: Arc<Inner>,
    tunnel_ms: Option<u64>,
) -> Result<(), &'static str> {
    let Some(config) = inner.server_config(&host) else {
        return Err("tlsUnavailable");
    };
    let acceptor = TlsAcceptor::from(config);
    let Ok(tls) = tokio::time::timeout(CONNECT_TIMEOUT, acceptor.accept(stream)).await else {
        return Err("tlsTimeout");
    };
    let Ok(tls) = tls else {
        return Err("tlsHandshakeFailed");
    };
    serve_https(BufReader::new(tls), authority, peer, inner, tunnel_ms).await;
    Ok(())
}

/// Opens a plain TCP connection to the tunneled target without intercepting
/// TLS. Used for bypassed and out-of-scope CONNECT requests.
async fn connect_plain(host: &str, port: u16) -> Result<TcpStream, &'static str> {
    let addresses =
        match tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((host, port))).await {
            Ok(Ok(addresses)) => addresses.collect::<Vec<_>>(),
            Ok(Err(_)) => return Err("upstreamUnavailable"),
            Err(_) => return Err("upstreamTimeout"),
        };
    if addresses.is_empty() {
        return Err("upstreamUnavailable");
    }
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut connected = None;
    for address in addresses {
        let left = CONNECT_TIMEOUT.saturating_sub(deadline.elapsed());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                connected = Some(stream);
                break;
            }
            Ok(Err(_)) => {}
            Err(_) => break,
        }
    }
    let stream = connected.ok_or("upstreamUnavailable")?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

struct RequestHead {
    method: String,
    target: String,
    version: String,
    headers: Vec<(String, String)>,
}

struct ResponseHead {
    version: String,
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
}

/// Reads one line into `line`, stopping at the first newline. The line may
/// not grow past `limit` bytes: bytes are checked as each buffered chunk
/// arrives, so a peer cannot grow memory without sending a newline.
async fn read_line_limited<R: AsyncBufRead + Unpin>(
    read: &mut R,
    line: &mut Vec<u8>,
    limit: usize,
) -> io::Result<usize> {
    line.clear();
    loop {
        let available = read.fill_buf().await?;
        if available.is_empty() {
            return Ok(line.len());
        }
        let (take, complete) = match available.iter().position(|&byte| byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if take > limit.saturating_sub(line.len()) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        line.extend_from_slice(&available[..take]);
        read.consume(take);
        if complete {
            return Ok(line.len());
        }
    }
}

async fn read_head_raw<R: AsyncBufRead + Unpin>(read: &mut R) -> Option<Vec<u8>> {
    let mut raw = Vec::new();
    let mut line = Vec::new();
    loop {
        let remaining = HEAD_LIMIT.checked_sub(raw.len())?;
        match read_line_limited(read, &mut line, remaining).await {
            Ok(0) => return None,
            Ok(_) => {}
            Err(_) => return None,
        }
        raw.extend_from_slice(&line);
        if raw.ends_with(b"\r\n\r\n") || raw.ends_with(b"\n\n") {
            return Some(raw);
        }
    }
}

fn parse_request_head(raw: &[u8]) -> Result<RequestHead, ()> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
    let first = lines.next().ok_or(())?;
    let mut parts = first.splitn(3, ' ');
    let method = parts.next().filter(|s| !s.is_empty()).ok_or(())?;
    let target = parts.next().filter(|s| !s.is_empty()).ok_or(())?;
    let version = parts.next().filter(|s| !s.is_empty()).unwrap_or("HTTP/1.1");
    let headers = parse_header_lines(lines);
    Ok(RequestHead {
        method: method.to_owned(),
        target: target.to_owned(),
        version: version.to_owned(),
        headers,
    })
}

fn parse_response_head(raw: &[u8]) -> Result<ResponseHead, ()> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
    let first = lines.next().ok_or(())?;
    let mut parts = first.splitn(3, ' ');
    let version = parts.next().filter(|s| !s.is_empty()).ok_or(())?;
    let status = parts.next().and_then(|s| s.parse::<u16>().ok()).ok_or(())?;
    let reason = parts.next().unwrap_or("").to_owned();
    Ok(ResponseHead {
        version: version.to_owned(),
        status,
        reason,
        headers: parse_header_lines(lines),
    })
}

fn parse_header_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    headers
}

fn header_value(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

fn has_token(headers: &[(String, String)], name: &str, token: &str) -> bool {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .any(|(_, value)| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(token))
        })
}

fn split_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let authority = authority.trim();
    if authority.is_empty() {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None if tail.is_empty() => default_port,
            None => return None,
        };
        return Some((host.to_owned(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            let port = port.parse().ok()?;
            Some((host.to_owned(), port))
        }
        Some(_) => Some((authority.to_owned(), default_port)),
        None => Some((authority.to_owned(), default_port)),
    }
}

fn header_host(host: &str, port: u16, default_port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else if port == default_port {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    }
}

fn split_url(url: &str) -> (String, String) {
    match url::Url::parse(url) {
        Ok(parsed) => {
            let mut path = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                path.push('?');
                path.push_str(query);
            }
            (parsed.host_str().unwrap_or("").to_owned(), path)
        }
        Err(_) => (String::new(), url.to_owned()),
    }
}

fn target_url(
    target: &str,
    fixed: Option<&str>,
    scheme: &str,
) -> Option<(String, String, u16, String)> {
    if target.starts_with("http://") || target.starts_with("https://") {
        let url = url::Url::parse(target).ok()?;
        let scheme = url.scheme().to_owned();
        let host = url.host_str()?.to_owned();
        let port = url.port_or_known_default()?;
        let mut path = url.path().to_owned();
        if let Some(query) = url.query() {
            path.push('?');
            path.push_str(query);
        }
        return Some((scheme, host, port, path));
    }
    if let Some(authority) = fixed {
        let (host, port) = split_host_port(authority, if scheme == "https" { 443 } else { 80 })?;
        let path = if target.is_empty() {
            "/".into()
        } else {
            target.to_owned()
        };
        return Some((scheme.to_owned(), host, port, path));
    }
    None
}

struct EditBody {
    text: String,
    binary: bool,
    truncated: bool,
    decoded: bool,
    decode_error: bool,
    editable: bool,
}

fn validate_headers(headers: &[(String, String)]) -> Result<(), &'static str> {
    if headers.len() > 200 {
        return Err("tooManyHeaders");
    }
    let mut total = 0usize;
    for (name, value) in headers {
        let name = name.trim();
        if !valid_token(name) || name.len() > 128 {
            return Err("invalidHeader");
        }
        if value.len() > 8192 || value.contains(['\r', '\n', '\0']) {
            return Err("invalidHeader");
        }
        total = total.saturating_add(name.len() + value.len() + 4);
        if total > HEAD_LIMIT {
            return Err("headerTooLarge");
        }
    }
    Ok(())
}

fn edit_body_view(encoding: &str, bytes: &[u8], content_type: &str) -> EditBody {
    let encodings = encodings_of(encoding);
    let declared_binary = is_binary(content_type);
    if bytes.is_empty() {
        return EditBody {
            text: String::new(),
            binary: declared_binary,
            truncated: false,
            decoded: false,
            decode_error: false,
            editable: !declared_binary,
        };
    }
    if declared_binary {
        return EditBody {
            text: String::new(),
            binary: true,
            truncated: false,
            decoded: false,
            decode_error: false,
            editable: false,
        };
    }
    let (data, decoded, cut) = if encodings.is_empty() {
        (bytes.to_vec(), false, false)
    } else {
        match decode_chain(&encodings, bytes, BODY_LIMIT) {
            Ok((data, cut)) => (data, true, cut),
            Err(()) => {
                return EditBody {
                    text: String::new(),
                    binary: false,
                    truncated: false,
                    decoded: false,
                    decode_error: true,
                    editable: false,
                };
            }
        }
    };
    if looks_binary(&data) {
        return EditBody {
            text: String::new(),
            binary: true,
            truncated: cut,
            decoded,
            decode_error: false,
            editable: false,
        };
    }
    let truncated = cut || data.len() > BREAKPOINT_BODY_LIMIT;
    if truncated {
        let preview_bytes = &data[..data.len().min(PREVIEW_LIMIT)];
        return EditBody {
            text: String::from_utf8_lossy(preview_bytes).into_owned(),
            binary: false,
            truncated: true,
            decoded,
            decode_error: false,
            editable: false,
        };
    }
    match String::from_utf8(data) {
        Ok(text) => EditBody {
            text,
            binary: false,
            truncated: false,
            decoded,
            decode_error: false,
            editable: true,
        },
        Err(error) => EditBody {
            text: String::from_utf8_lossy(error.as_bytes()).into_owned(),
            binary: true,
            truncated: false,
            decoded,
            decode_error: false,
            editable: false,
        },
    }
}

fn canonical_reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

fn breakpoint_request_headers(head: &RequestHead, authority: &str) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = head
        .headers
        .iter()
        .filter(|(name, _)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "proxy-connection"
                    | "proxy-authorization"
                    | "connection"
                    | "keep-alive"
                    | "transfer-encoding"
                    | "expect"
            )
        })
        .cloned()
        .collect();
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        headers.insert(0, ("Host".into(), authority.to_owned()));
    }
    headers
}

fn breakpoint_response_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding"
            )
        })
        .cloned()
        .collect()
}

fn prepare_request_headers(
    mut headers: Vec<(String, String)>,
    authority: &str,
    body_len: usize,
    send_length: bool,
) -> Vec<(String, String)> {
    headers.retain(|(name, _)| {
        !matches!(
            name.to_ascii_lowercase().as_str(),
            "connection"
                | "keep-alive"
                | "proxy-connection"
                | "proxy-authorization"
                | "transfer-encoding"
                | "content-length"
                | "expect"
                | "upgrade"
        )
    });
    let mut has_host = false;
    for (name, _) in &headers {
        if name.eq_ignore_ascii_case("host") {
            has_host = true;
            break;
        }
    }
    if !has_host {
        headers.insert(0, ("Host".into(), authority.to_owned()));
    }
    if send_length {
        headers.push(("Content-Length".into(), body_len.to_string()));
    }
    headers
}

fn prepare_response_headers(
    mut headers: Vec<(String, String)>,
    body_len: usize,
    no_body: bool,
    head_method: bool,
    original_length: Option<String>,
) -> Vec<(String, String)> {
    headers.retain(|(name, _)| {
        !matches!(
            name.to_ascii_lowercase().as_str(),
            "connection"
                | "keep-alive"
                | "proxy-connection"
                | "transfer-encoding"
                | "content-length"
        )
    });
    if !no_body {
        headers.push(("Content-Length".into(), body_len.to_string()));
    } else if head_method && let Some(length) = original_length {
        headers.push(("Content-Length".into(), length));
    }
    headers
}

async fn read_body_bytes<R: AsyncBufRead + AsyncRead + Unpin>(
    read: &mut R,
    chunked: bool,
    length: Option<u64>,
    until_eof: bool,
) -> Result<Vec<u8>, &'static str> {
    if chunked {
        let mut out = Vec::new();
        let mut line = Vec::new();
        loop {
            let n = read_line_limited(read, &mut line, HEAD_LIMIT)
                .await
                .map_err(|_| "bodyRelayFailed")?;
            if n == 0 {
                return Err("bodyRelayFailed");
            }
            let size = parse_chunk_size(&line).map_err(|_| "bodyRelayFailed")?;
            if size == 0 {
                loop {
                    let n = read_line_limited(read, &mut line, HEAD_LIMIT)
                        .await
                        .map_err(|_| "bodyRelayFailed")?;
                    if n == 0 || line == b"\r\n" || line == b"\n" {
                        break;
                    }
                }
                return Ok(out);
            }
            if out.len().saturating_add(size) > BODY_LIMIT {
                return Err("bodyTooLarge");
            }
            let start = out.len();
            out.resize(start + size, 0);
            read.read_exact(&mut out[start..])
                .await
                .map_err(|_| "bodyRelayFailed")?;
            let mut ending = [0u8; 2];
            read.read_exact(&mut ending)
                .await
                .map_err(|_| "bodyRelayFailed")?;
        }
    }
    if let Some(length) = length {
        if length > BODY_LIMIT as u64 {
            return Err("bodyTooLarge");
        }
        let mut out = vec![0u8; length as usize];
        read.read_exact(&mut out)
            .await
            .map_err(|_| "bodyRelayFailed")?;
        return Ok(out);
    }
    if until_eof {
        let mut out = Vec::new();
        let mut chunk = [0u8; CHUNK];
        loop {
            let n = read.read(&mut chunk).await.map_err(|_| "bodyRelayFailed")?;
            if n == 0 {
                return Ok(out);
            }
            if out.len().saturating_add(n) > BODY_LIMIT {
                return Err("bodyTooLarge");
            }
            out.extend_from_slice(&chunk[..n]);
        }
    }
    Ok(Vec::new())
}

async fn hold_breakpoint(inner: &Arc<Inner>, new: NewPending) -> BreakpointDecision {
    let Some((id, mut receiver, timeout_ms)) = inner.register_breakpoint(new) else {
        return BreakpointDecision::unchanged();
    };
    tokio::select! {
        biased;
        decision = &mut receiver => decision.unwrap_or_else(|_| BreakpointDecision::unchanged()),
        _ = tokio::time::sleep(Duration::from_millis(timeout_ms)) => {
            if inner.timeout_breakpoint(id) {
                BreakpointDecision::TimedOut
            } else {
                receiver.await.unwrap_or_else(|_| BreakpointDecision::unchanged())
            }
        }
    }
}

fn record_breakpoint(
    inner: &Inner,
    id: u64,
    phase: &str,
    rule: &BreakpointRule,
    outcome: &str,
    edited: bool,
    abort_status: Option<u16>,
) {
    let trace = BreakpointTrace {
        phase: phase.into(),
        rule_id: rule.id.clone(),
        rule_name: rule.name.clone(),
        outcome: outcome.into(),
        edited,
        abort_status,
    };
    let _ = inner.row_mut(id, |row| row.breakpoint = Some(trace));
}

fn store_request(inner: &Inner, id: u64, headers: &[(String, String)], body: &[u8]) {
    let _ = inner.row_mut(id, |row| {
        row.request.headers = headers.to_vec();
        row.request.bytes = body.to_vec();
        row.request.size = body.len();
        row.request.complete = true;
        row.request.ended = true;
    });
}

fn store_rewrite_trace(
    inner: &Inner,
    id: u64,
    applied: &[AppliedRule],
    changes: &[RewriteChange],
    delayed_ms: u64,
) {
    if applied.is_empty() {
        return;
    }
    let trace = RewriteTrace {
        applied_rules: applied.to_vec(),
        changes: changes.to_vec(),
        delayed_ms,
    };
    let _ = inner.row_mut(id, |row| row.rewrite = Some(trace));
}

struct RewriteResponseState {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    body_replaced: bool,
}

#[allow(clippy::too_many_arguments)]
fn apply_rewrite_response(
    rules: &[MatchedRewrite],
    applied: &mut [AppliedRule],
    state: &mut RewriteResponseState,
    changes: &mut Vec<RewriteChange>,
    status_before: u16,
    reason_before: &str,
    headers_before: &[(String, String)],
    body_preview_before: &str,
    allow_body: bool,
) {
    for (index, entry) in rules.iter().enumerate() {
        let actions = &entry.rule.actions;
        let mut changed = false;
        if !actions.response_headers.is_empty() {
            changed |= apply_header_ops(&mut state.headers, &actions.response_headers);
        }
        if let Some(content_type) = &actions.content_type {
            changed |= set_header(&mut state.headers, "Content-Type", content_type);
        }
        if let Some(status) = actions.response_status
            && status != state.status
        {
            state.status = status;
            state.reason = canonical_reason(status).to_owned();
            changed = true;
        }
        if allow_body && let Some(text) = &actions.response_body {
            let bytes = text.clone().into_bytes();
            let encoded = state
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-encoding"));
            if state.body_replaced || encoded || bytes != state.body {
                state.body = bytes;
                state.body_replaced = true;
                changed = true;
            }
        }
        if changed {
            applied[index].changed = true;
        }
    }
    if state.body_replaced {
        state
            .headers
            .retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
    }
    record_header_changes(
        "responseHeaders",
        headers_before,
        &state.headers,
        changes,
        MAX_REWRITE_CHANGES,
    );
    if state.body_replaced {
        record_change(
            "body",
            body_preview_before,
            &String::from_utf8_lossy(&state.body),
            changes,
            MAX_REWRITE_CHANGES,
        );
    }
    if state.status != status_before {
        record_change(
            "status",
            &format!("{status_before} {reason_before}"),
            &format!("{} {}", state.status, state.reason),
            changes,
            MAX_REWRITE_CHANGES,
        );
    }
}

fn abort_response_headers(body: &[u8]) -> Vec<(String, String)> {
    let mut headers = vec![("Content-Length".into(), body.len().to_string())];
    if !body.is_empty() {
        headers.insert(
            0,
            ("Content-Type".into(), "text/plain; charset=utf-8".into()),
        );
    }
    headers
}

#[allow(clippy::too_many_arguments)]
async fn deliver_debug_response<W: AsyncWrite + Unpin>(
    write: &mut W,
    inner: &Inner,
    id: u64,
    version: String,
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    no_body: bool,
    trace: Option<BreakpointTrace>,
) -> bool {
    let content_type = header_value(&headers, "content-type")
        .and_then(|value| value.split(';').next().map(|part| part.trim().to_owned()))
        .unwrap_or_default();
    let _ = inner.row_mut(id, |row| {
        row.status = Some(status);
        row.reason = reason.clone();
        row.response_version = version.clone();
        row.content_type = content_type;
        row.response = Payload {
            headers: headers.clone(),
            bytes: if no_body { Vec::new() } else { body.clone() },
            size: if no_body { 0 } else { body.len() },
            complete: true,
            ended: true,
        };
        if let Some(trace) = trace {
            row.breakpoint = Some(trace);
        }
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
    });
    let mut write_headers = headers;
    if write_response_head(write, &version, status, &reason, &mut write_headers, false)
        .await
        .is_err()
    {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    if !no_body && !body.is_empty() && write.write_all(&body).await.is_err() {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    finish(inner, id, None);
    false
}

#[allow(clippy::too_many_arguments)]
async fn serve_debug_request<R, W>(
    read: &mut R,
    write: &mut W,
    head: RequestHead,
    inner: &Arc<Inner>,
    target: &Target,
    id: u64,
    request_scheme: &str,
    host: &str,
    port: u16,
    path: &str,
    authority: &str,
    request_rule: Option<BreakpointRule>,
    response_rule: Option<BreakpointRule>,
    rewrite_rules: Vec<MatchedRewrite>,
) -> bool
where
    R: AsyncBufRead + AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let method = if head.method.trim().is_empty() {
        "GET".to_owned()
    } else {
        head.method.clone()
    };
    let request_url = format!("{request_scheme}://{authority}{path}");
    let request_encoding = header_value(&head.headers, "content-encoding").unwrap_or_default();
    let request_content_type = header_value(&head.headers, "content-type").unwrap_or_default();
    let original_chunked = header_value(&head.headers, "transfer-encoding").is_some_and(|value| {
        value
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
    });
    let original_length: Option<u64> =
        header_value(&head.headers, "content-length").and_then(|value| value.trim().parse().ok());
    let request_body = match read_body_bytes(read, original_chunked, original_length, false).await {
        Ok(body) => body,
        Err(code) => {
            let status = if code == "bodyTooLarge" { 413 } else { 400 };
            let reason = if code == "bodyTooLarge" {
                "Payload Too Large"
            } else {
                "Bad Request"
            };
            finish(inner, id, Some(code));
            return write_simple_error(write, status, reason).await;
        }
    };
    let mut headers = breakpoint_request_headers(&head, authority);
    let mut applied: Vec<AppliedRule> = rewrite_rules
        .iter()
        .map(|entry| AppliedRule {
            id: entry.rule.id.clone(),
            name: entry.rule.name.clone(),
            group_id: entry.group_id.clone(),
            group_name: entry.group_name.clone(),
            changed: false,
            delayed_ms: entry.rule.actions.delay_ms,
        })
        .collect();
    let mut changes: Vec<RewriteChange> = Vec::new();
    let request_headers_before = headers.clone();
    for (index, entry) in rewrite_rules.iter().enumerate() {
        if !entry.rule.actions.request_headers.is_empty()
            && apply_header_ops(&mut headers, &entry.rule.actions.request_headers)
        {
            applied[index].changed = true;
        }
    }
    record_header_changes(
        "requestHeaders",
        &request_headers_before,
        &headers,
        &mut changes,
        MAX_REWRITE_CHANGES,
    );
    let body_view = edit_body_view(&request_encoding, &request_body, &request_content_type);
    let mut body = request_body.clone();
    let mut headers_changed = false;
    let mut body_edited = false;
    if let Some(rule) = &request_rule {
        let new = NewPending {
            flow_id: id,
            phase: "request".into(),
            method: method.clone(),
            url: request_url.clone(),
            status: None,
            reason: String::new(),
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            abort_status: rule.abort_status,
            abort_body: rule.abort_body.clone(),
            headers: headers.clone(),
            body_text: body_view.text.clone(),
            body_binary: body_view.binary,
            body_size: request_body.len(),
            encoding: request_encoding.clone(),
            body_decoded: body_view.decoded,
            body_decode_error: body_view.decode_error,
            body_truncated: body_view.truncated,
            body_editable: body_view.editable,
        };
        match hold_breakpoint(inner, new).await {
            BreakpointDecision::Continue {
                headers: edited_headers,
                body: edited_body,
                ..
            } => {
                if let Some(edited_headers) = edited_headers {
                    headers_changed = edited_headers != headers;
                    headers = edited_headers;
                }
                if let Some(text) = edited_body
                    && text != body_view.text
                {
                    body_edited = true;
                    body = text.into_bytes();
                }
                if body_edited {
                    headers.retain(|(name, _)| {
                        !name.eq_ignore_ascii_case("content-encoding")
                            && !name.eq_ignore_ascii_case("transfer-encoding")
                            && !name.eq_ignore_ascii_case("content-length")
                    });
                }
                let edited = headers_changed || body_edited;
                record_breakpoint(
                    inner,
                    id,
                    "request",
                    rule,
                    if edited { "edited" } else { "continued" },
                    edited,
                    None,
                );
            }
            BreakpointDecision::Abort {
                status,
                body: abort_body,
            } => {
                let capture = prepare_request_headers(
                    headers.clone(),
                    authority,
                    request_body.len(),
                    original_chunked || original_length.is_some() || !request_body.is_empty(),
                );
                store_request(inner, id, &capture, &request_body);
                store_rewrite_trace(inner, id, &applied, &changes, 0);
                let reason = canonical_reason(status).to_owned();
                let trace = BreakpointTrace {
                    phase: "request".into(),
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    outcome: "aborted".into(),
                    edited: false,
                    abort_status: Some(status),
                };
                return deliver_debug_response(
                    write,
                    inner,
                    id,
                    "HTTP/1.1".into(),
                    status,
                    reason,
                    abort_response_headers(&abort_body),
                    abort_body,
                    false,
                    Some(trace),
                )
                .await;
            }
            BreakpointDecision::TimedOut => {
                record_breakpoint(inner, id, "request", rule, "timedOut", false, None);
            }
            BreakpointDecision::ProxyStopped => return false,
        }
    }
    let send_length = !body.is_empty()
        || original_chunked
        || original_length.is_some()
        || matches!(
            method.to_ascii_uppercase().as_str(),
            "POST" | "PUT" | "PATCH"
        );
    let capture_headers =
        prepare_request_headers(headers.clone(), authority, body.len(), send_length);
    let mut write_headers = capture_headers.clone();
    store_request(inner, id, &capture_headers, &body);
    let total_delay = RewriteSet::total_delay_ms(&rewrite_rules);
    if total_delay > 0 {
        tokio::time::sleep(Duration::from_millis(total_delay)).await;
    }
    let delayed_ms = total_delay;
    if let Some((mock_index, mock)) = RewriteSet::mock(&rewrite_rules) {
        applied[mock_index].changed = true;
        let status_before = mock.status;
        let reason_before = canonical_reason(status_before).to_owned();
        let headers_before = mock.headers.clone();
        let body_before = mock.body.clone();
        let mut state = RewriteResponseState {
            status: status_before,
            reason: reason_before.clone(),
            headers: headers_before.clone(),
            body: mock.body.into_bytes(),
            body_replaced: false,
        };
        apply_rewrite_response(
            &rewrite_rules,
            &mut applied,
            &mut state,
            &mut changes,
            status_before,
            &reason_before,
            &headers_before,
            &body_before,
            true,
        );
        record_change(
            "mock",
            "upstream",
            &format!("HTTP {} {}", state.status, state.reason),
            &mut changes,
            MAX_REWRITE_CHANGES,
        );
        store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
        let final_no_body =
            method.eq_ignore_ascii_case("HEAD") || matches!(state.status, 204 | 304);
        let body_len = state.body.len();
        let prepared = prepare_response_headers(
            state.headers,
            body_len,
            final_no_body,
            method.eq_ignore_ascii_case("HEAD"),
            None,
        );
        return deliver_debug_response(
            write,
            inner,
            id,
            "HTTP/1.1".into(),
            state.status,
            state.reason,
            prepared,
            state.body,
            final_no_body,
            None,
        )
        .await;
    }

    let Some((mut up, phases)) = ({
        match connect_upstream(host, port, target.tls, inner).await {
            Ok((up, phases)) => Some((up, phases)),
            Err((code, phases)) => {
                let _ = inner.row_mut(id, |row| row.timings = phases);
                store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
                finish(inner, id, Some(code));
                return write_simple_error(write, 502, "Bad Gateway").await;
            }
        }
    }) else {
        return false;
    };
    let expires = up.certificate_expires_at;
    let _ = inner.row_mut(id, |row| {
        row.timings = phases;
        row.certificate_expires_at = expires;
    });
    let send_start = Instant::now();
    let mut head_text = format!("{} {} HTTP/1.1\r\n", method, path);
    write_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("host"));
    let host_value = header_value(&capture_headers, "host").unwrap_or_else(|| authority.to_owned());
    head_text.push_str(&format!("Host: {host_value}\r\n"));
    for (name, value) in &write_headers {
        head_text.push_str(name);
        head_text.push_str(": ");
        head_text.push_str(value);
        head_text.push_str("\r\n");
    }
    head_text.push_str("Connection: close\r\n\r\n");
    if up
        .reader
        .get_mut()
        .write_all(head_text.as_bytes())
        .await
        .is_err()
        || (!body.is_empty() && up.reader.get_mut().write_all(&body).await.is_err())
        || up.reader.get_mut().flush().await.is_err()
    {
        let _ = inner.row_mut(id, |row| {
            row.timings.send_ms = Some(send_start.elapsed().as_millis() as u64);
        });
        store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
        finish(inner, id, Some("upstreamWriteFailed"));
        return write_simple_error(write, 502, "Bad Gateway").await;
    }
    let _ = inner.row_mut(id, |row| {
        row.timings.send_ms = Some(send_start.elapsed().as_millis() as u64);
    });

    let wait_start = Instant::now();
    let raw = match read_head_raw(&mut up.reader).await {
        Some(raw) => raw,
        None => {
            let _ = inner.row_mut(id, |row| {
                row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
            });
            store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
            finish(inner, id, Some("upstreamClosed"));
            return write_simple_error(write, 502, "Bad Gateway").await;
        }
    };
    let Ok(response) = parse_response_head(&raw) else {
        let _ = inner.row_mut(id, |row| {
            row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
        });
        store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
        finish(inner, id, Some("upstreamProtocol"));
        return write_simple_error(write, 502, "Bad Gateway").await;
    };
    let status = response.status;
    let initial_content_type = header_value(&response.headers, "content-type")
        .and_then(|value| value.split(';').next().map(|part| part.trim().to_owned()))
        .unwrap_or_default();
    let _ = inner.row_mut(id, |row| {
        row.status = Some(status);
        row.reason = response.reason.clone();
        row.response_version = response.version.clone();
        row.content_type = initial_content_type.clone();
        row.response.headers = response.headers.clone();
        row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
    });
    if status == 101 {
        let _ = write.write_all(&raw).await;
        store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
        finish(inner, id, None);
        return false;
    }
    let response_chunked =
        header_value(&response.headers, "transfer-encoding").is_some_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
        });
    let response_length: Option<u64> = header_value(&response.headers, "content-length")
        .and_then(|value| value.trim().parse().ok());
    let no_body = method.eq_ignore_ascii_case("HEAD") || matches!(status, 204 | 304);
    let until_eof = !no_body && !response_chunked && response_length.is_none();
    let response_type = initial_content_type.to_ascii_lowercase();
    let sse = response_type == "text/event-stream";
    let rewrite_response_edit = RewriteSet::has_response_edit(&rewrite_rules);
    let needs_buffer = response_rule.is_some() || rewrite_response_edit;
    let can_buffer =
        needs_buffer && !sse && !(response_length.is_some_and(|length| length > BODY_LIMIT as u64));
    if can_buffer {
        let receive_start = Instant::now();
        let wire_body = if no_body {
            Vec::new()
        } else {
            match read_body_bytes(&mut up.reader, response_chunked, response_length, until_eof)
                .await
            {
                Ok(body) => body,
                Err(code) => {
                    let _ = inner.row_mut(id, |row| {
                        row.timings.receive_ms = Some(receive_start.elapsed().as_millis() as u64);
                    });
                    store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
                    finish(inner, id, Some(code));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
            }
        };
        let _ = inner.row_mut(id, |row| {
            row.timings.receive_ms = Some(receive_start.elapsed().as_millis() as u64);
        });
        let response_encoding =
            header_value(&response.headers, "content-encoding").unwrap_or_default();
        let response_content_type =
            header_value(&response.headers, "content-type").unwrap_or_default();
        let view_before = edit_body_view(&response_encoding, &wire_body, &response_content_type);
        let headers_before = breakpoint_response_headers(&response.headers);
        let body_preview_before = if view_before.binary {
            format!("{} bytes", wire_body.len())
        } else {
            view_before.text.clone()
        };
        let mut state = RewriteResponseState {
            status,
            reason: response.reason.clone(),
            headers: headers_before.clone(),
            body: wire_body.clone(),
            body_replaced: false,
        };
        apply_rewrite_response(
            &rewrite_rules,
            &mut applied,
            &mut state,
            &mut changes,
            status,
            &response.reason,
            &headers_before,
            &body_preview_before,
            true,
        );
        if let Some(rule) = &response_rule {
            let base_status = state.status;
            let base_reason = state.reason.clone();
            let base_encoding =
                header_value(&state.headers, "content-encoding").unwrap_or_default();
            let base_content_type =
                header_value(&state.headers, "content-type").unwrap_or_default();
            let view = edit_body_view(&base_encoding, &state.body, &base_content_type);
            let edit_headers = state.headers.clone();
            let original_length_header = header_value(&state.headers, "content-length");
            let new = NewPending {
                flow_id: id,
                phase: "response".into(),
                method: method.clone(),
                url: request_url.clone(),
                status: Some(base_status),
                reason: base_reason.clone(),
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                abort_status: rule.abort_status,
                abort_body: rule.abort_body.clone(),
                headers: edit_headers.clone(),
                body_text: view.text.clone(),
                body_binary: view.binary,
                body_size: state.body.len(),
                encoding: base_encoding,
                body_decoded: view.decoded,
                body_decode_error: view.decode_error,
                body_truncated: view.truncated,
                body_editable: view.editable,
            };
            store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
            let decision = hold_breakpoint(inner, new).await;
            match decision {
                BreakpointDecision::Abort {
                    status: abort_status,
                    body: abort_body,
                } => {
                    let reason = canonical_reason(abort_status).to_owned();
                    let trace = BreakpointTrace {
                        phase: "response".into(),
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        outcome: "aborted".into(),
                        edited: false,
                        abort_status: Some(abort_status),
                    };
                    return deliver_debug_response(
                        write,
                        inner,
                        id,
                        "HTTP/1.1".into(),
                        abort_status,
                        reason,
                        abort_response_headers(&abort_body),
                        abort_body,
                        false,
                        Some(trace),
                    )
                    .await;
                }
                BreakpointDecision::ProxyStopped => return false,
                decision => {
                    let (edited_headers, edited_body, new_status, new_reason, timed_out) =
                        match decision {
                            BreakpointDecision::Continue {
                                headers,
                                body,
                                status,
                                reason,
                            } => (headers, body, status, reason, false),
                            BreakpointDecision::TimedOut => (None, None, None, None, true),
                            _ => unreachable!(),
                        };
                    let headers_changed = edited_headers
                        .as_ref()
                        .is_some_and(|headers| headers != &edit_headers);
                    let mut final_headers = edited_headers.unwrap_or(edit_headers);
                    let mut final_body = state.body.clone();
                    let mut body_edited = false;
                    if let Some(text) = edited_body
                        && text != view.text
                    {
                        body_edited = true;
                        final_body = text.into_bytes();
                    }
                    if body_edited || state.body_replaced {
                        final_headers.retain(|(name, _)| {
                            !name.eq_ignore_ascii_case("content-encoding")
                                && !name.eq_ignore_ascii_case("transfer-encoding")
                                && !name.eq_ignore_ascii_case("content-length")
                        });
                    } else {
                        final_headers.retain(|(name, _)| {
                            !name.eq_ignore_ascii_case("transfer-encoding")
                                && !name.eq_ignore_ascii_case("content-length")
                        });
                    }
                    let final_status = new_status.unwrap_or(base_status);
                    let status_changed = final_status != base_status;
                    let final_reason = match new_reason {
                        Some(reason) if !reason.trim().is_empty() => reason.trim().to_owned(),
                        _ if status_changed => canonical_reason(final_status).to_owned(),
                        _ => base_reason.clone(),
                    };
                    let edited = !timed_out && (headers_changed || body_edited || status_changed);
                    let outcome = if timed_out {
                        "timedOut"
                    } else if edited {
                        "edited"
                    } else {
                        "continued"
                    };
                    record_breakpoint(inner, id, "response", rule, outcome, edited, None);
                    let final_no_body =
                        method.eq_ignore_ascii_case("HEAD") || matches!(final_status, 204 | 304);
                    let length_header =
                        header_value(&final_headers, "content-length").or(original_length_header);
                    let prepared = prepare_response_headers(
                        final_headers,
                        final_body.len(),
                        final_no_body,
                        method.eq_ignore_ascii_case("HEAD"),
                        length_header,
                    );
                    return deliver_debug_response(
                        write,
                        inner,
                        id,
                        response.version.clone(),
                        final_status,
                        final_reason,
                        prepared,
                        final_body,
                        final_no_body,
                        None,
                    )
                    .await;
                }
            }
        }
        store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
        let final_no_body =
            method.eq_ignore_ascii_case("HEAD") || matches!(state.status, 204 | 304);
        let body_len = state.body.len();
        let prepared = prepare_response_headers(
            state.headers,
            body_len,
            final_no_body,
            method.eq_ignore_ascii_case("HEAD"),
            None,
        );
        return deliver_debug_response(
            write,
            inner,
            id,
            response.version.clone(),
            state.status,
            state.reason,
            prepared,
            state.body,
            final_no_body,
            None,
        )
        .await;
    }

    let receive_start = Instant::now();
    let headers_before = breakpoint_response_headers(&response.headers);
    let mut state = RewriteResponseState {
        status,
        reason: response.reason.clone(),
        headers: headers_before.clone(),
        body: Vec::new(),
        body_replaced: false,
    };
    if rewrite_response_edit {
        apply_rewrite_response(
            &rewrite_rules,
            &mut applied,
            &mut state,
            &mut changes,
            status,
            &response.reason,
            &headers_before,
            "",
            false,
        );
    }
    store_rewrite_trace(inner, id, &applied, &changes, delayed_ms);
    let final_no_body = method.eq_ignore_ascii_case("HEAD") || matches!(state.status, 204 | 304);
    let mut stream_headers = state.headers.clone();
    stream_headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("content-length")
            && !name.eq_ignore_ascii_case("transfer-encoding")
    });
    if !final_no_body {
        if response_chunked {
            stream_headers.push(("Transfer-Encoding".into(), "chunked".into()));
        } else if let Some(length) = response_length {
            stream_headers.push(("Content-Length".into(), length.to_string()));
        }
    } else if method.eq_ignore_ascii_case("HEAD")
        && let Some(length) = header_value(&response.headers, "content-length")
    {
        stream_headers.push(("Content-Length".into(), length));
    }
    let content_type = header_value(&stream_headers, "content-type")
        .and_then(|value| value.split(';').next().map(|part| part.trim().to_owned()))
        .unwrap_or_default();
    let _ = inner.row_mut(id, |row| {
        row.status = Some(state.status);
        row.reason = state.reason.clone();
        row.content_type = content_type;
        row.response.headers = stream_headers.clone();
    });
    let mut downstream_headers = stream_headers;
    if write_response_head(
        write,
        &response.version,
        state.status,
        &state.reason,
        &mut downstream_headers,
        false,
    )
    .await
    .is_err()
    {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    let body_result = if final_no_body {
        Ok(())
    } else if response_chunked {
        relay_chunked_from(&mut up.reader, write, inner, id, true).await
    } else if let Some(length) = response_length {
        relay_exact_from(&mut up.reader, write, length, inner, id, true).await
    } else {
        relay_to_end(&mut up.reader, write, inner, id).await
    };
    let error = body_result.err().map(|_| "responseRelayFailed");
    let _ = inner.row_mut(id, |row| {
        row.timings.receive_ms = Some(receive_start.elapsed().as_millis() as u64);
    });
    finish(inner, id, error);
    false
}

async fn serve_request<R, W>(
    read: &mut R,
    write: &mut W,
    upstream: &mut Option<Upstream>,
    head: RequestHead,
    inner: &Arc<Inner>,
    target: &Target,
) -> bool
where
    R: AsyncBufRead + AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let local_start = Instant::now();
    let Some((request_scheme, host, port, path)) =
        target_url(&head.target, target.fixed.as_deref(), target.scheme)
    else {
        return write_simple_error(write, 400, "Bad Request").await;
    };
    let authority = header_host(
        &host,
        port,
        if request_scheme == "https" { 443 } else { 80 },
    );
    let url = format!("{request_scheme}://{authority}{path}");
    let capture = target.fixed.is_some()
        || scope::classify(&inner.scope.lock().unwrap().clone(), &host) == HostAction::Capture;
    let id = if capture {
        let id = inner.begin(&head, &url, &request_scheme, target.peer);
        if let Some(tunnel_ms) = target.tunnel_ms {
            let _ = inner.row_mut(id, |row| {
                row.timings.connect_tunnel_ms = Some(tunnel_ms);
            });
        }
        id
    } else {
        0
    };
    let client_close = has_token(&head.headers, "connection", "close")
        || (head.version == "HTTP/1.0" && !has_token(&head.headers, "connection", "keep-alive"));
    let websocket = has_token(&head.headers, "upgrade", "websocket");
    let expect = has_token(&head.headers, "expect", "100-continue");
    if expect
        && write
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .is_err()
    {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    if !websocket && capture {
        let path_only = path.split('?').next().unwrap_or("/");
        let context = MatchContext {
            host: &host,
            method: &head.method,
            path: path_only,
            headers: &head.headers,
        };
        let request_rule = inner.match_breakpoint(&context, "request");
        let response_rule = inner.match_breakpoint(&context, "response");
        let rewrite_rules = inner.match_rewrites(&context);
        if request_rule.is_some() || response_rule.is_some() || !rewrite_rules.is_empty() {
            return serve_debug_request(
                read,
                write,
                head,
                inner,
                target,
                id,
                &request_scheme,
                &host,
                port,
                &path,
                &authority,
                request_rule,
                response_rule,
                rewrite_rules,
            )
            .await;
        }
    }
    let mut outgoing = Vec::with_capacity(head.headers.len() + 2);
    for (name, value) in &head.headers {
        if name.eq_ignore_ascii_case("proxy-connection")
            || name.eq_ignore_ascii_case("proxy-authorization")
            || name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("keep-alive")
            || name.eq_ignore_ascii_case("host")
            || (expect && name.eq_ignore_ascii_case("expect"))
        {
            continue;
        }
        outgoing.push((name.clone(), value.clone()));
    }
    let chunked = header_value(&head.headers, "transfer-encoding").is_some_and(|value| {
        value
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
    });
    let length: Option<u64> =
        header_value(&head.headers, "content-length").and_then(|value| value.trim().parse().ok());
    let has_body = chunked || length.is_some_and(|n| n > 0);
    let _ = inner.row_mut(id, |row| {
        row.timings.local_ms = Some(local_start.elapsed().as_millis() as u64);
    });
    let mut reused = false;
    if websocket && !has_body {
        // Nothing to forward before the handshake: the request goes to the
        // dedicated upstream connection below.
    } else {
        let key = format!("{request_scheme}|{host}:{port}");
        if upstream.as_ref().is_some_and(|up| up.key == key) {
            reused = true;
            let expires = upstream.as_ref().and_then(|up| up.certificate_expires_at);
            let _ = inner.row_mut(id, |row| {
                row.timings.reused_connection = true;
                row.certificate_expires_at = expires;
            });
        } else {
            *upstream = None;
            match connect_upstream(&host, port, target.tls, inner).await {
                Ok((up, phases)) => {
                    let expires = up.certificate_expires_at;
                    *upstream = Some(up);
                    let _ = inner.row_mut(id, |row| {
                        apply_connection_timings(row, &phases);
                        row.certificate_expires_at = expires;
                    });
                }
                Err((code, phases)) => {
                    let _ = inner.row_mut(id, |row| apply_connection_timings(row, &phases));
                    finish(inner, id, Some(code));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
            }
        }
        let Some(up) = upstream.as_mut() else {
            finish(inner, id, Some("upstreamUnavailable"));
            return write_simple_error(write, 502, "Bad Gateway").await;
        };
        let send_start = Instant::now();
        let send_headers = write_upstream_head(
            &mut up.reader,
            &head.method,
            &path,
            &authority,
            &outgoing,
            websocket,
        )
        .await;
        if send_headers.is_err() {
            let _ = inner.row_mut(id, |row| {
                row.timings.send_ms = Some(send_start.elapsed().as_millis() as u64);
            });
            *upstream = None;
            finish(inner, id, Some("upstreamWriteFailed"));
            return write_simple_error(write, 502, "Bad Gateway").await;
        }
        let body_result = if chunked {
            relay_chunked(read, &mut up.reader, Some(inner), Some((id, false))).await
        } else if let Some(length) = length {
            relay_exact(read, &mut up.reader, length, Some(inner), Some((id, false))).await
        } else {
            Ok(())
        };
        let send_ms = send_start.elapsed().as_millis() as u64;
        let _ = inner.row_mut(id, |row| {
            row.timings.send_ms = Some(send_ms);
            if has_body {
                row.timings.request_body_done_ms = Some(send_ms);
            }
            row.request.complete = true;
            row.request.ended = true;
        });
        if let Err(error) = body_result {
            let code = relay_error_code(&error).unwrap_or("bodyRelayFailed");
            *upstream = None;
            finish(inner, id, Some(code));
            return false;
        }
    }
    let up_for_response = if websocket {
        let key = format!("{request_scheme}|{host}:{port}");
        drop(upstream.take());
        match connect_upstream(&host, port, target.tls, inner).await {
            Ok((mut up, phases)) => {
                let expires = up.certificate_expires_at;
                let _ = inner.row_mut(id, |row| {
                    apply_connection_timings(row, &phases);
                    row.certificate_expires_at = expires;
                });
                let send_start = Instant::now();
                if write_upstream_head(
                    &mut up.reader,
                    &head.method,
                    &path,
                    &authority,
                    &outgoing,
                    true,
                )
                .await
                .is_err()
                {
                    let _ = inner.row_mut(id, |row| {
                        row.timings.send_ms = Some(send_start.elapsed().as_millis() as u64);
                    });
                    finish(inner, id, Some("upstreamWriteFailed"));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
                let _ = inner.row_mut(id, |row| {
                    row.timings.send_ms = Some(send_start.elapsed().as_millis() as u64);
                });
                let _ = key;
                Some(up)
            }
            Err((code, phases)) => {
                let _ = inner.row_mut(id, |row| apply_connection_timings(row, &phases));
                finish(inner, id, Some(code));
                return write_simple_error(write, 502, "Bad Gateway").await;
            }
        }
    } else {
        upstream.take()
    };
    let Some(mut up) = up_for_response else {
        finish(inner, id, Some("upstreamUnavailable"));
        return write_simple_error(write, 502, "Bad Gateway").await;
    };
    let mut wait_start = Instant::now();
    let mut retry = reused && !has_body;
    let response = loop {
        let raw = match read_head_raw(&mut up.reader).await {
            Some(raw) => raw,
            None if retry => {
                // The origin closed an idle kept-alive connection: open a
                // fresh one and send this body-less request again.
                retry = false;
                match connect_upstream(&host, port, target.tls, inner).await {
                    Ok((fresh, phases)) => {
                        let expires = fresh.certificate_expires_at;
                        up = fresh;
                        let _ = inner.row_mut(id, |row| {
                            apply_connection_timings(row, &phases);
                            row.certificate_expires_at = expires;
                        });
                    }
                    Err((code, phases)) => {
                        let _ = inner.row_mut(id, |row| {
                            apply_connection_timings(row, &phases);
                            row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
                        });
                        finish(inner, id, Some(code));
                        return write_simple_error(write, 502, "Bad Gateway").await;
                    }
                }
                let resend_start = Instant::now();
                if write_upstream_head(
                    &mut up.reader,
                    &head.method,
                    &path,
                    &authority,
                    &outgoing,
                    false,
                )
                .await
                .is_err()
                {
                    let _ = inner.row_mut(id, |row| {
                        row.timings.send_ms = Some(resend_start.elapsed().as_millis() as u64);
                    });
                    finish(inner, id, Some("upstreamWriteFailed"));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
                let _ = inner.row_mut(id, |row| {
                    row.timings.send_ms = Some(resend_start.elapsed().as_millis() as u64);
                });
                wait_start = Instant::now();
                continue;
            }
            None => {
                let _ = inner.row_mut(id, |row| {
                    row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
                });
                finish(inner, id, Some("upstreamClosed"));
                return write_simple_error(write, 502, "Bad Gateway").await;
            }
        };
        let Ok(response) = parse_response_head(&raw) else {
            let _ = inner.row_mut(id, |row| {
                row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
            });
            finish(inner, id, Some("upstreamProtocol"));
            return write_simple_error(write, 502, "Bad Gateway").await;
        };
        if response.status == 101 {
            let receive_start = Instant::now();
            let _ = inner.row_mut(id, |row| {
                row.response_start = Some(receive_start);
                row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
            });
            if websocket {
                return relay_websocket(read, write, up, response, inner, id).await;
            }
            let _ = write.write_all(&raw).await;
            return false;
        }
        if response.status < 200 {
            if write.write_all(&raw).await.is_err() {
                finish(inner, id, Some("clientWriteFailed"));
                return false;
            }
            continue;
        }
        break response;
    };
    let status = response.status;
    let content_type = header_value(&response.headers, "content-type")
        .and_then(|value| value.split(';').next().map(|part| part.trim().to_owned()))
        .unwrap_or_default();
    let receive_start = Instant::now();
    let _ = inner.row_mut(id, |row| {
        row.status = Some(status);
        row.reason = response.reason.clone();
        row.response_version = response.version.clone();
        row.content_type = content_type.clone();
        row.response.headers = response.headers.clone();
        row.response_start = Some(receive_start);
        row.timings.wait_ms = Some(wait_start.elapsed().as_millis() as u64);
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
        if content_type.eq_ignore_ascii_case("text/event-stream") {
            row.sse = Some(sse::SseStream::new());
        }
    });
    let response_chunked =
        header_value(&response.headers, "transfer-encoding").is_some_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
        });
    let response_length: Option<u64> = header_value(&response.headers, "content-length")
        .and_then(|value| value.trim().parse().ok());
    let no_body = head.method == "HEAD" || matches!(status, 204 | 304);
    let until_eof = !no_body && !response_chunked && response_length.is_none();
    let server_close = has_token(&response.headers, "connection", "close")
        || (response.version == "HTTP/1.0"
            && !has_token(&response.headers, "connection", "keep-alive"))
        || until_eof;
    let keep = !client_close && !server_close;
    let mut downstream_headers = response.headers.clone();
    let write_start = Instant::now();
    let written = write_response_head(
        write,
        &response.version,
        status,
        &response.reason,
        &mut downstream_headers,
        keep,
    )
    .await;
    if written.is_err() {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    let first_write_ms = write_start.elapsed().as_millis() as u64;
    let flush_start = Instant::now();
    if write.flush().await.is_err() {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    let flush_ms = flush_start.elapsed().as_millis() as u64;
    let _ = inner.row_mut(id, |row| {
        row.timings.first_write_ms = Some(first_write_ms);
        row.timings.flush_ms = Some(flush_ms);
    });
    let body_result = if no_body {
        Ok(())
    } else if response_chunked {
        relay_chunked_from(&mut up.reader, write, inner, id, true).await
    } else if let Some(length) = response_length {
        relay_exact_from(&mut up.reader, write, length, inner, id, true).await
    } else {
        relay_to_end(&mut up.reader, write, inner, id).await
    };
    let error = body_result
        .err()
        .map(|error| relay_error_code(&error).unwrap_or("responseRelayFailed"));
    let _ = inner.row_mut(id, |row| {
        row.timings.receive_ms = Some(receive_start.elapsed().as_millis() as u64);
    });
    finish(inner, id, error);
    if keep && error.is_none() {
        *upstream = Some(up);
        true
    } else {
        false
    }
}

async fn write_simple_error<W: AsyncWrite + Unpin>(
    write: &mut W,
    status: u16,
    reason: &str,
) -> bool {
    let response =
        format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    let _ = write.write_all(response.as_bytes()).await;
    false
}

async fn write_upstream_head<W: AsyncWrite + Unpin>(
    write: &mut W,
    method: &str,
    path: &str,
    authority: &str,
    headers: &[(String, String)],
    websocket: bool,
) -> io::Result<()> {
    let mut out = format!("{method} {path} HTTP/1.1\r\n");
    out.push_str(&format!("Host: {authority}\r\n"));
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host") {
            continue;
        }
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    if websocket {
        out.push_str("Connection: Upgrade\r\n");
    } else if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("connection"))
    {
        out.push_str("Connection: keep-alive\r\n");
    }
    out.push_str("\r\n");
    write.write_all(out.as_bytes()).await
}

async fn write_response_head<W: AsyncWrite + Unpin>(
    write: &mut W,
    version: &str,
    status: u16,
    reason: &str,
    headers: &mut Vec<(String, String)>,
    keep: bool,
) -> io::Result<()> {
    headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("connection")
            && !name.eq_ignore_ascii_case("keep-alive")
            && !name.eq_ignore_ascii_case("proxy-connection")
    });
    let line_version = if version == "HTTP/1.0" {
        "HTTP/1.0"
    } else {
        "HTTP/1.1"
    };
    let connection = if keep { "keep-alive" } else { "close" };
    headers.push(("Connection".into(), connection.into()));
    let mut out = format!("{line_version} {status} {reason}\r\n");
    for (name, value) in headers.iter() {
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    write.write_all(out.as_bytes()).await
}

#[allow(clippy::result_large_err)]
async fn connect_upstream(
    host: &str,
    port: u16,
    tls: bool,
    inner: &Arc<Inner>,
) -> Result<(Upstream, Timings), (&'static str, Timings)> {
    let key = format!("{}|{host}:{port}", if tls { "https" } else { "http" });
    let mut timings = Timings::default();
    let deadline = Instant::now();
    let lookup_start = Instant::now();
    let resolved =
        match tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((host, port))).await {
            Ok(Ok(addrs)) => {
                timings.dns_ms = Some(lookup_start.elapsed().as_millis() as u64);
                addrs.collect::<Vec<_>>()
            }
            Ok(Err(_)) => {
                timings.dns_ms = Some(lookup_start.elapsed().as_millis() as u64);
                return Err(("upstreamUnavailable", timings));
            }
            Err(_) => {
                timings.dns_ms = Some(lookup_start.elapsed().as_millis() as u64);
                return Err(("upstreamTimeout", timings));
            }
        };
    if resolved.is_empty() {
        return Err(("upstreamUnavailable", timings));
    }
    let tcp_start = Instant::now();
    let mut connected = None;
    let mut timed_out = false;
    for address in resolved {
        let left = CONNECT_TIMEOUT.saturating_sub(deadline.elapsed());
        if left == Duration::ZERO {
            timed_out = true;
            break;
        }
        match tokio::time::timeout(left, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                connected = Some(stream);
                break;
            }
            Ok(Err(_)) => {}
            Err(_) => {
                timed_out = true;
                break;
            }
        }
    }
    let stream = match connected {
        Some(stream) => stream,
        None => {
            timings.tcp_ms = Some(tcp_start.elapsed().as_millis() as u64);
            return Err((
                if timed_out {
                    "upstreamTimeout"
                } else {
                    "upstreamUnavailable"
                },
                timings,
            ));
        }
    };
    timings.tcp_ms = Some(tcp_start.elapsed().as_millis() as u64);
    let _ = stream.set_nodelay(true);
    let mut certificate_expires_at = None;
    let stream: AsyncStream = if tls {
        let config = inner
            .client
            .as_ref()
            .ok_or_else(|| ("rootsUnavailable", timings.clone()))?
            .clone();
        let connector = TlsConnector::from(config);
        let name =
            ServerName::try_from(host.to_owned()).map_err(|_| ("upstreamName", timings.clone()))?;
        let tls_start = Instant::now();
        let tls_stream =
            match tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, stream)).await {
                Ok(Ok(tls_stream)) => tls_stream,
                Ok(Err(_)) => {
                    timings.tls_ms = Some(tls_start.elapsed().as_millis() as u64);
                    return Err(("upstreamTls", timings));
                }
                Err(_) => {
                    timings.tls_ms = Some(tls_start.elapsed().as_millis() as u64);
                    return Err(("upstreamTimeout", timings));
                }
            };
        timings.tls_ms = Some(tls_start.elapsed().as_millis() as u64);
        certificate_expires_at = tls_stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certificates| certificates.first())
            .and_then(|certificate| certificate_not_after(certificate.as_ref()));
        Box::new(tls_stream)
    } else {
        Box::new(stream)
    };
    Ok((
        Upstream {
            key,
            reader: BufReader::new(stream),
            certificate_expires_at,
        },
        timings,
    ))
}

fn apply_connection_timings(row: &mut Exchange, phases: &Timings) {
    row.timings.dns_ms = phases.dns_ms;
    row.timings.tcp_ms = phases.tcp_ms;
    row.timings.tls_ms = phases.tls_ms;
}

#[derive(Debug)]
struct RelayCode(&'static str);

impl std::fmt::Display for RelayCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for RelayCode {}

fn relay_io_error(code: &'static str) -> io::Error {
    io::Error::other(RelayCode(code))
}

fn relay_error_code(error: &io::Error) -> Option<&'static str> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<RelayCode>())
        .map(|code| code.0)
}

fn record_response_chunk(row: &mut Exchange, data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let elapsed = row
        .response_start
        .map(|start| Instant::now().duration_since(start).as_millis() as u64);
    if row.timings.first_body_ms.is_none() {
        row.timings.first_body_ms = elapsed;
    }
    if row
        .content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("text/event-stream")
    {
        let text = String::from_utf8_lossy(data);
        for line in text.lines() {
            if line.starts_with("data:") && row.timings.sse_first_event_ms.is_none() {
                row.timings.sse_first_event_ms = elapsed;
            } else if line.starts_with(':') {
                row.timings.sse_last_comment_ms = elapsed;
            }
        }
    }
}

async fn relay_exact<R, W>(
    read: &mut R,
    write: &mut W,
    length: u64,
    inner: Option<&Arc<Inner>>,
    target: Option<(u64, bool)>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let response_side = target.map(|(_, response)| response).unwrap_or(false);
    let read_code = if response_side {
        "upstreamReadFailed"
    } else {
        "clientCancelled"
    };
    let write_code = if response_side {
        "clientWriteFailed"
    } else {
        "upstreamWriteFailed"
    };
    let mut buf = vec![0u8; CHUNK];
    let mut remaining = length;
    while remaining > 0 {
        let want = remaining.min(CHUNK as u64) as usize;
        let n = read
            .read(&mut buf[..want])
            .await
            .map_err(|_| relay_io_error(read_code))?;
        if n == 0 {
            return Err(relay_io_error(read_code));
        }
        write
            .write_all(&buf[..n])
            .await
            .map_err(|_| relay_io_error(write_code))?;
        if let (Some(inner), Some((id, response))) = (inner, target) {
            let _ = inner.row_mut(id, |row| {
                if response {
                    row.append_response(&buf[..n]);
                    record_response_chunk(row, &buf[..n]);
                } else {
                    row.request.append(&buf[..n]);
                }
            });
        }
        remaining -= n as u64;
    }
    Ok(())
}

async fn relay_exact_from<R, W>(
    read: &mut R,
    write: &mut W,
    length: u64,
    inner: &Arc<Inner>,
    id: u64,
    response: bool,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    relay_exact(read, write, length, Some(inner), Some((id, response))).await
}

async fn relay_chunked<R, W>(
    read: &mut R,
    write: &mut W,
    inner: Option<&Arc<Inner>>,
    target: Option<(u64, bool)>,
) -> io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let response_side = target.map(|(_, response)| response).unwrap_or(false);
    let read_code = if response_side {
        "upstreamReadFailed"
    } else {
        "clientCancelled"
    };
    let write_code = if response_side {
        "clientWriteFailed"
    } else {
        "upstreamWriteFailed"
    };
    let mut line = Vec::new();
    loop {
        let n = read_line_limited(read, &mut line, HEAD_LIMIT)
            .await
            .map_err(|_| relay_io_error(read_code))?;
        if n == 0 {
            return Err(relay_io_error(read_code));
        }
        write
            .write_all(&line)
            .await
            .map_err(|_| relay_io_error(write_code))?;
        let size = parse_chunk_size(&line).map_err(|_| relay_io_error(read_code))?;
        if size == 0 {
            let mut trailer = 0usize;
            loop {
                let Some(remaining) = HEAD_LIMIT.checked_sub(trailer) else {
                    return Err(relay_io_error(read_code));
                };
                let n = read_line_limited(read, &mut line, remaining)
                    .await
                    .map_err(|_| relay_io_error(read_code))?;
                if n == 0 {
                    break;
                }
                trailer += n;
                write
                    .write_all(&line)
                    .await
                    .map_err(|_| relay_io_error(write_code))?;
                if line.ends_with(b"\r\n") && line.len() <= 2
                    || line.ends_with(b"\n") && line.len() <= 1
                {
                    break;
                }
            }
            return Ok(());
        }
        relay_exact(read, write, size as u64, inner, target).await?;
        let mut ending = [0u8; 2];
        read.read_exact(&mut ending)
            .await
            .map_err(|_| relay_io_error(read_code))?;
        write
            .write_all(&ending)
            .await
            .map_err(|_| relay_io_error(write_code))?;
    }
}

async fn relay_chunked_from<R, W>(
    read: &mut R,
    write: &mut W,
    inner: &Arc<Inner>,
    id: u64,
    response: bool,
) -> io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    relay_chunked(read, write, Some(inner), Some((id, response))).await
}

async fn relay_to_end<R, W>(
    read: &mut R,
    write: &mut W,
    inner: &Arc<Inner>,
    id: u64,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = read
            .read(&mut buf)
            .await
            .map_err(|_| relay_io_error("upstreamReadFailed"))?;
        if n == 0 {
            break;
        }
        write
            .write_all(&buf[..n])
            .await
            .map_err(|_| relay_io_error("clientWriteFailed"))?;
        let _ = inner.row_mut(id, |row| {
            row.append_response(&buf[..n]);
            record_response_chunk(row, &buf[..n]);
        });
    }
    Ok(())
}

fn parse_chunk_size(line: &[u8]) -> io::Result<usize> {
    let text = std::str::from_utf8(line)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chunk size"))?
        .trim();
    let hex = text.split(';').next().unwrap_or("").trim();
    usize::from_str_radix(hex, 16)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chunk size"))
}

fn finish(inner: &Inner, id: u64, error: Option<&str>) {
    let reason = sse::end_reason(error);
    let now = now_ms();
    let _ = inner.row_mut(id, |row| {
        row.request.ended = true;
        row.response.ended = true;
        row.request.complete = true;
        row.response.complete = true;
        row.finished = true;
        if let Some(error) = error {
            row.error.get_or_insert_with(|| error.to_owned());
        }
        if row.websocket && row.timings.websocket_closed_at.is_none() {
            row.timings.websocket_closed_at = Some(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            );
        }
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
        if let Some(sse) = row.sse.as_mut() {
            sse.finish(now, reason);
        }
    });
}

async fn relay_websocket<R, W>(
    read: &mut R,
    write: &mut W,
    up: Upstream,
    response: ResponseHead,
    inner: &Arc<Inner>,
    id: u64,
) -> bool
where
    R: AsyncBufRead + AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let _ = inner.row_mut(id, |row| {
        row.websocket = true;
        row.status = Some(101);
        row.reason = response.reason.clone();
        row.response_version = response.version.clone();
        row.request.complete = true;
        row.request.ended = true;
        row.response.complete = true;
        row.response.ended = true;
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
        row.response.headers = response.headers.clone();
    });
    let mut out = format!("HTTP/1.1 101 {}\r\n", response.reason);
    for (name, value) in &response.headers {
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    if write.write_all(out.as_bytes()).await.is_err() {
        finish(inner, id, Some("clientWriteFailed"));
        return false;
    }
    let (up_read, mut up_write) = tokio::io::split(up.reader);
    let mut up_read = BufReader::new(up_read);
    let sent = relay_ws(read, &mut up_write, inner, id, "sent");
    let received = relay_ws(&mut up_read, write, inner, id, "received");
    let (sent, received) = tokio::join!(sent, received);
    let error = match (sent, received) {
        (Err(error), _) | (_, Err(error)) => Some(error),
        _ => None,
    };
    finish(inner, id, error);
    false
}

async fn relay_ws<R, W>(
    read: &mut R,
    write: &mut W,
    inner: &Arc<Inner>,
    id: u64,
    direction: &'static str,
) -> Result<(), &'static str>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut parser = WsParser::new(direction);
    let (read_code, write_code) = if direction == "sent" {
        ("clientCancelled", "upstreamWriteFailed")
    } else {
        ("upstreamReadFailed", "clientWriteFailed")
    };
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = read.read(&mut buf).await.map_err(|_| read_code)?;
        if n == 0 {
            return Ok(());
        }
        write.write_all(&buf[..n]).await.map_err(|_| write_code)?;
        parser.feed(&buf[..n], |frame| {
            let _ = inner.row_mut(id, |row| row.frames.push(frame));
        });
    }
}

/// The largest slice of incoming data the WebSocket parser buffers at once.
/// Frames and fragmented messages larger than the preview are streamed and
/// only their bounded preview is kept in memory.
const WS_BUFFER_LIMIT: usize = 64 * 1024;

struct WsHeader {
    fin: bool,
    opcode: u8,
    masked: Option<[u8; 4]>,
    length: u64,
}

struct WsPending {
    header: WsHeader,
    consumed: u64,
    preview: Vec<u8>,
}

struct WsParser {
    direction: &'static str,
    buffer: Vec<u8>,
    pending: Option<WsPending>,
    fragmented: Option<(String, Vec<u8>, u64)>,
}

impl WsParser {
    fn new(direction: &'static str) -> Self {
        Self {
            direction,
            buffer: Vec::new(),
            pending: None,
            fragmented: None,
        }
    }
    fn feed(&mut self, data: &[u8], mut emit: impl FnMut(Frame)) {
        let mut rest = data;
        while !rest.is_empty() {
            let room = WS_BUFFER_LIMIT.saturating_sub(self.buffer.len());
            let take = rest.len().min(room);
            self.buffer.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            self.drain(&mut emit);
            if take == 0 && self.buffer.len() >= WS_BUFFER_LIMIT && self.pending.is_none() {
                break;
            }
        }
    }
    fn parse_header(&mut self) -> bool {
        let buffer = &self.buffer;
        if buffer.len() < 2 {
            return false;
        }
        let first = buffer[0];
        let second = buffer[1];
        let fin = first & 0x80 != 0;
        let opcode = first & 0x0f;
        let masked = second & 0x80 != 0;
        let mut length = (second & 0x7f) as u64;
        let mut offset = 2usize;
        if length == 126 {
            if buffer.len() < 4 {
                return false;
            }
            length = u16::from_be_bytes([buffer[2], buffer[3]]) as u64;
            offset = 4;
        } else if length == 127 {
            if buffer.len() < 10 {
                return false;
            }
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&buffer[2..10]);
            length = u64::from_be_bytes(bytes);
            offset = 10;
        }
        let masked = if masked {
            let Some(end) = offset.checked_add(4) else {
                return false;
            };
            if buffer.len() < end {
                return false;
            }
            let mask = [
                buffer[offset],
                buffer[offset + 1],
                buffer[offset + 2],
                buffer[offset + 3],
            ];
            offset = end;
            Some(mask)
        } else {
            None
        };
        if buffer.len() < offset {
            return false;
        }
        self.buffer.drain(..offset);
        self.pending = Some(WsPending {
            header: WsHeader {
                fin,
                opcode,
                masked,
                length,
            },
            consumed: 0,
            preview: Vec::new(),
        });
        true
    }
    fn drain(&mut self, emit: &mut impl FnMut(Frame)) {
        loop {
            if self.pending.is_none() && !self.parse_header() {
                break;
            }
            let Some(mut pending) = self.pending.take() else {
                break;
            };
            let remaining = pending.header.length.saturating_sub(pending.consumed);
            if remaining == 0 {
                self.finish_frame(pending, emit);
                continue;
            }
            if self.buffer.is_empty() {
                self.pending = Some(pending);
                break;
            }
            let take = (self.buffer.len() as u64).min(remaining) as usize;
            let room = FRAME_LIMIT.saturating_sub(pending.preview.len());
            let copy = take.min(room);
            if copy > 0 {
                for index in 0..copy {
                    let mut byte = self.buffer[index];
                    if let Some(mask) = pending.header.masked {
                        byte ^= mask[((pending.consumed + index as u64) % 4) as usize];
                    }
                    pending.preview.push(byte);
                }
            }
            pending.consumed += take as u64;
            self.buffer.drain(..take);
            if pending.consumed == pending.header.length {
                self.finish_frame(pending, emit);
            } else {
                self.pending = Some(pending);
                if self.buffer.is_empty() {
                    break;
                }
            }
        }
    }
    fn finish_frame(&mut self, pending: WsPending, emit: &mut impl FnMut(Frame)) {
        let header = pending.header;
        let length = header.length;
        let preview = pending.preview;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let size = usize::try_from(length).unwrap_or(usize::MAX);
        if header.opcode == 0x0 {
            let Some((frag_kind, mut frag_data, total_size)) = self.fragmented.take() else {
                return;
            };
            let room = FRAME_LIMIT.saturating_sub(frag_data.len());
            if room > 0 {
                let take = preview.len().min(room);
                frag_data.extend_from_slice(&preview[..take]);
            }
            let total = total_size.saturating_add(length);
            let truncated = total > FRAME_LIMIT as u64;
            let total_size = usize::try_from(total).unwrap_or(usize::MAX);
            let frame = if frag_kind == "TEXT" {
                Frame::text(
                    time,
                    self.direction,
                    &frag_kind,
                    String::from_utf8_lossy(&frag_data).into_owned(),
                    total_size,
                    truncated,
                )
            } else {
                Frame::binary(
                    time,
                    self.direction,
                    &frag_kind,
                    frag_data.clone(),
                    total_size,
                    truncated,
                )
            };
            if !header.fin {
                self.fragmented = Some((frag_kind, frag_data, total));
            }
            emit(frame);
            return;
        }
        if header.opcode == 0x1 || header.opcode == 0x2 {
            let kind = if header.opcode == 0x1 {
                "TEXT"
            } else {
                "BINARY"
            };
            if !header.fin {
                self.fragmented = Some((kind.to_owned(), preview, length));
                return;
            }
            let truncated = length > FRAME_LIMIT as u64;
            let frame = if header.opcode == 0x1 {
                Frame::text(
                    time,
                    self.direction,
                    kind,
                    String::from_utf8_lossy(&preview).into_owned(),
                    size,
                    truncated,
                )
            } else {
                Frame::binary(time, self.direction, kind, preview, size, truncated)
            };
            emit(frame);
            return;
        }
        let kind = match header.opcode {
            0x8 => "CLOSE",
            0x9 => "PING",
            0xa => "PONG",
            _ => return,
        };
        let text = match kind {
            "CLOSE" => {
                if preview.len() >= 2 {
                    let code = u16::from_be_bytes([preview[0], preview[1]]);
                    let reason = String::from_utf8_lossy(&preview[2..]).into_owned();
                    format!("{code} {reason}").trim().to_owned()
                } else {
                    String::new()
                }
            }
            "PING" | "PONG" => String::new(),
            _ => String::new(),
        };
        emit(Frame::text(time, self.direction, kind, text, size, false));
    }
}

fn is_binary(content_type: &str) -> bool {
    let content_type = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    content_type.starts_with("image/")
        || content_type.starts_with("audio/")
        || content_type.starts_with("video/")
        || content_type.starts_with("font/")
        || matches!(
            content_type.as_str(),
            "application/octet-stream"
                | "application/pdf"
                | "application/zip"
                | "application/gzip"
                | "application/x-gzip"
                | "application/x-tar"
                | "application/x-bzip2"
                | "application/x-xz"
                | "application/x-lzma"
                | "application/zstd"
                | "application/x-zstd"
                | "application/x-7z-compressed"
                | "application/x-rar-compressed"
                | "application/vnd.rar"
                | "application/x-compress"
                | "application/vnd.ms-cab-compressed"
                | "application/wasm"
                | "application/x-protobuf"
        )
}

struct BodyPreview {
    text: String,
    binary: bool,
    decoded: bool,
    decode_error: bool,
}

fn encodings_of(encoding: &str) -> Vec<String> {
    encoding
        .split(',')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty() && part != "identity")
        .collect()
}

fn preview(encoding: &str, bytes: &[u8], content_type: &str) -> BodyPreview {
    let declared_binary = is_binary(content_type);
    let encodings = encodings_of(encoding);
    if bytes.is_empty() {
        return BodyPreview {
            text: String::new(),
            binary: declared_binary,
            decoded: false,
            decode_error: false,
        };
    }
    if declared_binary {
        return BodyPreview {
            text: String::new(),
            binary: true,
            decoded: false,
            decode_error: false,
        };
    }
    if encodings.is_empty() {
        if looks_binary(bytes) {
            return BodyPreview {
                text: String::new(),
                binary: true,
                decoded: false,
                decode_error: false,
            };
        }
        return BodyPreview {
            text: String::from_utf8_lossy(bytes).into_owned(),
            binary: false,
            decoded: false,
            decode_error: false,
        };
    }
    match decode_chain(&encodings, bytes, PREVIEW_LIMIT) {
        Ok((decoded, _)) => {
            if looks_binary(&decoded) {
                BodyPreview {
                    text: String::new(),
                    binary: true,
                    decoded: true,
                    decode_error: false,
                }
            } else {
                BodyPreview {
                    text: String::from_utf8_lossy(&decoded).into_owned(),
                    binary: false,
                    decoded: true,
                    decode_error: false,
                }
            }
        }
        Err(()) => BodyPreview {
            text: String::new(),
            binary: false,
            decoded: false,
            decode_error: true,
        },
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0)
        || sample.starts_with(&[0x1f, 0x8b])
        || sample.starts_with(b"PK\x03\x04")
        || sample.starts_with(b"PK\x05\x06")
        || sample.starts_with(b"%PDF-")
        || sample.starts_with(&[0x89, b'P', b'N', b'G'])
        || sample.starts_with(b"7z\xbc\xaf'\x1c")
        || sample.starts_with(b"Rar!")
        || sample.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0])
    {
        return true;
    }
    let control = sample
        .iter()
        .filter(|&&byte| byte < 0x09 || (0x0d < byte && byte < 0x20) || byte == 0x7f)
        .count();
    control * 20 > sample.len()
}

fn decode_chain(encodings: &[String], bytes: &[u8], limit: usize) -> Result<(Vec<u8>, bool), ()> {
    let mut current = bytes.to_vec();
    let mut truncated = false;
    for encoding in encodings.iter().rev() {
        let (decoded, cut) = match encoding.as_str() {
            "gzip" | "x-gzip" => {
                read_limited(flate2::read::MultiGzDecoder::new(current.as_slice()), limit)
                    .map_err(|_| ())?
            }
            "deflate" => {
                let first = read_limited(flate2::read::ZlibDecoder::new(current.as_slice()), limit);
                match first {
                    Ok((data, cut)) if !data.is_empty() || current.is_empty() => (data, cut),
                    _ => read_limited(flate2::read::DeflateDecoder::new(current.as_slice()), limit)
                        .map_err(|_| ())?,
                }
            }
            "br" => read_limited(brotli::Decompressor::new(current.as_slice(), 8192), limit)
                .map_err(|_| ())?,
            _ => return Err(()),
        };
        current = decoded;
        truncated |= cut;
    }
    Ok((current, truncated))
}

fn read_limited(mut reader: impl Read, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    while out.len() < limit {
        let want = chunk.len().min(limit - out.len());
        match reader.read(&mut chunk[..want]) {
            Ok(0) => return Ok((out, false)),
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(error) => return Err(error),
        }
    }
    let mut extra = [0u8; 1];
    match reader.read(&mut extra) {
        Ok(0) => Ok((out, false)),
        Ok(_) => Ok((out, true)),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_text_reads_numbers_and_addresses_in_range() {
        assert_eq!(parse_port("8080"), Some(8080));
        assert_eq!(parse_port(" 4663 "), Some(4663));
        assert_eq!(parse_port("1"), Some(1));
        assert_eq!(parse_port("65535"), Some(65535));
        assert_eq!(parse_port("127.0.0.1:8080"), Some(8080));
        assert_eq!(parse_port(" 127.0.0.1:8080 "), Some(8080));
        assert_eq!(parse_port("[::1]:8080"), Some(8080));
        assert_eq!(parse_port("[::1]:65535"), Some(65535));
        for bad in [
            "",
            "0",
            "65536",
            "-1",
            "-8080",
            "abc",
            "8080abc",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "127.0.0.1:",
            ":8080",
            "[::1]",
            "::1",
            "127.0.0.1:abc",
            "127.0.0.1:-1",
            "999999999999999999999999",
        ] {
            assert_eq!(parse_port(bad), None, "{bad}");
        }
    }

    #[test]
    fn saved_ports_read_numbers_and_strings_only() {
        let port = |value: serde_json::Value| port_from_value(&value);
        assert_eq!(port(json!(8080)), Some(8080));
        assert_eq!(port(json!(4663)), Some(4663));
        assert_eq!(port(json!(65535)), Some(65535));
        assert_eq!(port(json!("8080")), Some(8080));
        assert_eq!(port(json!(" 4663 ")), Some(4663));
        assert_eq!(port(json!("127.0.0.1:8080")), Some(8080));
        assert_eq!(port(json!("[::1]:8080")), Some(8080));
        for bad in [
            json!(0),
            json!(65536),
            json!(-1),
            json!(-8080),
            json!(8080.0),
            json!("0"),
            json!("65536"),
            json!("-1"),
            json!(""),
            json!("not a port"),
            json!(null),
            json!(true),
            json!([]),
            json!({}),
        ] {
            assert_eq!(port(bad.clone()), None, "{bad}");
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("goodgood-traffic-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ca_is_created_once_and_reused() {
        let dir = temp_dir("ca");
        let first = Traffic::new(&dir);
        let der = first.certificate_der().expect("certificate");
        assert!(first.inner.ca_path.exists());
        assert!(der.len() > 100);
        let second = Traffic::new(&dir);
        assert_eq!(second.certificate_der().unwrap(), der);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn payload_preview_decodes_compression_and_marks_binary() {
        use std::io::Write as _;
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(b"{\"message\":\"hello\"}").unwrap();
        let compressed = gzip.finish().unwrap();
        let decoded = preview("gzip", &compressed, "application/json");
        assert_eq!(decoded.text, "{\"message\":\"hello\"}");
        assert!(decoded.decoded);
        assert!(!decoded.decode_error);
        assert!(!decoded.binary);
        assert_eq!(
            preview("gzip, identity", &compressed, "text/plain").text,
            "{\"message\":\"hello\"}"
        );

        let mut twice = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        twice.write_all(&compressed).unwrap();
        let double = twice.finish().unwrap();
        assert_eq!(
            preview("gzip, gzip", &double, "text/plain").text,
            "{\"message\":\"hello\"}"
        );

        let plain = preview("", b"plain", "text/plain");
        assert_eq!(plain.text, "plain");
        assert!(!plain.decoded);
        let png = preview("", b"pngdata", "image/png");
        assert!(png.binary);
        assert!(png.text.is_empty());
        assert!(preview("", &compressed, "text/plain").binary);
        let archive = preview("", b"\x1f\x8b\x08\x00", "application/gzip");
        assert!(archive.binary);
        assert!(archive.text.is_empty());
        let failed = preview("gzip", b"not compressed", "text/html");
        assert!(failed.decode_error);
        assert!(failed.text.is_empty());
        assert!(!failed.binary);
        let sniffed = preview("", b"hello\0world", "text/plain");
        assert!(sniffed.binary);
    }

    #[test]
    fn download_body_decodes_and_suggests_a_filename() {
        use std::io::Write as _;
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(b"file contents").unwrap();
        let compressed = gzip.finish().unwrap();
        let mut payload = Payload {
            headers: vec![
                ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                ("Content-Encoding".into(), "gzip".into()),
            ],
            bytes: compressed,
            size: 0,
            complete: true,
            ended: true,
        };
        payload.size = payload.bytes.len();
        let name = download_filename(
            "https://example.test/files/a%20b?download=1",
            &payload,
            "text/plain",
            "response",
        );
        assert_eq!(name, "a b.txt");
        let (bytes, truncated) =
            decode_chain(&encodings_of("gzip"), &payload.bytes, DOWNLOAD_LIMIT).unwrap();
        assert!(!truncated);
        assert_eq!(bytes, b"file contents");

        let disposition = Payload {
            headers: vec![(
                "Content-Disposition".into(),
                "attachment; filename*=UTF-8''report%20final.pdf".into(),
            )],
            ..Payload::default()
        };
        assert_eq!(
            download_filename(
                "https://example.test/",
                &disposition,
                "application/pdf",
                "response"
            ),
            "report final.pdf"
        );
        let plain = Payload {
            headers: vec![(
                "Content-Disposition".into(),
                "attachment; filename=\"../evil?.zip\"".into(),
            )],
            ..Payload::default()
        };
        assert_eq!(
            download_filename(
                "https://example.test/",
                &plain,
                "application/zip",
                "response"
            ),
            "evil.zip"
        );
    }

    #[test]
    fn websocket_parser_reads_masked_text_and_continuation() {
        let mut parser = WsParser::new("sent");
        let mut frames = Vec::new();
        let masked = vec![
            0x81,
            0x85,
            0x01,
            0x02,
            0x03,
            0x04,
            b'h' ^ 1,
            b'e' ^ 2,
            b'l' ^ 3,
            b'l' ^ 4,
            b'o' ^ 1,
        ];
        parser.feed(&masked, |frame| frames.push(frame));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].kind, "TEXT");
        assert_eq!(frames[0].text, "hello");

        let mut continuation = vec![0x01, 0x03, b'a', b'b', b'c'];
        continuation.extend_from_slice(&[0x80, 0x02, b'd', b'e']);
        let mut frames = Vec::new();
        parser.feed(&continuation, |frame| frames.push(frame));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].kind, "TEXT");
        assert_eq!(frames[0].text, "abcde");
    }

    fn unmasked_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![(u8::from(fin) << 7) | opcode];
        let length = payload.len() as u64;
        if length < 126 {
            frame.push(length as u8);
        } else if length <= u16::MAX as u64 {
            frame.push(126);
            frame.extend_from_slice(&(length as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&length.to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn websocket_parser_streams_large_frames_with_a_bounded_buffer_and_preview() {
        let mut parser = WsParser::new("received");
        let payload = vec![b'a'; FRAME_LIMIT * 3 + 17];
        let frame = unmasked_frame(true, 0x1, &payload);
        let mut frames = Vec::new();
        for chunk in frame.chunks(4_096) {
            parser.feed(chunk, |frame| frames.push(frame));
            assert!(parser.buffer.len() <= WS_BUFFER_LIMIT);
        }
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].kind, "TEXT");
        assert_eq!(frames[0].size, payload.len());
        assert!(frames[0].truncated);
        assert_eq!(frames[0].text.len(), FRAME_LIMIT);
    }

    #[test]
    fn websocket_parser_caps_fragmented_preview_across_continuations() {
        let mut parser = WsParser::new("received");
        let first = vec![b'a'; FRAME_LIMIT + 10];
        let middle = vec![b'b'; FRAME_LIMIT * 2];
        let last = vec![b'c'; FRAME_LIMIT + 5];
        let mut frames = Vec::new();
        parser.feed(&unmasked_frame(false, 0x1, &first), |frame| {
            frames.push(frame)
        });
        assert!(frames.is_empty());
        assert!(
            parser.fragmented.as_ref().unwrap().1.len() <= FRAME_LIMIT,
            "fragmented preview grew past the limit"
        );
        parser.feed(&unmasked_frame(false, 0x0, &middle), |frame| {
            frames.push(frame)
        });
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].size, first.len() + middle.len());
        assert!(frames[0].truncated);
        assert_eq!(frames[0].text.len(), FRAME_LIMIT);
        assert!(parser.fragmented.as_ref().unwrap().1.len() <= FRAME_LIMIT);
        parser.feed(&unmasked_frame(true, 0x0, &last), |frame| {
            frames.push(frame)
        });
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].size, first.len() + middle.len() + last.len());
        assert_eq!(frames[1].text.len(), FRAME_LIMIT);
        assert!(parser.fragmented.is_none());
        assert!(parser.buffer.len() <= WS_BUFFER_LIMIT);
    }

    #[test]
    fn websocket_parser_handles_overflowing_declared_lengths() {
        let mut parser = WsParser::new("received");
        let mut header = vec![0x81, 0x7f];
        header.extend_from_slice(&u64::MAX.to_be_bytes());
        let mut frames = Vec::new();
        parser.feed(&header, |frame| frames.push(frame));
        assert!(frames.is_empty());
        assert!(parser.buffer.len() <= WS_BUFFER_LIMIT);
        parser.feed(&[b'x'; 1_024], |frame| frames.push(frame));
        assert!(frames.is_empty());
        assert!(parser.pending.is_some());
        assert_eq!(parser.pending.as_ref().unwrap().consumed, 1_024);
        assert!(parser.buffer.len() <= WS_BUFFER_LIMIT);

        let mut parser = WsParser::new("sent");
        let mut masked = vec![0x82, 0xff];
        masked.extend_from_slice(&u64::MAX.to_be_bytes());
        masked.extend_from_slice(&[1, 2, 3, 4]);
        masked.extend_from_slice(&[b'a'; 8]);
        let mut frames = Vec::new();
        parser.feed(&masked, |frame| frames.push(frame));
        assert!(frames.is_empty());
        assert_eq!(parser.pending.as_ref().unwrap().consumed, 8);
        assert!(parser.buffer.len() <= WS_BUFFER_LIMIT);
    }

    #[test]
    fn response_chunks_record_first_body_and_sse_points_only_when_observed() {
        let mut row = Exchange {
            id: 1,
            time: 0,
            method: "GET".into(),
            url: "https://example.test/events".into(),
            host: "example.test".into(),
            path: "/events".into(),
            version: "HTTP/1.1".into(),
            content_type: "text/event-stream".into(),
            status: Some(200),
            reason: "OK".into(),
            response_version: "HTTP/1.1".into(),
            elapsed_ms: None,
            error: None,
            websocket: false,
            finished: false,
            started: Instant::now(),
            response_start: Some(Instant::now()),
            timings: Timings::default(),
            certificate_expires_at: None,
            tunneled: None,
            ai_read: None,
            request: Payload::default(),
            response: Payload::default(),
            frames: frames::FrameStore::default(),
            sse: None,
            breakpoint: None,
            rewrite: None,
            origin: None,
        };
        record_response_chunk(&mut row, b": keepalive\n");
        assert_eq!(row.timings.sse_first_event_ms, None);
        assert!(row.timings.sse_last_comment_ms.is_some());
        assert!(row.timings.first_body_ms.is_some());
        record_response_chunk(&mut row, b"data: hello\n\n");
        assert!(row.timings.sse_first_event_ms.is_some());
        let first = row.timings.sse_first_event_ms;
        record_response_chunk(&mut row, b"data: again\n\n");
        assert_eq!(row.timings.sse_first_event_ms, first);
        let error = relay_io_error("upstreamReadFailed");
        assert_eq!(relay_error_code(&error), Some("upstreamReadFailed"));
        assert_eq!(
            end_reason(Some("upstreamReadFailed"), true, None),
            Some(EndReason::UpstreamReadFailed)
        );
    }

    #[test]
    fn har_entries_include_request_response_metadata() {
        let row = Exchange {
            id: 7,
            time: 946_684_800_123,
            method: "POST".into(),
            url: "http://example.test/api?q=a%20b".into(),
            host: "example.test".into(),
            path: "/api?q=a%20b".into(),
            version: "HTTP/1.1".into(),
            content_type: "application/json".into(),
            status: Some(201),
            reason: "Created".into(),
            response_version: "HTTP/1.1".into(),
            elapsed_ms: Some(42),
            error: None,
            websocket: false,
            finished: true,
            started: Instant::now(),
            response_start: None,
            timings: Timings::default(),
            certificate_expires_at: None,
            tunneled: None,
            ai_read: None,
            request: Payload {
                headers: vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("Cookie".into(), "sid=abc; theme=light".into()),
                ],
                bytes: br#"{"name":"good"}"#.to_vec(),
                size: 15,
                complete: true,
                ended: true,
            },
            response: Payload {
                headers: vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("Set-Cookie".into(), "theme=dark; Path=/".into()),
                ],
                bytes: br#"{"ok":true}"#.to_vec(),
                size: 11,
                complete: true,
                ended: true,
            },
            frames: {
                let mut frames = frames::FrameStore::default();
                frames.push(Frame::text(
                    1_700_000_000_000,
                    "sent",
                    "TEXT",
                    "hi".into(),
                    2,
                    false,
                ));
                frames
            },
            sse: None,
            breakpoint: None,
            rewrite: None,
            origin: None,
        };
        let value = har_entry(&row, false);
        assert_eq!(value["startedDateTime"], "2000-01-01T00:00:00.123Z");
        assert_eq!(value["time"], 42.0);
        assert_eq!(value["request"]["method"], "POST");
        assert_eq!(value["request"]["queryString"][0]["name"], "q");
        assert_eq!(value["request"]["queryString"][0]["value"], "a b");
        assert_eq!(value["request"]["cookies"][0]["name"], "sid");
        assert_eq!(value["request"]["cookies"][1]["value"], "light");
        assert_eq!(value["request"]["postData"]["text"], r#"{"name":"good"}"#);
        assert_eq!(value["response"]["status"], 201);
        assert_eq!(value["response"]["statusText"], "Created");
        assert_eq!(value["response"]["cookies"][0]["name"], "theme");
        assert_eq!(value["response"]["content"]["text"], r#"{"ok":true}"#);
        assert_eq!(value["response"]["content"]["mimeType"], "application/json");
        assert_eq!(value["_webSocketMessages"][0]["type"], "send");
        assert_eq!(value["_webSocketMessages"][0]["data"], "hi");
    }

    #[test]
    fn iso8601_handles_epoch_and_milliseconds() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601(1), "1970-01-01T00:00:00.001Z");
        assert_eq!(iso8601(946_684_800_000), "2000-01-01T00:00:00.000Z");
    }

    #[test]
    fn chunked_relay_decodes_and_forwards_the_wire() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let input = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_vec();
            let mut read = BufReader::new(&input[..]);
            let mut out = Vec::new();
            relay_chunked::<_, _>(&mut read, &mut out, None, None)
                .await
                .unwrap();
            assert_eq!(out, input);
        });
    }

    #[test]
    fn header_and_chunk_lines_are_capped_before_a_newline_arrives() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut long = vec![b'a'; HEAD_LIMIT + 1];
            long.extend_from_slice(b"\r\n\r\n");
            let mut read = BufReader::new(long.as_slice());
            assert!(read_head_raw(&mut read).await.is_none());

            let valid = b"GET / HTTP/1.1\r\nHost: example.test\r\n\r\n".to_vec();
            let mut read = BufReader::new(valid.as_slice());
            assert_eq!(read_head_raw(&mut read).await.unwrap(), valid);

            let mut size_line = format!("{}1\r\n", "0".repeat(HEAD_LIMIT)).into_bytes();
            size_line.extend_from_slice(b"x\r\n0\r\n\r\n");
            let mut read = BufReader::new(size_line.as_slice());
            let mut out = Vec::new();
            assert!(
                relay_chunked::<_, _>(&mut read, &mut out, None, None)
                    .await
                    .is_err()
            );
            assert!(out.is_empty());

            let trailer = format!("0\r\nX: {}\r\n\r\n", "a".repeat(HEAD_LIMIT));
            let mut read = BufReader::new(trailer.as_bytes());
            let mut out = Vec::new();
            assert!(
                relay_chunked::<_, _>(&mut read, &mut out, None, None)
                    .await
                    .is_err()
            );
        });
    }

    #[test]
    fn http_proxy_captures_request_and_response() {
        let dir = temp_dir("http");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts on an ephemeral port");
        assert!(status.running);
        let port = status.port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let captured = runtime.block_on(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    stream.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let response = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
                stream.write_all(response).await.unwrap();
                String::from_utf8_lossy(&request).into_owned()
            });
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let request = format!(
                "GET http://127.0.0.1:{origin_port}/hello?x=1&token=secret HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nAuthorization: Bearer secret\r\nConnection: close\r\n\r\n"
            );
            client.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            let seen = origin.await.unwrap();
            (seen, String::from_utf8_lossy(&response).into_owned())
        });
        assert!(
            captured
                .0
                .starts_with("GET /hello?x=1&token=secret HTTP/1.1")
        );
        assert!(captured.1.contains("200 OK"));
        assert!(captured.1.ends_with("hello"));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.first()
                    .is_some_and(|row| row.finished && row.status == Some(200))
            }) {
                let id = snapshot.rows.unwrap()[0].id;
                let detail = traffic.detail(id).unwrap();
                assert_eq!(detail.summary.method, "GET");
                assert!(detail.summary.url.ends_with("/hello?x=1&token=secret"));
                assert_eq!(detail.response.text, "hello");
                let timings = &detail.summary.timings;
                assert!(timings.dns_ms.is_some());
                assert!(timings.tcp_ms.is_some());
                assert!(timings.tls_ms.is_none());
                assert!(timings.send_ms.is_some());
                assert!(timings.wait_ms.is_some());
                assert!(timings.receive_ms.is_some());
                assert!(timings.local_ms.is_some());
                assert!(timings.first_write_ms.is_some());
                assert!(timings.flush_ms.is_some());
                assert!(timings.first_body_ms.is_some());
                assert_eq!(detail.summary.end_reason, Some(EndReason::Normal));
                assert!(!timings.reused_connection);
                let phases = [
                    "dns_ms",
                    "tcp_ms",
                    "tls_ms",
                    "send_ms",
                    "wait_ms",
                    "receive_ms",
                ]
                .into_iter()
                .filter_map(|name| match name {
                    "dns_ms" => timings.dns_ms,
                    "tcp_ms" => timings.tcp_ms,
                    "tls_ms" => timings.tls_ms,
                    "send_ms" => timings.send_ms,
                    "wait_ms" => timings.wait_ms,
                    _ => timings.receive_ms,
                })
                .sum::<u64>();
                assert!(phases <= detail.summary.elapsed_ms.unwrap_or(0) + 50);
                let with_diagnosis = traffic.snapshot_with(0, &DiagnosisOptions::default(), 1);
                let diagnosis = with_diagnosis.diagnosis.expect("diagnosis in snapshot");
                assert_eq!(diagnosis.coverage.rows, 1);
                assert!(diagnosis.coverage.proxy_only);
                assert_eq!(diagnosis.hosts.len(), 1);
                assert!(diagnosis.findings.is_empty());
                let har = traffic.har();
                let entry = &har["log"]["entries"][0];
                assert_eq!(entry["request"]["queryString"][0]["name"], "x");
                assert_eq!(entry["request"]["queryString"][0]["value"], "1");
                assert_eq!(entry["request"]["queryString"][1]["value"], "secret");
                assert_eq!(entry["response"]["status"], 200);
                assert_eq!(entry["response"]["statusText"], "OK");
                assert_eq!(entry["response"]["content"]["text"], "hello");
                assert_eq!(entry["timings"]["ssl"], -1.0);
                assert!(entry["timings"]["wait"].as_f64().is_some_and(|ms| ms >= 0.));
                let masked = traffic.har_with(true);
                let masked_entry = &masked["log"]["entries"][0];
                assert_eq!(masked_entry["request"]["queryString"][1]["value"], "•••");
                assert!(
                    !serde_json::to_string(masked_entry)
                        .unwrap()
                        .contains("secret")
                );
                let baseline = traffic.baseline(1).unwrap();
                assert_eq!(baseline.routes[0].path, "/hello");
                assert!(!serde_json::to_string(&baseline).unwrap().contains("secret"));
                let file = traffic.body_file(id, "response").unwrap();
                assert_eq!(file.bytes, b"hello");
                assert_eq!(file.filename, "hello.txt");
                break;
            }
            assert!(Instant::now() < deadline, "exchange was not captured");
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        assert!(!traffic.status().running);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sse_response_is_parsed_and_relayed_byte_for_byte() {
        let dir = temp_dir("sse");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        let port = status.port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (received, wire) = runtime.block_on(async move {
            let body = ": comment\n\ndata: {\"a\":1}\n\nevent: token\nid: 9\nretry: 2000\ndata: one\ndata: two\n\n";
            let split = body.len() / 2;
            let mut wire = Vec::new();
            for part in [&body.as_bytes()[..split], &body.as_bytes()[split..]] {
                wire.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
                wire.extend_from_slice(part);
                wire.extend_from_slice(b"\r\n");
            }
            wire.extend_from_slice(b"0\r\n\r\n");
            let expected_wire = wire.clone();
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    stream.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                stream.write_all(head).await.unwrap();
                stream.write_all(&wire).await.unwrap();
                stream.shutdown().await.unwrap();
                String::from_utf8_lossy(&request).into_owned()
            });
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let request = format!(
                "GET http://127.0.0.1:{origin_port}/events HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
            );
            client.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            let _ = origin.await.unwrap();
            (response, expected_wire)
        });
        assert!(received.ends_with(&wire));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.first()
                    .is_some_and(|row| row.finished && row.sse && row.sse_events == 2)
            }) {
                let row = snapshot.rows.unwrap()[0].clone();
                assert_eq!(row.sse_comments, 1);
                let id = row.id;
                let detail = traffic.detail(id).unwrap();
                let sse = detail.sse.expect("SSE view");
                assert!(sse.ended);
                assert!(!sse.streaming);
                assert_eq!(sse.end_reason, "completed");
                assert_eq!(sse.events, 2);
                assert_eq!(sse.comments, 1);
                assert_eq!(sse.dropped, 0);
                assert!(!sse.truncated);
                assert_eq!(sse.items.len(), 3);
                assert_eq!(sse.items[0].kind, "comment");
                assert_eq!(sse.items[0].data, " comment");
                assert_eq!(sse.items[1].kind, "event");
                assert_eq!(sse.items[1].data, "{\"a\":1}");
                assert_eq!(sse.items[2].event, "token");
                assert_eq!(sse.items[2].data, "one\ntwo");
                assert_eq!(sse.items[2].id, "9");
                assert_eq!(sse.items[2].retry, Some(2000));
                assert!(sse.first_event_at.is_some());
                assert!(sse.last_activity_at.is_some());
                assert!(detail.response.text.contains("event: token"));
                break;
            }
            assert!(Instant::now() < deadline, "SSE response was not captured");
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_limit_pause_clear_and_clear_on_start_control_history() {
        let dir = temp_dir("capture-settings");
        let traffic = Traffic::new(&dir);
        let head = RequestHead {
            method: "GET".into(),
            target: "/".into(),
            version: "HTTP/1.1".into(),
            headers: Vec::new(),
        };
        let peer = SocketAddr::from(([127, 0, 0, 1], 4_000));
        let status = traffic.configure_capture(5, false);
        assert_eq!(status.max_rows, capture::CAPTURE_MIN);
        for _ in 0..105 {
            traffic
                .inner
                .begin(&head, "http://example.test/", "http", peer);
        }
        let status = traffic.status();
        assert_eq!(status.count, 100);
        assert_eq!(status.max_rows, 100);
        assert_eq!(status.dropped, 5);
        assert!(status.last_recorded_at.is_some());
        assert!(!status.paused);

        let status = traffic.configure_capture(200, false);
        assert_eq!(status.count, 100);
        assert_eq!(status.max_rows, 200);
        traffic.set_paused(true);
        let recorded = traffic.status().last_recorded_at;
        assert_eq!(
            traffic
                .inner
                .begin(&head, "http://example.test/", "http", peer),
            0
        );
        let status = traffic.status();
        assert!(status.paused);
        assert_eq!(status.count, 100);
        assert_eq!(status.last_recorded_at, recorded);

        let status = traffic.clear();
        assert_eq!(status.count, 0);
        assert_eq!(status.dropped, 0);
        assert!(status.paused);
        assert_eq!(status.last_recorded_at, None);
        assert_eq!(status.max_rows, 200);
        traffic.set_paused(false);
        assert!(
            traffic
                .inner
                .begin(&head, "http://example.test/", "http", peer)
                > 0
        );

        traffic.configure_capture(100, true);
        assert_eq!(traffic.status().count, 1);
        let started = traffic.start(0).expect("proxy starts");
        assert!(started.running);
        assert_eq!(started.count, 0);
        assert_eq!(started.dropped, 0);
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paused_capture_forwards_traffic_and_resumes_on_the_same_connection() {
        let dir = temp_dir("pause");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        let port = status.port;
        let paused = traffic.set_paused(true);
        assert!(paused.paused);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let forwarded = runtime.block_on(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let _origin = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                for _ in 0..2 {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    loop {
                        stream.read_exact(&mut byte).await.unwrap();
                        head.push(byte[0]);
                        if head.ends_with(b"\r\n\r\n") {
                            break;
                        }
                    }
                    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                    stream.write_all(response).await.unwrap();
                }
            });
            async fn read_response(stream: &mut TcpStream) -> Vec<u8> {
                let mut body = Vec::new();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    stream.read_exact(&mut byte).await.unwrap();
                    head.push(byte[0]);
                    if head.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                body.extend_from_slice(&head);
                let mut tail = [0u8; 2];
                stream.read_exact(&mut tail).await.unwrap();
                body.extend_from_slice(&tail);
                body
            }
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let first = format!(
                "GET http://127.0.0.1:{origin_port}/paused HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: keep-alive\r\n\r\n"
            );
            client.write_all(first.as_bytes()).await.unwrap();
            let response = read_response(&mut client).await;
            assert!(String::from_utf8_lossy(&response).ends_with("ok"));
            (client, origin_port)
        });
        let (mut client, origin_port) = forwarded;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if traffic.status().count == 0 && traffic.status().running {
                break;
            }
            assert!(Instant::now() < deadline, "paused capture recorded a row");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(traffic.status().count, 0);
        assert!(traffic.status().paused);
        let resumed = traffic.set_paused(false);
        assert!(!resumed.paused);
        runtime.block_on(async move {
            let second = format!(
                "GET http://127.0.0.1:{origin_port}/resumed HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
            );
            client.write_all(second.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            assert!(String::from_utf8_lossy(&response).ends_with("ok"));
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.len() == 1
                    && rows[0].finished
                    && rows[0].path == "/resumed"
                    && rows[0].status == Some(200)
            }) {
                let status = snapshot.status;
                assert!(status.last_recorded_at.is_some());
                assert_eq!(status.paused, false);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "resumed request was not recorded"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_busy_port_moves_the_proxy_to_a_free_port() {
        let dir = temp_dir("busy");
        let traffic = Traffic::new(&dir);
        let occupied = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();
        let status = traffic.start(port).expect("fallback port");
        assert!(status.running);
        assert_ne!(status.port, port);
        assert_eq!(status.fallback_from, Some(port));
        assert_eq!(status.address, format!("127.0.0.1:{}", status.port));
        traffic.stop();
        drop(occupied);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_https_handshake_is_recorded_as_an_error() {
        let dir = temp_dir("tunnel-fail");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        let port = status.port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            let request = b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n";
            client.write_all(request).await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                client.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            assert!(head.starts_with(b"HTTP/1.1 200"));
            drop(client);
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.first().is_some_and(|row| {
                    row.method == "CONNECT" && row.error.as_deref() == Some("tlsHandshakeFailed")
                })
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "failed tunnel was not recorded");
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn https_tunnel_is_decrypted_captured_and_reencrypted() {
        let dir = temp_dir("https");
        let traffic = Traffic::new_trusting(&dir);
        let der = traffic.certificate_der().expect("CA certificate");
        let origin_config = traffic
            .inner
            .server_config("127.0.0.1")
            .expect("origin certificate");
        let status = traffic.start(0).expect("proxy starts");
        let port = status.port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (seen, origin_port) = runtime.block_on(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let acceptor = TlsAcceptor::from(origin_config);
                let mut stream = acceptor.accept(stream).await.unwrap();
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    stream.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let response = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecure";
                stream.write_all(response).await.unwrap();
                String::from_utf8_lossy(&request).into_owned()
            });
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let connect = format!(
                "CONNECT 127.0.0.1:{origin_port} HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\n\r\n"
            );
            client.write_all(connect.as_bytes()).await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                client.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            assert!(head.starts_with(b"HTTP/1.1 200"));
            let mut roots = RootCertStore::empty();
            roots
                .add(rustls::pki_types::CertificateDer::from(der))
                .unwrap();
            let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();
            let connector = TlsConnector::from(Arc::new(config));
            let name = ServerName::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST).into());
            let mut stream = connector.connect(name, client).await.unwrap();
            let request =
                b"GET /secure HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
            stream.write_all(request).await.unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await.unwrap();
            let seen = origin.await.unwrap();
            ((seen, String::from_utf8_lossy(&response).into_owned()), origin_port)
        });
        assert!(seen.0.starts_with("GET /secure HTTP/1.1"));
        assert!(seen.1.contains("200 OK"));
        assert!(seen.1.ends_with("secure"));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.first()
                    .is_some_and(|row| row.finished && row.status == Some(200))
            }) {
                let id = snapshot.rows.unwrap()[0].id;
                let detail = traffic.detail(id).unwrap();
                assert_eq!(
                    detail.summary.url,
                    format!("https://127.0.0.1:{origin_port}/secure")
                );
                assert_eq!(detail.response.text, "secure");
                assert!(detail.summary.timings.dns_ms.is_some());
                assert!(detail.summary.timings.tcp_ms.is_some());
                assert!(detail.summary.timings.tls_ms.is_some());
                assert!(detail.summary.timings.wait_ms.is_some());
                assert!(detail.summary.timings.receive_ms.is_some());
                assert!(detail.summary.timings.connect_tunnel_ms.is_some());
                assert_eq!(detail.summary.end_reason, Some(EndReason::Normal));
                let expires = {
                    let history = traffic.inner.history.lock().unwrap();
                    history
                        .rows
                        .iter()
                        .find(|row| row.id == id)
                        .and_then(|row| row.certificate_expires_at)
                };
                assert!(expires.is_some());
                break;
            }
            assert!(Instant::now() < deadline, "HTTPS exchange was not captured");
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn masked_text(text: &str) -> Vec<u8> {
        let mask = [1u8, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | text.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(
            text.bytes()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        frame
    }

    #[test]
    fn websocket_frames_are_relayed_and_recorded_in_both_directions() {
        let dir = temp_dir("ws");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        let port = status.port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let received = runtime.block_on(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    stream.read_exact(&mut byte).await.unwrap();
                    head.push(byte[0]);
                    if head.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let response = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n";
                stream.write_all(response).await.unwrap();
                let mut frame = [0u8; 8];
                stream.read_exact(&mut frame).await.unwrap();
                assert_eq!(frame[0], 0x81);
                stream.write_all(&[0x81, 0x02, b'y', b'o']).await.unwrap();
                stream.shutdown().await.unwrap();
            });
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let request = format!(
                "GET http://127.0.0.1:{origin_port}/ws HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            );
            client.write_all(request.as_bytes()).await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                client.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            assert!(head.starts_with(b"HTTP/1.1 101"));
            client.write_all(&masked_text("hi")).await.unwrap();
            let mut reply = [0u8; 4];
            client.read_exact(&mut reply).await.unwrap();
            origin.await.unwrap();
            reply
        });
        assert_eq!(&received, &[0x81, 0x02, b'y', b'o']);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.first()
                    .is_some_and(|row| row.finished && row.websocket && row.frames == 2)
            }) {
                let id = snapshot.rows.unwrap()[0].id;
                let detail = traffic.detail(id).unwrap();
                assert_eq!(detail.frames.len(), 2);
                assert_eq!(detail.frames[0].direction, "sent");
                assert_eq!(detail.frames[0].text, "hi");
                assert_eq!(detail.frames[1].direction, "received");
                assert_eq!(detail.frames[1].text, "yo");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "WebSocket frames were not captured"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn websocket_binary_frames_are_relayed_unchanged_and_previewed_as_hex() {
        let dir = temp_dir("ws-binary");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        let port = status.port;
        let payload = vec![0x00u8, 0x01, 0xff, b'a'];
        let frame_bytes = unmasked_frame(true, 0x2, &payload);
        let expected = frame_bytes.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let received = runtime.block_on(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                loop {
                    stream.read_exact(&mut byte).await.unwrap();
                    head.push(byte[0]);
                    if head.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let response = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n";
                stream.write_all(response).await.unwrap();
                stream.write_all(&frame_bytes).await.unwrap();
                stream.shutdown().await.unwrap();
            });
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let request = format!(
                "GET http://127.0.0.1:{origin_port}/ws HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            );
            client.write_all(request.as_bytes()).await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                client.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            assert!(head.starts_with(b"HTTP/1.1 101"));
            client.shutdown().await.unwrap();
            let mut received = Vec::new();
            client.read_to_end(&mut received).await.unwrap();
            origin.await.unwrap();
            received
        });
        assert_eq!(received, expected);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if snapshot.rows.as_ref().is_some_and(|rows| {
                rows.first()
                    .is_some_and(|row| row.finished && row.websocket && row.frame_total == 1)
            }) {
                let id = snapshot.rows.unwrap()[0].id;
                let detail = traffic.detail(id).unwrap();
                assert_eq!(detail.frames.len(), 1);
                let frame = &detail.frames[0];
                assert_eq!(frame.direction, "received");
                assert_eq!(frame.kind, "BINARY");
                assert!(frame.binary);
                assert!(frame.text.is_empty());
                assert_eq!(frame.hex, "0001ff61");
                assert_eq!(frame.size, payload.len());
                assert!(!frame.truncated);
                assert_eq!(frame.bytes, payload);
                let stats = &detail.frame_stats;
                assert_eq!(stats.total, 1);
                assert_eq!(stats.received, 1);
                assert_eq!(stats.received_bytes, payload.len() as u64);
                assert_eq!(stats.sent, 0);
                assert!(!stats.truncated);
                let file = traffic.frame_file(id, 0).unwrap();
                assert_eq!(file.bytes, payload);
                assert_eq!(file.filename, "frame-0.bin");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "binary WebSocket frame was not captured"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample_har(entries: serde_json::Value) -> String {
        json!({
            "log": {
                "version": "1.2",
                "creator": {"name": "test", "version": "1"},
                "entries": entries,
            }
        })
        .to_string()
    }

    #[test]
    fn iso8601_import_handles_offsets_and_fractions() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601("2000-01-01T00:00:00.123Z"),
            Some(946_684_800_123)
        );
        assert_eq!(
            parse_iso8601("2026-01-02T03:04:05.678+09:00"),
            parse_iso8601("2026-01-01T18:04:05.678Z")
        );
        assert_eq!(
            parse_iso8601("2026-01-02T03:04:05-0130"),
            parse_iso8601("2026-01-02T04:34:05Z")
        );
        assert_eq!(
            parse_iso8601("2026-01-02t03:04:05.5z"),
            parse_iso8601("2026-01-02T03:04:05.500Z")
        );
        for bad in [
            "",
            "not a date",
            "2026-13-02T03:04:05Z",
            "2026-01-02T03:04:05+25:00",
            "2026-01-02 03:04",
            "2026-01-02T03:04:05.xyz",
        ] {
            assert_eq!(parse_iso8601(bad), None, "{bad}");
        }
        for ms in [0u64, 1, 946_684_800_123, 1_767_290_645_678] {
            assert_eq!(parse_iso8601(&iso8601(ms)), Some(ms));
        }
    }

    #[test]
    fn har_imports_entries_and_reports_detail() {
        let dir = temp_dir("har");
        let traffic = Traffic::new(&dir);
        let har = sample_har(json!([
            {
                "startedDateTime": "2000-01-01T00:00:00.123Z",
                "time": 12.6,
                "request": {
                    "method": "POST",
                    "url": "https://api.test/v1/items?x=1",
                    "httpVersion": "HTTP/1.1",
                    "headers": [{"name": "Content-Type", "value": "application/json"}],
                    "postData": {"mimeType": "application/json", "text": "{\"a\":1}"},
                    "bodySize": 7
                },
                "response": {
                    "status": 201,
                    "statusText": "Created",
                    "httpVersion": "HTTP/2",
                    "headers": [
                        {"name": "Content-Type", "value": "application/json"},
                        {"name": "Content-Encoding", "value": "gzip"}
                    ],
                    "content": {"size": 11, "mimeType": "application/json", "text": "{\"ok\":true}"},
                    "bodySize": 11
                }
            },
            {
                "startedDateTime": "2000-01-01T00:00:01.000Z",
                "time": 5,
                "request": {
                    "method": "GET",
                    "url": "wss://ws.test/socket",
                    "httpVersion": "HTTP/1.1",
                    "headers": []
                },
                "response": {
                    "status": 101,
                    "statusText": "Switching Protocols",
                    "httpVersion": "HTTP/1.1",
                    "headers": [],
                    "content": {"size": 0, "mimeType": ""},
                    "bodySize": 0
                },
                "_webSocketMessages": [
                    {"type": "send", "time": 1000, "opcode": "TEXT", "data": "ping"}
                ]
            }
        ]));
        let count = traffic.import_har(&har).unwrap();
        assert_eq!(count, 2);
        let snapshot = traffic.snapshot(0);
        assert_eq!(snapshot.status.count, 2);
        assert_eq!(snapshot.status.max_rows, 2);
        let rows = snapshot.rows.unwrap();
        assert_eq!(rows[0].id, 2);
        assert_eq!(rows[1].id, 1);
        let first = traffic.detail(1).unwrap();
        assert_eq!(first.summary.method, "POST");
        assert_eq!(first.summary.url, "https://api.test/v1/items?x=1");
        assert_eq!(first.summary.host, "api.test");
        assert_eq!(first.summary.path, "/v1/items?x=1");
        assert_eq!(first.summary.status, Some(201));
        assert_eq!(first.summary.content_type, "application/json");
        assert_eq!(first.summary.elapsed_ms, Some(13));
        assert_eq!(
            first.summary.time,
            parse_iso8601("2000-01-01T00:00:00.123Z").unwrap()
        );
        assert_eq!(first.request.text, "{\"a\":1}");
        assert_eq!(first.request.size, 7);
        assert_eq!(first.response.text, "{\"ok\":true}");
        assert_eq!(first.response.size, 11);
        assert!(
            first
                .response
                .headers
                .iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"))
        );
        let ws = traffic.detail(2).unwrap();
        assert!(ws.summary.websocket);
        assert_eq!(ws.summary.status, Some(101));
        assert_eq!(ws.frames.len(), 1);
        assert_eq!(ws.frames[0].direction, "sent");
        assert_eq!(ws.frames[0].text, "ping");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn har_import_validates_size_count_and_shape() {
        let dir = temp_dir("har-limits");
        let traffic = Traffic::new(&dir);
        assert_eq!(traffic.import_har("not json"), Err("harInvalid"));
        assert_eq!(traffic.import_har("{}"), Err("harInvalid"));
        assert_eq!(traffic.import_har(&sample_har(json!([]))), Err("harEmpty"));
        let huge = format!("{} ", " ".repeat(HAR_FILE_LIMIT));
        assert_eq!(traffic.import_har(&huge), Err("harTooLarge"));
        let many: Vec<serde_json::Value> = (0..=HAR_ENTRY_LIMIT)
            .map(|_| {
                json!({
                    "request": {"method": "GET", "url": "http://a.test/"},
                    "response": {"status": 200}
                })
            })
            .collect();
        assert_eq!(
            traffic.import_har(&sample_har(json!(many))),
            Err("harTooManyEntries")
        );
        let mixed = sample_har(json!([
            {
                "request": {"method": "GET", "url": "ftp://a.test/"},
                "response": {"status": 200}
            },
            {
                "request": {"method": "GET", "url": "http://a.test/ok"},
                "response": {"status": 200}
            }
        ]));
        assert_eq!(traffic.import_har(&mixed), Ok(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_sends_the_request_and_appends_the_response() {
        use std::io::BufRead as _;
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            let response = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
            let _ = stream.write_all(response);
            (head, String::from_utf8_lossy(&body).into_owned())
        });
        let dir = temp_dir("replay");
        let traffic = Traffic::new(&dir);
        let har = sample_har(json!([{
            "startedDateTime": "2000-01-01T00:00:00.000Z",
            "time": 3,
            "request": {
                "method": "POST",
                "url": format!("http://127.0.0.1:{port}/submit?x=1"),
                "httpVersion": "HTTP/1.1",
                "headers": [
                    {"name": "Host", "value": format!("127.0.0.1:{port}")},
                    {"name": "Content-Type", "value": "text/plain"},
                    {"name": "Accept-Encoding", "value": "gzip"},
                    {"name": "Connection", "value": "keep-alive"},
                    {"name": "X-Test", "value": "one"}
                ],
                "postData": {"mimeType": "text/plain", "text": "hello"},
                "bodySize": 5
            },
            "response": {
                "status": 200,
                "statusText": "OK",
                "httpVersion": "HTTP/1.1",
                "headers": [],
                "content": {"size": 0, "mimeType": ""},
                "bodySize": 0
            }
        }]));
        assert_eq!(traffic.import_har(&har), Ok(1));
        let id = traffic.replay(1).unwrap();
        assert_eq!(id, 2);
        let (head, body) = origin.join().unwrap();
        assert!(head.starts_with("POST /submit?x=1 HTTP/1.1\r\n"));
        assert!(head.contains("X-Test: one\r\n"));
        assert!(head.contains("Content-Length: 5\r\n"));
        assert!(!head.contains("Accept-Encoding"));
        assert!(!head.contains("keep-alive"));
        assert_eq!(body, "hello");
        let detail = traffic.detail(2).unwrap();
        assert_eq!(detail.summary.status, Some(200));
        assert_eq!(detail.summary.method, "POST");
        assert_eq!(
            detail.summary.url,
            format!("http://127.0.0.1:{port}/submit?x=1")
        );
        assert_eq!(detail.response.text, "{\"ok\":true}");
        assert!(detail.summary.error.is_none());
        assert_eq!(traffic.snapshot(0).status.count, 2);
        assert_eq!(traffic.detail(1).unwrap().request.text, "hello");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_refuses_unsupported_requests_and_truncated_bodies() {
        let dir = temp_dir("replay-errors");
        let traffic = Traffic::new(&dir);
        let har = sample_har(json!([
            {
                "request": {"method": "CONNECT", "url": "https://a.test/", "headers": []},
                "response": {"status": 200}
            },
            {
                "request": {"method": "GET", "url": "ws://a.test/socket", "headers": []},
                "response": {"status": 101}
            },
            {
                "request": {
                    "method": "POST",
                    "url": "http://127.0.0.1:9/x",
                    "headers": [],
                    "postData": {"text": "short"},
                    "bodySize": 500
                },
                "response": {"status": 200}
            }
        ]));
        assert_eq!(traffic.import_har(&har), Ok(3));
        assert_eq!(traffic.replay(1), Err("replayUnsupported"));
        assert_eq!(traffic.replay(2), Err("replayUnsupported"));
        assert_eq!(traffic.replay(3), Err("replayBodyTooLarge"));
        assert_eq!(traffic.replay(99), Err("notFound"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_diff_normalizes_headers_and_formats_json() {
        let dir = temp_dir("diff");
        let traffic = Traffic::new(&dir);
        let har = sample_har(json!([
            {
                "request": {
                    "method": "POST",
                    "url": "http://a.test/x",
                    "headers": [
                        {"name": "X-B", "value": "2"},
                        {"name": "X-A", "value": "1"}
                    ],
                    "postData": {"text": "{\"b\":1,\"a\":2}", "mimeType": "application/json"}
                },
                "response": {
                    "status": 200,
                    "headers": [{"name": "Content-Type", "value": "application/json"}],
                    "content": {
                        "size": 11,
                        "mimeType": "application/json",
                        "text": "{\"ok\":true}"
                    }
                }
            },
            {
                "request": {
                    "method": "POST",
                    "url": "http://a.test/x",
                    "headers": [
                        {"name": "x-a", "value": "1"},
                        {"name": "x-b", "value": "2"}
                    ],
                    "postData": {
                        "text": "{\n  \"a\": 2,\n  \"b\": 1\n}",
                        "mimeType": "application/json"
                    }
                },
                "response": {
                    "status": 200,
                    "headers": [
                        {"name": "Content-Type", "value": "application/json"},
                        {"name": "X-New", "value": "3"}
                    ],
                    "content": {
                        "size": 12,
                        "mimeType": "application/json",
                        "text": "{\"ok\":false}"
                    }
                }
            }
        ]));
        assert_eq!(traffic.import_har(&har), Ok(2));
        let diff = traffic.diff(1, 2).unwrap();
        assert!(!diff.request_headers.changed);
        assert!(
            diff.request_headers
                .rows
                .iter()
                .all(|row| row.kind == "same")
        );
        assert!(!diff.request_body.changed);
        assert!(diff.response_headers.changed);
        assert!(
            diff.response_headers
                .rows
                .iter()
                .any(|row| { row.kind == "added" && row.right.as_deref() == Some("x-new: 3") })
        );
        assert!(diff.response_body.changed);
        assert!(
            diff.response_body
                .rows
                .iter()
                .any(|row| row.kind == "changed")
        );
        assert_eq!(traffic.diff(1, 9).err(), Some("notFound"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn har_timings_round_trip_without_counting_ssl_twice() {
        let dir = temp_dir("har-timings");
        let traffic = Traffic::new(&dir);
        let har = json!({
            "log": {
                "version": "1.2",
                "entries": [{
                    "startedDateTime": "2026-01-01T00:00:00.000Z",
                    "time": 165,
                    "request": {
                        "method": "GET",
                        "url": "http://example.test/a",
                        "httpVersion": "HTTP/1.1",
                        "headers": [],
                        "queryString": [],
                        "cookies": [],
                        "headersSize": -1,
                        "bodySize": 0
                    },
                    "response": {
                        "status": 200,
                        "statusText": "OK",
                        "httpVersion": "HTTP/1.1",
                        "headers": [],
                        "cookies": [],
                        "content": {"size": 0, "mimeType": "text/plain"},
                        "redirectURL": "",
                        "headersSize": -1,
                        "bodySize": 0
                    },
                    "cache": {},
                    "timings": {
                        "dns": 5,
                        "connect": 30,
                        "ssl": 20,
                        "send": 2,
                        "wait": 100,
                        "receive": 8
                    }
                }]
            }
        });
        assert_eq!(traffic.import_har(&har.to_string()), Ok(1));
        let snapshot = traffic.snapshot(0);
        let timings = &snapshot.rows.unwrap()[0].timings;
        assert_eq!(timings.dns_ms, Some(5));
        assert_eq!(timings.tcp_ms, Some(10));
        assert_eq!(timings.tls_ms, Some(20));
        assert_eq!(timings.send_ms, Some(2));
        assert_eq!(timings.wait_ms, Some(100));
        assert_eq!(timings.receive_ms, Some(8));
        let exported = traffic.har();
        let exported = &exported["log"]["entries"][0]["timings"];
        assert_eq!(exported["dns"], 5.0);
        assert_eq!(exported["connect"], 30.0);
        assert_eq!(exported["ssl"], 20.0);
        assert_eq!(exported["send"], 2.0);
        assert_eq!(exported["wait"], 100.0);
        assert_eq!(exported["receive"], 8.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn certificate_validity_parses_utc_and_general_times() {
        let der = |tag: u8, body: &[u8]| {
            let mut out = vec![tag, body.len() as u8];
            out.extend_from_slice(body);
            out
        };
        let sequence = |body: &[u8]| der(0x30, body);
        let validity =
            sequence(&[der(0x17, b"250101000000Z"), der(0x17, b"260101000000Z")].concat());
        let expected = ((days_from_civil(2026, 1, 1) * 86_400) as u64) * 1000;
        assert_eq!(validity_not_after(&validity), Some(expected));
        let general =
            sequence(&[der(0x18, b"20260101000000Z"), der(0x18, b"20300101000000Z")].concat());
        assert_eq!(
            validity_not_after(&general),
            Some(((days_from_civil(2030, 1, 1) * 86_400) as u64) * 1000)
        );
        let tbs = sequence(
            &[
                der(0xA0, &der(0x02, &[2])),
                der(0x02, &[1]),
                der(0x30, &[]),
                der(0x30, &[]),
                validity.clone(),
            ]
            .concat(),
        );
        let certificate = sequence(&tbs);
        assert_eq!(certificate_not_after(&certificate), Some(expected));
    }

    async fn wait_for_pending(traffic: &Traffic, count: usize) -> Vec<PendingBreakpoint> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let pending = traffic.pending_breakpoints();
            if pending.len() >= count {
                return pending;
            }
            assert!(
                Instant::now() < deadline,
                "expected {count} pending breakpoints, found {pending:?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn read_origin_request(stream: &mut TcpStream) -> String {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            stream.read_exact(&mut byte).await.unwrap();
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&head).into_owned();
        let length = text
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        let mut body = vec![0u8; length];
        if length > 0 {
            stream.read_exact(&mut body).await.unwrap();
        }
        format!("{text}{}", String::from_utf8_lossy(&body))
    }

    async fn origin_reply(listener: TcpListener, response: &'static [u8]) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let seen = read_origin_request(&mut stream).await;
        stream.write_all(response).await.unwrap();
        let _ = stream.flush().await;
        seen
    }

    fn std_origin_reply(response: &'static [u8]) -> (u16, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&head).into_owned();
            let length = text
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut body = vec![0u8; length];
            if length > 0 {
                stream.read_exact(&mut body).unwrap();
            }
            let seen = format!("{text}{}", String::from_utf8_lossy(&body));
            stream.write_all(response).unwrap();
            let _ = stream.flush();
            seen
        });
        (port, handle)
    }

    async fn proxy_request(proxy_port: u16, request: String) -> String {
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy_port))
            .await
            .unwrap();
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).await.unwrap();
        String::from_utf8_lossy(&response).into_owned()
    }

    fn breakpoint_rule(channel: &str, phase: &str, path: &str) -> serde_json::Value {
        json!({
            "id": format!("bp-{channel}"),
            "name": format!("rule-{channel}"),
            "enabled": true,
            "phase": phase,
            "match": {"host": "127.0.0.1", "method": "", "path": path, "pathMatch": "prefix"},
            "abortStatus": 503,
            "abortBody": "halted"
        })
    }

    fn with_header(
        headers: Vec<(String, String)>,
        name: &str,
        value: &str,
    ) -> Vec<(String, String)> {
        let mut headers = headers;
        headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        headers.push((name.to_owned(), value.to_owned()));
        headers
    }

    #[test]
    fn breakpoint_edits_request_sends_headers_body_and_content_length() {
        let dir = temp_dir("bp-request");
        let traffic = Traffic::new(&dir);
        assert!(
            traffic
                .configure_breakpoints(&[breakpoint_rule("req", "request", "/submit")])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (seen, response, detail) = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(origin_reply(
                listener,
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\norigin-ok",
            ));
            let client = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "POST http://127.0.0.1:{origin_port}/submit HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                ),
            ));
            let pending = wait_for_pending(&traffic, 1).await;
            let id = pending[0].id;
            let flow = pending[0].flow_id;
            assert_eq!(pending[0].phase, "request");
            let detail = traffic.breakpoint_detail(id).unwrap();
            assert_eq!(detail.body_text, "hello");
            assert!(detail.pending.editable);
            assert_eq!(
                detail
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.as_str()),
                Some("5")
            );
            let headers = with_header(detail.headers.clone(), "X-Edited", "yes");
            traffic
                .resolve_breakpoint(
                    id,
                    BreakpointResolve {
                        action: "continue".into(),
                        headers: Some(headers),
                        body: Some("edited".into()),
                        ..BreakpointResolve::default()
                    },
                )
                .unwrap();
            let response = client.await.unwrap();
            let seen = origin.await.unwrap();
            (seen, response, traffic.detail(flow).unwrap())
        });
        assert!(seen.starts_with("POST /submit HTTP/1.1\r\n"));
        assert!(seen.contains("X-Edited: yes\r\n"));
        assert!(seen.contains("Content-Length: 6\r\n"));
        assert!(!seen.contains("Content-Length: 5"));
        assert!(seen.ends_with("edited"));
        assert!(response.contains("200 OK"));
        assert!(response.ends_with("origin-ok"));
        let trace = detail.summary.breakpoint.as_ref().unwrap();
        assert_eq!(trace.outcome, "edited");
        assert!(trace.edited);
        assert_eq!(detail.request.text, "edited");
        assert!(traffic.pending_breakpoints().is_empty());
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn breakpoint_edits_response_status_headers_and_body() {
        let dir = temp_dir("bp-response");
        let traffic = Traffic::new(&dir);
        assert!(
            traffic
                .configure_breakpoints(&[breakpoint_rule("res", "response", "/res")])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (response, flow_detail) = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(origin_reply(
                listener,
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            ));
            let client = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/res HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            ));
            let pending = wait_for_pending(&traffic, 1).await;
            let id = pending[0].id;
            let flow = pending[0].flow_id;
            let detail = traffic.breakpoint_detail(id).unwrap();
            assert_eq!(detail.body_text, "hello");
            assert_eq!(detail.status, Some(200));
            let headers = with_header(detail.headers.clone(), "X-Response", "yes");
            traffic
                .resolve_breakpoint(
                    id,
                    BreakpointResolve {
                        action: "continue".into(),
                        headers: Some(headers),
                        body: Some("world!".into()),
                        status: Some(201),
                        reason: Some("Created".into()),
                        ..BreakpointResolve::default()
                    },
                )
                .unwrap();
            let response = client.await.unwrap();
            let seen = origin.await.unwrap();
            assert!(seen.starts_with("GET /res HTTP/1.1"));
            (response, traffic.detail(flow).unwrap())
        });
        assert!(
            response.starts_with("HTTP/1.1 201 Created\r\n"),
            "{response}"
        );
        assert!(response.contains("X-Response: yes\r\n"));
        assert!(response.contains("Content-Length: 6\r\n"));
        assert!(!response.contains("Content-Length: 5"));
        assert!(response.ends_with("world!"));
        assert_eq!(flow_detail.summary.status, Some(201));
        assert_eq!(flow_detail.response.text, "world!");
        let trace = flow_detail.summary.breakpoint.as_ref().unwrap();
        assert_eq!(trace.phase, "response");
        assert_eq!(trace.outcome, "edited");
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn breakpoint_abort_returns_the_rule_status_and_body_without_upstream() {
        let dir = temp_dir("bp-abort");
        let traffic = Traffic::new(&dir);
        assert!(
            traffic
                .configure_breakpoints(&[breakpoint_rule("abort", "request", "/halt")])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (response, detail) = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let client = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/halt HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            ));
            let pending = wait_for_pending(&traffic, 1).await;
            assert_eq!(pending[0].abort_status, 503);
            assert_eq!(pending[0].abort_body, "halted");
            let id = pending[0].id;
            let flow = pending[0].flow_id;
            traffic
                .resolve_breakpoint(
                    id,
                    BreakpointResolve {
                        action: "abort".into(),
                        ..BreakpointResolve::default()
                    },
                )
                .unwrap();
            let response = client.await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(150), listener.accept())
                    .await
                    .is_err(),
                "an aborted request must not reach upstream"
            );
            (response, traffic.detail(flow).unwrap())
        });
        assert!(
            response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{response}"
        );
        assert!(response.contains("Content-Length: 6\r\n"));
        assert!(response.ends_with("halted"));
        assert_eq!(detail.summary.status, Some(503));
        assert_eq!(detail.response.text, "halted");
        let trace = detail.summary.breakpoint.as_ref().unwrap();
        assert_eq!(trace.outcome, "aborted");
        assert_eq!(trace.abort_status, Some(503));
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn breakpoint_timeout_continues_with_the_original_flow() {
        let dir = temp_dir("bp-timeout");
        let traffic = Traffic::new(&dir);
        traffic.set_breakpoint_timeout_ms(100);
        assert!(
            traffic
                .configure_breakpoints(&[breakpoint_rule("timeout", "request", "/slow")])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (response, seen, detail) = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(origin_reply(
                listener,
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            ));
            let client = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "POST http://127.0.0.1:{origin_port}/slow HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nContent-Length: 4\r\nConnection: close\r\n\r\norig"
                ),
            ));
            let pending = wait_for_pending(&traffic, 1).await;
            let flow = pending[0].flow_id;
            let response = client.await.unwrap();
            let seen = origin.await.unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let detail = traffic.detail(flow).unwrap();
                if detail.summary.finished && detail.summary.breakpoint.is_some() {
                    break (response, seen, detail);
                }
                assert!(Instant::now() < deadline, "timed out flow was not finished");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        assert!(response.contains("200 OK"));
        assert!(response.ends_with("ok"));
        assert!(seen.ends_with("orig"));
        assert!(traffic.pending_breakpoints().is_empty());
        let trace = detail.summary.breakpoint.as_ref().unwrap();
        assert_eq!(trace.outcome, "timedOut");
        assert!(!trace.edited);
        assert!(detail.summary.error.is_none());
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn breakpoint_holds_multiple_flows_and_edits_do_not_mix() {
        let dir = temp_dir("bp-concurrent");
        let traffic = Traffic::new(&dir);
        assert!(
            traffic
                .configure_breakpoints(&[breakpoint_rule("multi", "request", "/c/")])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let seen = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let mut seen = Vec::new();
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let request = read_origin_request(&mut stream).await;
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await
                        .unwrap();
                    let _ = stream.flush().await;
                    seen.push(request);
                }
                seen
            });
            let one = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "POST http://127.0.0.1:{origin_port}/c/one HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nContent-Length: 3\r\nConnection: close\r\n\r\none"
                ),
            ));
            let two = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "POST http://127.0.0.1:{origin_port}/c/two HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nContent-Length: 3\r\nConnection: close\r\n\r\ntwo"
                ),
            ));
            let pending = wait_for_pending(&traffic, 2).await;
            assert_ne!(pending[0].id, pending[1].id);
            let mut first = None;
            let mut second = None;
            for entry in &pending {
                let detail = traffic.breakpoint_detail(entry.id).unwrap();
                if detail.pending.url.ends_with("/c/one") {
                    assert_eq!(detail.body_text, "one");
                    first = Some((entry.id, detail));
                } else if detail.pending.url.ends_with("/c/two") {
                    assert_eq!(detail.body_text, "two");
                    second = Some((entry.id, detail));
                }
            }
            let (first_id, first_detail) = first.expect("first pending flow");
            let (second_id, second_detail) = second.expect("second pending flow");
            traffic
                .resolve_breakpoint(
                    first_id,
                    BreakpointResolve {
                        action: "continue".into(),
                        headers: Some(first_detail.headers),
                        body: Some("ONE".into()),
                        ..BreakpointResolve::default()
                    },
                )
                .unwrap();
            traffic
                .resolve_breakpoint(
                    second_id,
                    BreakpointResolve {
                        action: "continue".into(),
                        headers: Some(second_detail.headers),
                        body: Some("TWO".into()),
                        ..BreakpointResolve::default()
                    },
                )
                .unwrap();
            assert!(one.await.unwrap().contains("200 OK"));
            assert!(two.await.unwrap().contains("200 OK"));
            origin.await.unwrap()
        });
        assert_eq!(seen.len(), 2);
        let one = seen
            .iter()
            .find(|request| request.starts_with("POST /c/one"))
            .expect("one request");
        let two = seen
            .iter()
            .find(|request| request.starts_with("POST /c/two"))
            .expect("two request");
        assert!(one.contains("Content-Length: 3\r\n"));
        assert!(one.ends_with("ONE"));
        assert!(two.contains("Content-Length: 3\r\n"));
        assert!(two.ends_with("TWO"));
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_the_proxy_finishes_pending_breakpoints() {
        let dir = temp_dir("bp-stop");
        let traffic = Traffic::new(&dir);
        assert!(
            traffic
                .configure_breakpoints(&[breakpoint_rule("stop", "request", "/stop")])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let client = tokio::spawn(proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/stop HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            ));
            let pending = wait_for_pending(&traffic, 1).await;
            let flow = pending[0].flow_id;
            traffic.stop();
            let _ = tokio::time::timeout(Duration::from_secs(1), client).await;
            assert!(traffic.pending_breakpoints().is_empty());
            let detail = traffic.detail(flow).unwrap();
            assert_eq!(detail.summary.error.as_deref(), Some("breakpointStopped"));
            assert_eq!(
                detail.summary.breakpoint.as_ref().unwrap().outcome,
                "proxyStopped"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolving_unknown_or_invalid_breakpoint_edits_reports_errors() {
        let dir = temp_dir("bp-errors");
        let traffic = Traffic::new(&dir);
        assert_eq!(
            traffic
                .resolve_breakpoint(
                    7,
                    BreakpointResolve {
                        action: "continue".into(),
                        ..BreakpointResolve::default()
                    },
                )
                .err(),
            Some("notFound")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn rewrite_group(
        name: &str,
        enabled: bool,
        path: &str,
        actions: serde_json::Value,
    ) -> serde_json::Value {
        json!({
            "id": format!("g-{name}"),
            "name": name,
            "enabled": enabled,
            "rules": [{
                "id": format!("r-{name}"),
                "name": format!("rule-{name}"),
                "enabled": true,
                "match": {"host": "127.0.0.1", "path": path, "pathMatch": "prefix"},
                "actions": actions
            }]
        })
    }

    #[test]
    fn rewrite_changes_request_headers_response_status_headers_and_body() {
        let dir = temp_dir("rw-edit");
        let traffic = Traffic::new(&dir);
        let errors = traffic.configure_rewrites(&[rewrite_group(
            "edit",
            true,
            "/rw",
            json!({
                "requestHeaders": [{"op": "set", "name": "X-Rewrite", "value": "yes"}],
                "responseHeaders": [{"op": "add", "name": "X-Out", "value": "rule"}],
                "responseStatus": 201,
                "contentType": "application/json",
                "responseBody": "{\"rewritten\":true}"
            }),
        )]);
        assert!(errors.is_empty(), "{errors:?}");
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (seen, response, detail) = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(origin_reply(
                listener,
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            ));
            let response = proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/rw HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
            let seen = origin.await.unwrap();
            let rows = traffic.snapshot(0).rows.unwrap();
            let id = rows.first().unwrap().id;
            (seen, response, traffic.detail(id).unwrap())
        });
        assert!(seen.starts_with("GET /rw HTTP/1.1"));
        assert!(seen.contains("X-Rewrite: yes\r\n"));
        assert!(
            response.starts_with("HTTP/1.1 201 Created\r\n"),
            "{response}"
        );
        assert!(response.contains("Content-Type: application/json\r\n"));
        assert!(response.contains("X-Out: rule\r\n"));
        assert!(response.contains("Content-Length: 18\r\n"));
        assert!(response.ends_with("{\"rewritten\":true}"));
        assert_eq!(detail.summary.status, Some(201));
        assert_eq!(detail.response.text, "{\"rewritten\":true}");
        assert!(detail.request.text.is_empty());
        let trace = detail.summary.rewrite.as_ref().expect("rewrite trace");
        assert_eq!(trace.applied_rules.len(), 1);
        assert_eq!(trace.applied_rules[0].id, "r-edit");
        assert!(trace.applied_rules[0].changed);
        assert!(
            trace
                .changes
                .iter()
                .any(|change| change.field == "requestHeaders"
                    && change.after.contains("X-Rewrite: yes"))
        );
        assert!(trace.changes.iter().any(
            |change| change.field == "responseHeaders" && change.after.contains("X-Out: rule")
        ));
        assert!(trace.changes.iter().any(|change| change.field == "status"
            && change.before == "200 OK"
            && change.after == "201 Created"));
        assert!(
            trace
                .changes
                .iter()
                .any(|change| change.field == "body" && change.after == "{\"rewritten\":true}")
        );
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rewrite_mock_skips_upstream_and_applies_its_delay() {
        let dir = temp_dir("rw-mock");
        let traffic = Traffic::new(&dir);
        let errors = traffic.configure_rewrites(&[rewrite_group(
            "mock",
            true,
            "/mock",
            json!({
                "mock": {
                    "status": 202,
                    "headers": [["Content-Type", "text/plain"]],
                    "body": "mocked"
                },
                "delayMs": 80
            }),
        )]);
        assert!(errors.is_empty(), "{errors:?}");
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (elapsed, response, detail) = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let started = Instant::now();
            let response = proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/mock HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
            let elapsed = started.elapsed();
            assert!(
                tokio::time::timeout(Duration::from_millis(120), listener.accept())
                    .await
                    .is_err(),
                "a mock response must not contact upstream"
            );
            let rows = traffic.snapshot(0).rows.unwrap();
            let id = rows.first().unwrap().id;
            (elapsed, response, traffic.detail(id).unwrap())
        });
        assert!(
            elapsed >= Duration::from_millis(70),
            "delay was not applied: {elapsed:?}"
        );
        assert!(
            response.starts_with("HTTP/1.1 202 Accepted\r\n"),
            "{response}"
        );
        assert!(response.contains("Content-Type: text/plain\r\n"));
        assert!(response.contains("Content-Length: 6\r\n"));
        assert!(response.ends_with("mocked"));
        assert_eq!(detail.summary.status, Some(202));
        assert_eq!(detail.response.text, "mocked");
        let trace = detail.summary.rewrite.as_ref().expect("rewrite trace");
        assert_eq!(trace.delayed_ms, 80);
        assert_eq!(trace.applied_rules[0].delayed_ms, 80);
        assert!(trace.applied_rules[0].changed);
        assert!(trace.changes.iter().any(|change| change.field == "mock"));
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rewrite_priority_toggles_and_invalid_rules_keep_the_previous_rules() {
        let dir = temp_dir("rw-priority");
        let traffic = Traffic::new(&dir);
        let first = rewrite_group(
            "first",
            true,
            "/pick",
            json!({"mock": {"status": 200, "body": "first"}}),
        );
        let second = rewrite_group(
            "second",
            true,
            "/pick",
            json!({"mock": {"status": 201, "body": "second"}}),
        );
        assert!(
            traffic
                .configure_rewrites(&[first.clone(), second.clone()])
                .is_empty()
        );
        let proxy_port = traffic.start(0).unwrap().port;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let first_response = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/pick HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await
        });
        assert!(first_response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(first_response.ends_with("first"));
        let invalid = rewrite_group("bad", true, "/pick", json!({"responseStatus": 99}));
        let errors = traffic.configure_rewrites(&[invalid]);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].reason, "invalidResponseStatus");
        // The previous groups stay active after an invalid save.
        let still_first = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/pick HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await
        });
        assert!(still_first.ends_with("first"));
        // Disabling the group makes the request go upstream instead.
        let disabled = rewrite_group(
            "first",
            false,
            "/pick",
            json!({"mock": {"status": 200, "body": "first"}}),
        );
        assert!(traffic.configure_rewrites(&[disabled]).is_empty());
        let upstream = runtime.block_on(async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(origin_reply(
                listener,
                b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nupstream",
            ));
            let response = proxy_request(
                proxy_port,
                format!(
                    "GET http://127.0.0.1:{origin_port}/pick HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
            let seen = origin.await.unwrap();
            (response, seen)
        });
        assert!(upstream.0.ends_with("upstream"));
        assert!(upstream.1.starts_with("GET /pick"));
        let rows = traffic.snapshot(0).rows.unwrap();
        assert!(rows.first().unwrap().rewrite.is_none());
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rewrite_replaces_compressed_response_body_uncompressed() {
        use std::io::Write as _;
        let dir = temp_dir("rw-compressed");
        let traffic = Traffic::new(&dir);
        let errors = traffic.configure_rewrites(&[rewrite_group(
            "plain",
            true,
            "/gzip",
            json!({"responseBody": "plain"}),
        )]);
        assert!(errors.is_empty());
        let proxy_port = traffic.start(0).unwrap().port;
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(b"compressed").unwrap();
        let compressed = gzip.finish().unwrap();
        let mut origin_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            compressed.len()
        )
        .into_bytes();
        origin_response.extend_from_slice(&compressed);
        let response = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                let origin_port = listener.local_addr().unwrap().port();
                let origin = tokio::spawn(async move {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let _ = read_origin_request(&mut stream).await;
                    stream.write_all(&origin_response).await.unwrap();
                    let _ = stream.flush().await;
                });
                let response = proxy_request(
                    proxy_port,
                    format!(
                        "GET http://127.0.0.1:{origin_port}/gzip HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
                    ),
                )
                .await;
                origin.await.unwrap();
                response
            });
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(!response.contains("Content-Encoding"));
        assert!(response.contains("Content-Length: 5\r\n"));
        assert!(response.ends_with("plain"));
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn send_request_replays_edited_get_and_leaves_the_original_unchanged() {
        let dir = temp_dir("compose-replay");
        let traffic = Traffic::new(&dir);
        let (origin_port, origin) = std_origin_reply(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        );
        let har = sample_har(json!([{
            "startedDateTime": "2000-01-01T00:00:00.000Z",
            "time": 3,
            "request": {
                "method": "GET",
                "url": format!("http://127.0.0.1:{origin_port}/original"),
                "httpVersion": "HTTP/1.1",
                "headers": [
                    {"name": "Host", "value": format!("127.0.0.1:{origin_port}")},
                    {"name": "X-Keep", "value": "original"},
                    {"name": "X-Drop", "value": "gone"},
                    {"name": "Accept-Encoding", "value": "gzip"}
                ],
                "bodySize": 0
            },
            "response": {"status": 200}
        }]));
        assert_eq!(traffic.import_har(&har), Ok(1));
        let before = traffic.detail(1).unwrap();
        let draft = traffic.replay_request(1).expect("replay draft");
        assert_eq!(draft.source_id, Some(1));
        assert_eq!(draft.kind.as_deref(), Some("replay"));
        assert!(
            draft
                .headers
                .iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("host")
                    && !name.eq_ignore_ascii_case("accept-encoding"))
        );
        let id = traffic
            .send_request(ReplayRequest {
                method: "get".into(),
                url: format!("http://127.0.0.1:{origin_port}/edited?x=1"),
                headers: vec![
                    ("X-Keep".into(), "one".into()),
                    ("X-New".into(), "added".into()),
                    ("x-keep".into(), "two".into()),
                ],
                body: String::new(),
                source_id: Some(1),
                kind: Some("replay".into()),
            })
            .unwrap();
        assert_eq!(id, 2);
        let request_text = origin.join().unwrap();
        let after = traffic.detail(1).unwrap();
        let response_text = traffic.detail(2).unwrap();
        assert_eq!(before.summary.url, after.summary.url);
        assert_eq!(before.request.text, after.request.text);
        assert_eq!(
            serde_json::to_value(&before.request.headers).unwrap(),
            serde_json::to_value(&after.request.headers).unwrap()
        );
        assert!(request_text.starts_with("GET /edited?x=1 HTTP/1.1\r\n"));
        assert!(request_text.contains("X-Keep: one\r\nX-New: added\r\nx-keep: two\r\n"));
        assert!(!request_text.contains("X-Drop"));
        assert!(request_text.contains("Host: 127.0.0.1:"));
        assert!(!request_text.contains("Accept-Encoding"));
        assert_eq!(response_text.summary.status, Some(200));
        assert_eq!(response_text.response.text, "ok");
        assert_eq!(
            response_text.summary.origin,
            Some(RequestOrigin {
                kind: "replay".into(),
                source_id: Some(1)
            })
        );
        let request_headers: Vec<(String, String)> = response_text
            .request
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        assert_eq!(
            request_headers[0].0, "Host",
            "captured request keeps the generated Host first"
        );
        assert_eq!(
            request_headers[1..],
            [
                ("X-Keep".into(), "one".into()),
                ("X-New".into(), "added".into()),
                ("x-keep".into(), "two".into()),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn send_request_composes_a_post_with_a_utf8_body_and_byte_content_length() {
        let dir = temp_dir("compose-post");
        let traffic = Traffic::new(&dir);
        let (origin_port, origin) = std_origin_reply(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        );
        let id = traffic
            .send_request(ReplayRequest {
                method: "post".into(),
                url: format!("http://127.0.0.1:{origin_port}/submit"),
                headers: vec![
                    ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                    ("X-Multi".into(), "a".into()),
                    ("x-multi".into(), "b".into()),
                ],
                body: "héllo".into(),
                source_id: None,
                kind: Some("compose".into()),
            })
            .unwrap();
        let seen = origin.join().unwrap();
        let detail = traffic.detail(id).unwrap();
        assert!(seen.starts_with("POST /submit HTTP/1.1\r\n"));
        assert!(seen.contains("Content-Length: 6\r\n"));
        assert!(seen.ends_with("héllo"));
        assert_eq!(detail.request.text, "héllo");
        assert_eq!(detail.summary.origin.as_ref().unwrap().kind, "compose");
        assert_eq!(detail.summary.origin.as_ref().unwrap().source_id, None);
        assert_eq!(detail.summary.status, Some(200));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn send_request_validates_url_method_headers_and_records_timeouts() {
        let dir = temp_dir("compose-errors");
        let traffic = Traffic::new(&dir);
        for (request, code) in [
            (
                ReplayRequest {
                    url: "ftp://example.test/a".into(),
                    ..ReplayRequest::default()
                },
                "invalidUrl",
            ),
            (
                ReplayRequest {
                    url: "https://".into(),
                    ..ReplayRequest::default()
                },
                "invalidUrl",
            ),
            (
                ReplayRequest {
                    method: "BAD METHOD".into(),
                    url: "http://127.0.0.1:9/".into(),
                    ..ReplayRequest::default()
                },
                "invalidMethod",
            ),
            (
                ReplayRequest {
                    url: "http://127.0.0.1:9/".into(),
                    headers: vec![("Bad Header".into(), "1".into())],
                    ..ReplayRequest::default()
                },
                "invalidHeader",
            ),
            (
                ReplayRequest {
                    url: "http://127.0.0.1:9/".into(),
                    headers: vec![("X-A".into(), "1\r\nInjected: yes".into())],
                    ..ReplayRequest::default()
                },
                "invalidHeader",
            ),
        ] {
            assert_eq!(traffic.send_request(request).err(), Some(code), "{code}");
        }
        let too_many: Vec<(String, String)> = (0..201)
            .map(|index| (format!("X-{index}"), "1".into()))
            .collect();
        assert_eq!(
            traffic
                .send_request(ReplayRequest {
                    url: "http://127.0.0.1:9/".into(),
                    headers: too_many,
                    ..ReplayRequest::default()
                })
                .err(),
            Some("tooManyHeaders")
        );
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        traffic.set_replay_timeout_ms(100);
        let id = traffic
            .send_request(ReplayRequest {
                url: format!("http://127.0.0.1:{port}/slow"),
                ..ReplayRequest::default()
            })
            .unwrap();
        let detail = traffic.detail(id).unwrap();
        assert_eq!(detail.summary.error.as_deref(), Some("replayTimeout"));
        assert_eq!(detail.summary.origin.as_ref().unwrap().kind, "compose");
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn raw_tunnel_echo(proxy_port: u16) -> (u16, Vec<u8>, Vec<u8>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let origin_port = listener.local_addr().unwrap().port();
            let origin = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 5];
                stream.read_exact(&mut buf).await.unwrap();
                stream.write_all(&buf).await.unwrap();
                let _ = stream.shutdown().await;
                buf.to_vec()
            });
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy_port))
                .await
                .unwrap();
            let connect = format!(
                "CONNECT 127.0.0.1:{origin_port} HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\n\r\n"
            );
            client.write_all(connect.as_bytes()).await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                client.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            assert!(head.starts_with(b"HTTP/1.1 200"));
            client.write_all(b"hello").await.unwrap();
            let mut echoed = [0u8; 5];
            client.read_exact(&mut echoed).await.unwrap();
            assert_eq!(&echoed, b"hello");
            (origin_port, origin.await.unwrap(), echoed.to_vec())
        })
    }

    fn wait_for_tunnel(traffic: &Traffic, tunneled: &str) -> Summary {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = traffic.snapshot(0);
            if let Some(row) = snapshot
                .rows
                .as_ref()
                .and_then(|rows| rows.first())
                .filter(|row| row.finished)
            {
                assert_eq!(row.method, "CONNECT");
                assert_eq!(row.tunneled.as_deref(), Some(tunneled));
                return row.clone();
            }
            assert!(Instant::now() < deadline, "tunnel was not recorded");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn bypass_hosts_tunnel_without_tls_interception() {
        let dir = temp_dir("bypass");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        // Changing the scope while running applies to the next connection.
        traffic.set_scope(CaptureScope {
            mode: scope::ScopeMode::All,
            target_hosts: Vec::new(),
            bypass_hosts: vec!["127.0.0.1".into()],
        });
        let (origin_port, origin_seen, echoed) = raw_tunnel_echo(status.port);
        assert_eq!(origin_seen, b"hello");
        assert_eq!(echoed, b"hello");
        let row = wait_for_tunnel(&traffic, "bypass");
        assert_eq!(row.host, "127.0.0.1");
        assert!(row.url.contains(&format!("127.0.0.1:{origin_port}")));
        let detail = traffic.detail(row.id).unwrap();
        assert!(detail.request.headers.is_empty());
        assert!(detail.response.headers.is_empty());
        assert!(detail.request.text.is_empty());
        assert!(detail.response.text.is_empty());
        assert!(detail.response.complete);
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn targeted_scope_tunnels_hosts_outside_the_target_list() {
        let dir = temp_dir("out-of-scope");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        traffic.set_scope(CaptureScope {
            mode: scope::ScopeMode::Targeted,
            target_hosts: vec!["api.test".into(), "127.0.0.1".into()],
            bypass_hosts: vec!["127.0.0.1".into()],
        });
        // A host in both lists is bypassed because bypass wins.
        let (_, origin_seen, _) = raw_tunnel_echo(status.port);
        assert_eq!(origin_seen, b"hello");
        let row = wait_for_tunnel(&traffic, "bypass");
        assert_eq!(row.host, "127.0.0.1");
        traffic.clear();
        traffic.set_scope(CaptureScope {
            mode: scope::ScopeMode::Targeted,
            target_hosts: vec!["api.test".into()],
            bypass_hosts: Vec::new(),
        });
        let (_, origin_seen, _) = raw_tunnel_echo(status.port);
        assert_eq!(origin_seen, b"hello");
        let row = wait_for_tunnel(&traffic, "outOfScope");
        assert_eq!(row.host, "127.0.0.1");
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_ports_show_active_connections_and_fade_after_close() {
        let dir = temp_dir("clients");
        let traffic = Traffic::new(&dir);
        let status = traffic.start(0).expect("proxy starts");
        let stream =
            std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, status.port)).expect("connect");
        let deadline = Instant::now() + Duration::from_secs(2);
        while traffic.client_ports(Duration::ZERO).is_empty() {
            assert!(
                Instant::now() < deadline,
                "client connection was not tracked"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(stream);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !traffic.client_ports(Duration::ZERO).is_empty() {
            assert!(Instant::now() < deadline, "closed client was not released");
            std::thread::sleep(Duration::from_millis(5));
        }
        traffic.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ai_flow_reads_are_scoped_masked_and_recorded() {
        let dir = temp_dir("ai-flow");
        let traffic = Traffic::new(&dir);
        let har = sample_har(json!([{
            "startedDateTime": "2026-01-02T03:04:05.000Z",
            "request": {
                "method": "POST",
                "url": "https://api.test/x?token=secret",
                "httpVersion": "HTTP/1.1",
                "headers": [{"name": "Authorization", "value": "Bearer x"}],
                "postData": {"text": "{\"password\":\"p\"}", "mimeType": "application/json"}
            },
            "response": {
                "status": 200,
                "statusText": "OK",
                "httpVersion": "HTTP/1.1",
                "headers": [{"name": "Content-Type", "value": "application/json"}],
                "content": {"size": 2, "mimeType": "application/json", "text": "{}"}
            }
        }]));
        assert_eq!(traffic.import_har(&har), Ok(1));
        let default = traffic.ai_flow(1, &ai::FlowRequest::default()).unwrap();
        assert_eq!(default["scopes"], json!(["metadata", "pathQuery"]));
        assert!(
            default["pathQuery"]["path"]
                .as_str()
                .unwrap()
                .contains("token=•••")
        );
        assert!(default.get("headers").is_none());
        assert_eq!(
            traffic.ai_flow(99, &ai::FlowRequest::default()),
            Err("notFound")
        );
        assert!(traffic.detail(1).unwrap().summary.ai_read.is_none());
        let scopes = vec!["metadata".to_owned(), "pathQuery".to_owned()];
        assert!(traffic.record_ai_read(1, &scopes, 1_234));
        assert!(!traffic.record_ai_read(99, &scopes, 1_234));
        let detail = traffic.detail(1).unwrap();
        let read = detail.summary.ai_read.expect("AI read mark");
        assert_eq!(read.at, 1_234);
        assert_eq!(read.scopes, scopes);
        let snapshot = traffic.snapshot(0);
        assert!(snapshot.rows.unwrap()[0].ai_read.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
