//! Local HTTP, HTTPS and WebSocket capture proxy for the connections page.
//!
//! The proxy listens on loopback only. HTTP requests are relayed in the clear;
//! a `CONNECT` tunnel is intercepted with a locally generated CA so that HTTPS
//! requests and responses can be shown in the interface. Nothing is persisted:
//! the history is a bounded in-memory list and every byte stays on this machine.
use rcgen::{
    BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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

/// The longest body preview kept for a request or response.
const PREVIEW_LIMIT: usize = 64 * 1024;
/// The longest body kept for a request or response, for saving it to a file.
const BODY_LIMIT: usize = 32 * 1024 * 1024;
/// The largest decoded body written to a file.
const DOWNLOAD_LIMIT: usize = 64 * 1024 * 1024;
/// The longest WebSocket frame kept, and how many frames one exchange keeps.
const FRAME_LIMIT: usize = 64 * 1024;
const MAX_FRAMES: usize = 200;
/// The number of exchanges kept in memory; older ones are dropped.
const MAX_ROWS: usize = 400;
/// A request or response header block larger than this is refused.
const HEAD_LIMIT: usize = 64 * 1024;
/// Bodies are relayed in chunks of this size.
const CHUNK: usize = 16 * 1024;
/// How long an upstream TLS handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The default port the proxy listens on when the page starts it. It avoids
/// the ports development servers and common proxies usually take.
pub const DEFAULT_PORT: u16 = 18765;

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
    pub ca_ready: bool,
    pub ca_trusted: bool,
    pub ca_error: Option<String>,
    pub error: Option<String>,
    pub count: usize,
    pub revision: u64,
    pub max_rows: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Summary>>,
}

#[derive(Clone, Serialize)]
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
pub struct Frame {
    pub time: u64,
    pub direction: String,
    pub kind: String,
    pub text: String,
    pub size: usize,
    pub truncated: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub summary: Summary,
    pub request: PayloadView,
    pub response: PayloadView,
    pub frames: Vec<Frame>,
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
    request: Payload,
    response: Payload,
    frames: Vec<Frame>,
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
        }
    }
    fn detail(&self) -> Detail {
        Detail {
            summary: self.summary(),
            request: self.request.view(),
            response: self.response.view(),
            frames: self.frames.clone(),
        }
    }
}

#[derive(Default)]
struct History {
    rows: VecDeque<Exchange>,
    next_id: u64,
    revision: u64,
    error: Option<String>,
}

struct Ca {
    issuer: Issuer<'static, KeyPair>,
    der: Vec<u8>,
    configs: Mutex<HashMap<String, Arc<ServerConfig>>>,
    provider: Arc<CryptoProvider>,
}

struct Inner {
    history: Mutex<History>,
    ca: Option<Ca>,
    ca_path: PathBuf,
    ca_error: Option<String>,
    client: Option<Arc<ClientConfig>>,
    live: Mutex<Option<Live>>,
}

struct Live {
    port: u16,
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
            }),
        }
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
        let listener = match std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => listener,
            Err(error) => {
                log::warn!(
                    "traffic proxy bind failed; port={port}; error={}",
                    error.kind()
                );
                return Err("portUnavailable");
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
        log::info!("traffic proxy started; address=127.0.0.1:{bound}");
        Ok(self.status())
    }

    pub fn stop(&self) -> Status {
        let live = self.inner.live.lock().unwrap().take();
        if let Some(mut live) = live {
            let port = live.port;
            if let Some(shutdown) = live.shutdown.take() {
                let _ = shutdown.send(());
            }
            if let Some(thread) = live.thread.take() {
                let _ = thread.join();
            }
            log::info!("traffic proxy stopped; port={port}");
        }
        self.status()
    }

    pub fn clear(&self) -> Status {
        {
            let mut history = self.inner.history.lock().unwrap();
            history.rows.clear();
            history.revision = history.revision.wrapping_add(1);
        }
        self.status()
    }

    pub fn status(&self) -> Status {
        let (count, revision) = {
            let history = self.inner.history.lock().unwrap();
            (history.rows.len(), history.revision)
        };
        self.inner.status_at(count, revision)
    }

    /// The history as of `since`; rows are sent only when it changed.
    pub fn snapshot(&self, since: u64) -> Snapshot {
        let (rows, count, revision) = {
            let history = self.inner.history.lock().unwrap();
            let revision = history.revision;
            let rows = (revision != since || since == 0 && !history.rows.is_empty())
                .then(|| history.rows.iter().rev().map(Exchange::summary).collect());
            (rows, history.rows.len(), revision)
        };
        Snapshot {
            status: self.inner.status_at(count, revision),
            rows,
        }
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

    /// The captured history as a HAR 1.2 document, oldest first.
    pub fn har(&self) -> serde_json::Value {
        let history = self.inner.history.lock().unwrap();
        let entries: Vec<_> = history.rows.iter().map(har_entry).collect();
        json!({
            "log": {
                "version": "1.2",
                "creator": {"name": "GoodGood", "version": env!("CARGO_PKG_VERSION")},
                "entries": entries,
            }
        })
    }

    /// The CA certificate as DER, for checking or installing it in the
    /// current user's root store. Reading the store is the caller's choice;
    /// nothing here writes to it.
    pub fn certificate_der(&self) -> Option<Vec<u8>> {
        self.inner.ca.as_ref().map(|ca| ca.der.clone())
    }
}

impl Inner {
    fn live_error(&self) -> Option<String> {
        let live = self.live.lock().unwrap();
        let live_error = live
            .as_ref()
            .and_then(|live| live.error.lock().unwrap().clone());
        drop(live);
        live_error.or_else(|| self.history.lock().unwrap().error.clone())
    }
    fn status_at(&self, count: usize, revision: u64) -> Status {
        let (running, port) = {
            let live = self.live.lock().unwrap();
            live.as_ref()
                .map_or((false, DEFAULT_PORT), |live| (true, live.port))
        };
        Status {
            running,
            port,
            address: format!("127.0.0.1:{port}"),
            ca_path: self.ca_path.to_string_lossy().into_owned(),
            ca_ready: self.ca.is_some(),
            ca_trusted: false,
            ca_error: self.ca_error.clone(),
            error: self.live_error(),
            count,
            revision,
            max_rows: MAX_ROWS,
        }
    }
    fn begin(&self, head: &RequestHead, url: &str, scheme: &str, peer: SocketAddr) -> u64 {
        let mut history = self.inner_history();
        history.next_id += 1;
        let id = history.next_id;
        let (host, path) = split_url(url);
        history.rows.push_back(Exchange {
            id,
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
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
            request: Payload {
                headers: head.headers.clone(),
                ..Payload::default()
            },
            response: Payload::default(),
            frames: Vec::new(),
        });
        while history.rows.len() > MAX_ROWS {
            history.rows.pop_front();
        }
        history.revision = history.revision.wrapping_add(1);
        let _ = scheme;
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

fn har_entry(row: &Exchange) -> serde_json::Value {
    let detail = row.detail();
    let request_headers = har_headers(&detail.request.headers);
    let response_headers = har_headers(&detail.response.headers);
    let query: Vec<_> = row
        .url
        .split_once('?')
        .map(|(_, query)| {
            query
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| {
                    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                    json!({"name": percent_decode(name), "value": percent_decode(value)})
                })
                .collect()
        })
        .unwrap_or_default();
    let request_mime = header_from(&detail.request.headers, "content-type");
    let response_mime = header_from(&detail.response.headers, "content-type")
        .or_else(|| (!row.content_type.is_empty()).then(|| row.content_type.clone()))
        .unwrap_or_default();
    let mut request = json!({
        "method": row.method,
        "url": row.url,
        "httpVersion": row.version,
        "headers": request_headers,
        "queryString": query,
        "cookies": har_cookies(&detail.request.headers, false),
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
            "cookies": har_cookies(&detail.response.headers, true),
            "content": content,
            "redirectURL": header_from(&detail.response.headers, "location").unwrap_or_default(),
            "headersSize": -1,
            "bodySize": detail.response.size,
        },
        "cache": {},
        "timings": {"send": 0.0, "wait": elapsed as f64, "receive": 0.0},
    });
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
                    "data": frame.text,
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
}

async fn serve_connection(stream: TcpStream, peer: SocketAddr, inner: Arc<Inner>) {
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
        let Some((host, port)) = split_host_port(&head.target, 443) else {
            let _ = write
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
            return;
        };
        if inner.server_config(&host).is_none() {
            record_tunnel_failure(&inner, &head, &host, port, peer, "tlsUnavailable");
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
        let authority = header_host(&host, port, 443);
        let buffered = read.into_inner().unsplit(write);
        let stream = buffered.into_inner();
        if let Err(error) =
            accept_tunnel(stream, host.clone(), authority, peer, inner.clone()).await
        {
            record_tunnel_failure(&inner, &head, &host, port, peer, error);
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
        },
    )
    .await;
}

async fn serve_https(
    stream: BufReader<tokio_rustls::server::TlsStream<TcpStream>>,
    authority: String,
    peer: SocketAddr,
    inner: Arc<Inner>,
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
        },
    )
    .await;
}

struct Target {
    peer: SocketAddr,
    fixed: Option<String>,
    scheme: &'static str,
    tls: bool,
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
) {
    let authority = header_host(host, port, 443);
    let url = format!("https://{authority}/");
    let id = inner.begin(head, &url, "https", peer);
    finish(inner, id, Some(error));
}

async fn accept_tunnel(
    stream: TcpStream,
    host: String,
    authority: String,
    peer: SocketAddr,
    inner: Arc<Inner>,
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
    serve_https(BufReader::new(tls), authority, peer, inner).await;
    Ok(())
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

async fn read_head_raw<R: AsyncBufRead + Unpin>(read: &mut R) -> Option<Vec<u8>> {
    let mut raw = Vec::new();
    loop {
        let before = raw.len();
        match read.read_until(b'\n', &mut raw).await {
            Ok(0) => {
                if before == 0 {
                    return None;
                }
                return None;
            }
            Ok(_) => {}
            Err(_) => return None,
        }
        if raw.len() > HEAD_LIMIT {
            return None;
        }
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
    let id = inner.begin(&head, &url, &request_scheme, target.peer);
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
    let mut reused = false;
    if websocket && !has_body {
        // Nothing to forward before the handshake: the request goes to the
        // dedicated upstream connection below.
    } else {
        let key = format!("{request_scheme}|{host}:{port}");
        if upstream.as_ref().is_some_and(|up| up.key == key) {
            reused = true;
        } else {
            *upstream = None;
            match connect_upstream(&host, port, target.tls, inner).await {
                Ok(up) => *upstream = Some(up),
                Err(code) => {
                    finish(inner, id, Some(code));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
            }
        }
        let Some(up) = upstream.as_mut() else {
            finish(inner, id, Some("upstreamUnavailable"));
            return write_simple_error(write, 502, "Bad Gateway").await;
        };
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
        if body_result.is_err() {
            *upstream = None;
            finish(inner, id, Some("bodyRelayFailed"));
            return false;
        }
        let _ = inner.row_mut(id, |row| {
            row.request.complete = true;
            row.request.ended = true;
        });
    }
    let up_for_response = if websocket {
        let key = format!("{request_scheme}|{host}:{port}");
        drop(upstream.take());
        match connect_upstream(&host, port, target.tls, inner).await {
            Ok(up) => {
                let mut up = up;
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
                    finish(inner, id, Some("upstreamWriteFailed"));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
                let _ = key;
                Some(up)
            }
            Err(code) => {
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
    let mut retry = reused && !has_body;
    let response = loop {
        let raw = match read_head_raw(&mut up.reader).await {
            Some(raw) => raw,
            None if retry => {
                // The origin closed an idle kept-alive connection: open a
                // fresh one and send this body-less request again.
                retry = false;
                match connect_upstream(&host, port, target.tls, inner).await {
                    Ok(fresh) => up = fresh,
                    Err(code) => {
                        finish(inner, id, Some(code));
                        return write_simple_error(write, 502, "Bad Gateway").await;
                    }
                }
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
                    finish(inner, id, Some("upstreamWriteFailed"));
                    return write_simple_error(write, 502, "Bad Gateway").await;
                }
                continue;
            }
            None => {
                finish(inner, id, Some("upstreamClosed"));
                return write_simple_error(write, 502, "Bad Gateway").await;
            }
        };
        let Ok(response) = parse_response_head(&raw) else {
            finish(inner, id, Some("upstreamProtocol"));
            return write_simple_error(write, 502, "Bad Gateway").await;
        };
        if response.status == 101 {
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
    let _ = inner.row_mut(id, |row| {
        row.status = Some(status);
        row.reason = response.reason.clone();
        row.response_version = response.version.clone();
        row.content_type = content_type.clone();
        row.response.headers = response.headers.clone();
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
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
    let body_result = if no_body {
        Ok(())
    } else if response_chunked {
        relay_chunked_from(&mut up.reader, write, inner, id, true).await
    } else if let Some(length) = response_length {
        relay_exact_from(&mut up.reader, write, length, inner, id, true).await
    } else {
        relay_to_end(&mut up.reader, write, inner, id).await
    };
    let error = body_result.err().map(|_| "responseRelayFailed");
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

async fn connect_upstream(
    host: &str,
    port: u16,
    tls: bool,
    inner: &Arc<Inner>,
) -> Result<Upstream, &'static str> {
    let key = format!("{}|{host}:{port}", if tls { "https" } else { "http" });
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| "upstreamTimeout")?
        .map_err(|_| "upstreamUnavailable")?;
    let _ = stream.set_nodelay(true);
    let stream: AsyncStream = if tls {
        let config = inner.client.as_ref().ok_or("rootsUnavailable")?.clone();
        let connector = TlsConnector::from(config);
        let name = ServerName::try_from(host.to_owned()).map_err(|_| "upstreamName")?;
        let tls_stream = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, stream))
            .await
            .map_err(|_| "upstreamTimeout")?
            .map_err(|_| "upstreamTls")?;
        Box::new(tls_stream)
    } else {
        Box::new(stream)
    };
    Ok(Upstream {
        key,
        reader: BufReader::new(stream),
    })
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
    let mut buf = vec![0u8; CHUNK];
    let mut remaining = length;
    while remaining > 0 {
        let want = remaining.min(CHUNK as u64) as usize;
        let n = read.read(&mut buf[..want]).await?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short body"));
        }
        write.write_all(&buf[..n]).await?;
        if let (Some(inner), Some((id, response))) = (inner, target) {
            let _ = inner.row_mut(id, |row| {
                if response {
                    row.response.append(&buf[..n]);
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
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = read.read_until(b'\n', &mut line).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "chunk missing",
            ));
        }
        write.write_all(&line).await?;
        let size = parse_chunk_size(&line)?;
        if size == 0 {
            loop {
                line.clear();
                let n = read.read_until(b'\n', &mut line).await?;
                if n == 0 {
                    break;
                }
                write.write_all(&line).await?;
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
        read.read_exact(&mut ending).await?;
        write.write_all(&ending).await?;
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
        let n = read.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        write.write_all(&buf[..n]).await?;
        let _ = inner.row_mut(id, |row| row.response.append(&buf[..n]));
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

fn finish(inner: &Arc<Inner>, id: u64, error: Option<&str>) {
    let _ = inner.row_mut(id, |row| {
        row.request.ended = true;
        row.response.ended = true;
        row.request.complete = true;
        row.response.complete = true;
        row.finished = true;
        if let Some(error) = error {
            row.error.get_or_insert_with(|| error.to_owned());
        }
        row.elapsed_ms = Some(row.started.elapsed().as_millis() as u64);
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
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = read
            .read(&mut buf)
            .await
            .map_err(|_| "websocketRelayFailed")?;
        if n == 0 {
            return Ok(());
        }
        write
            .write_all(&buf[..n])
            .await
            .map_err(|_| "websocketRelayFailed")?;
        parser.feed(&buf[..n], |frame| {
            let _ = inner.row_mut(id, |row| {
                if row.frames.len() < MAX_FRAMES {
                    row.frames.push(frame);
                }
            });
        });
    }
}

struct WsParser {
    direction: &'static str,
    buffer: Vec<u8>,
    fragmented: Option<(String, Vec<u8>, usize)>,
}

impl WsParser {
    fn new(direction: &'static str) -> Self {
        Self {
            direction,
            buffer: Vec::new(),
            fragmented: None,
        }
    }
    fn feed(&mut self, data: &[u8], mut emit: impl FnMut(Frame)) {
        self.buffer.extend_from_slice(data);
        while let Some(frame) = self.next_frame() {
            if let Some(frame) = frame {
                emit(frame);
            }
        }
    }
    fn next_frame(&mut self) -> Option<Option<Frame>> {
        let buffer = &self.buffer;
        if buffer.len() < 2 {
            return None;
        }
        let first = buffer[0];
        let second = buffer[1];
        let fin = first & 0x80 != 0;
        let opcode = first & 0x0f;
        let masked = second & 0x80 != 0;
        let mut length = (second & 0x7f) as usize;
        let mut offset = 2;
        if length == 126 {
            if buffer.len() < 4 {
                return None;
            }
            length = u16::from_be_bytes([buffer[2], buffer[3]]) as usize;
            offset = 4;
        } else if length == 127 {
            if buffer.len() < 10 {
                return None;
            }
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&buffer[2..10]);
            length = u64::from_be_bytes(bytes).try_into().ok()?;
            offset = 10;
        }
        let mask = if masked {
            if buffer.len() < offset + 4 {
                return None;
            }
            let mask = [
                buffer[offset],
                buffer[offset + 1],
                buffer[offset + 2],
                buffer[offset + 3],
            ];
            offset += 4;
            Some(mask)
        } else {
            None
        };
        if buffer.len() < offset + length {
            return None;
        }
        let payload = buffer[offset..offset + length].to_vec();
        let rest = buffer[offset + length..].to_vec();
        self.buffer = rest;
        let data = if let Some(mask) = mask {
            let mut data = payload;
            for (index, byte) in data.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
            data
        } else {
            payload
        };
        let kind = match opcode {
            0x0 => "CONTINUATION",
            0x1 => "TEXT",
            0x2 => "BINARY",
            0x8 => "CLOSE",
            0x9 => "PING",
            0xa => "PONG",
            _ => return Some(None),
        };
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if opcode == 0x0 {
            if let Some((frag_kind, mut frag_data, size)) = self.fragmented.take() {
                frag_data.extend_from_slice(&data);
                let total = size + data.len();
                let mut frame = Frame {
                    time,
                    direction: self.direction.into(),
                    kind: frag_kind.clone(),
                    text: String::new(),
                    size: total,
                    truncated: total > FRAME_LIMIT,
                };
                if frag_kind == "TEXT" {
                    let shown = &frag_data[..frag_data.len().min(FRAME_LIMIT)];
                    frame.text = String::from_utf8_lossy(shown).into_owned();
                }
                if !fin {
                    self.fragmented = Some((frag_kind, frag_data, total));
                }
                return Some(Some(frame));
            }
            return Some(None);
        }
        if opcode == 0x1 || opcode == 0x2 {
            if !fin {
                let kind = if opcode == 0x1 { "TEXT" } else { "BINARY" }.to_owned();
                let size = data.len();
                let mut shown = data;
                shown.truncate(FRAME_LIMIT);
                self.fragmented = Some((kind, shown, size));
                return Some(None);
            }
            let shown = &data[..data.len().min(FRAME_LIMIT)];
            let text = if opcode == 0x1 {
                String::from_utf8_lossy(shown).into_owned()
            } else {
                String::new()
            };
            return Some(Some(Frame {
                time,
                direction: self.direction.into(),
                kind: if opcode == 0x1 { "TEXT" } else { "BINARY" }.into(),
                text,
                size: data.len(),
                truncated: data.len() > FRAME_LIMIT,
            }));
        }
        let text = match kind {
            "CLOSE" => {
                if data.len() >= 2 {
                    let code = u16::from_be_bytes([data[0], data[1]]);
                    let reason = String::from_utf8_lossy(&data[2..]).into_owned();
                    format!("{code} {reason}").trim().to_owned()
                } else {
                    String::new()
                }
            }
            "PING" | "PONG" => String::new(),
            _ => String::new(),
        };
        Some(Some(Frame {
            time,
            direction: self.direction.into(),
            kind: kind.into(),
            text,
            size: data.len(),
            truncated: false,
        }))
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
        assert_eq!(parse_port(" 18765 "), Some(18765));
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
        assert_eq!(port(json!(18765)), Some(18765));
        assert_eq!(port(json!(65535)), Some(65535));
        assert_eq!(port(json!("8080")), Some(8080));
        assert_eq!(port(json!(" 18765 ")), Some(18765));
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
            frames: vec![Frame {
                time: 1_700_000_000_000,
                direction: "sent".into(),
                kind: "TEXT".into(),
                text: "hi".into(),
                size: 2,
                truncated: false,
            }],
        };
        let value = har_entry(&row);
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
                "GET http://127.0.0.1:{origin_port}/hello?x=1 HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
            );
            client.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            let seen = origin.await.unwrap();
            (seen, String::from_utf8_lossy(&response).into_owned())
        });
        assert!(captured.0.starts_with("GET /hello?x=1 HTTP/1.1"));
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
                assert!(detail.summary.url.ends_with("/hello?x=1"));
                assert_eq!(detail.response.text, "hello");
                let har = traffic.har();
                let entry = &har["log"]["entries"][0];
                assert_eq!(entry["request"]["queryString"][0]["name"], "x");
                assert_eq!(entry["request"]["queryString"][0]["value"], "1");
                assert_eq!(entry["response"]["status"], 200);
                assert_eq!(entry["response"]["statusText"], "OK");
                assert_eq!(entry["response"]["content"]["text"], "hello");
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
    fn a_busy_port_is_reported_and_the_proxy_keeps_stopped() {
        let dir = temp_dir("busy");
        let traffic = Traffic::new(&dir);
        let occupied = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();
        assert_eq!(traffic.start(port).err(), Some("portUnavailable"));
        assert!(!traffic.status().running);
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
}
