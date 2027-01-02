//! AI access in the host: the pipe this instance answers AI clients on while
//! the preference is on, what it answers from, the state the settings page
//! shows, and the bridge an AI client starts (`goodgood --mcp`). The
//! questions, answers and MCP itself are `goodgood_app::automation`'s; the
//! pipe is `goodgood_service::user_pipe`.
//!
//! The pipe exists only while AI access is on. Answering reads the latest
//! sample and the history files: it never samples again, wakes the interface
//! or touches a disk's details.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use goodgood_app::automation::actions::{
    self as action_rules, Context as ActionContext, CurrentAffinity, ProposalStore, Rejected,
    Switches,
};
use goodgood_app::automation::answers::{self, Sources};
use goodgood_app::automation::format::{local_offset, now_ms};
use goodgood_app::automation::mcp;
use goodgood_app::automation::protocol::{
    self, AccessStatus, ActionPriority, DecisionOutcome, LastAccess, PROTOCOL, ProcessAction,
    ProposalCreated, ProposalState, ProposalStatus, Query, RecentAccess, Refusal, Reply, Request,
    TargetIdentity,
};
use goodgood_app::traffic::ai::{DEFAULT_SCOPES, FlowRequest, TrafficScope};
use goodgood_core::Snapshot;
use goodgood_core::actions::{
    self as core_actions, ActionError, AffinityMask, Priority as CorePriority,
};
use goodgood_core::services::ServiceInfo;
use goodgood_core::startup::StartupItem;
use goodgood_service::user_pipe;
use serde_json::Value;

use crate::native_runtime::Host;

/// How long a bridge waits while the instance answers another client.
const BUSY_WAIT: Duration = Duration::from_secs(10);
/// How long a bridge waits for an answer: a year of history takes seconds.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// How often the bridge asks whether the user has answered.
const ACTION_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// How long past the proposal's TTL the bridge waits for one last answer.
const ACTION_WAIT_GRACE: Duration = Duration::from_secs(2);
/// How many recent queries the settings page lists.
const RECENT_ACCESS_LIMIT: usize = 20;

/// Which traffic scopes AI clients may read and which they get by default.
#[derive(Clone)]
struct TrafficPolicy {
    read: bool,
    scopes: Vec<String>,
}

static TRAFFIC_POLICY: Mutex<TrafficPolicy> = Mutex::new(TrafficPolicy {
    read: true,
    scopes: Vec::new(),
});

fn normalized_traffic_scopes(scopes: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for scope in scopes {
        let Some(scope) = TrafficScope::from_key(scope.trim()) else {
            continue;
        };
        let key = scope.key().to_owned();
        if !out.contains(&key) {
            out.push(key);
        }
    }
    if out.is_empty() {
        out = DEFAULT_SCOPES
            .iter()
            .map(|scope| scope.key().to_owned())
            .collect();
    }
    out
}

/// Applies the AI access switch for captured traffic and the scopes enabled
/// in the settings page. An empty scope list falls back to metadata and path.
pub(crate) fn set_traffic_access(read: bool, scopes: Vec<String>) {
    let scopes = normalized_traffic_scopes(scopes);
    *TRAFFIC_POLICY
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = TrafficPolicy { read, scopes };
}

fn traffic_policy() -> TrafficPolicy {
    let policy = TRAFFIC_POLICY
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    TrafficPolicy {
        read: policy.read,
        scopes: if policy.scopes.is_empty() {
            normalized_traffic_scopes(Vec::new())
        } else {
            policy.scopes.clone()
        },
    }
}

struct Server {
    stopper: user_pipe::Stopper,
    thread: JoinHandle<()>,
}

struct State {
    server: Option<Server>,
    /// Why the pipe could not be opened or stopped answering.
    failure: Option<u32>,
    last: Option<LastAccess>,
    /// Recent queries, newest first: time, client, tool and outcome only.
    recent: Vec<RecentAccess>,
}

static STATE: Mutex<State> = Mutex::new(State {
    server: None,
    failure: None,
    last: None,
    recent: Vec::new(),
});

struct ActionPolicy {
    switches: Switches,
    protected: Vec<String>,
}

static ACTION_POLICY: Mutex<ActionPolicy> = Mutex::new(ActionPolicy {
    switches: Switches {
        ai_access: false,
        process_settings: false,
        terminate: false,
    },
    protected: Vec::new(),
});

static PROPOSALS: Mutex<ProposalStore> = Mutex::new(ProposalStore::new());
static NEXT_PROPOSAL: AtomicU64 = AtomicU64::new(1);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Opens the pipe or closes it, as the preference says. Opening again after
/// a failure tries again.
pub(crate) fn apply(host: &Host, on: bool) {
    {
        let mut policy = ACTION_POLICY.lock().unwrap_or_else(|e| e.into_inner());
        policy.switches.ai_access = on;
    }
    if !on {
        PROPOSALS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_pending();
    }
    let mut state = state();
    if on {
        if state
            .server
            .as_ref()
            .is_some_and(|server| !server.thread.is_finished())
        {
            return;
        }
        match start(host) {
            Ok(server) => {
                state.server = Some(server);
                state.failure = None;
                log::info!("AI access: listening");
            }
            Err(code) => {
                state.server = None;
                state.failure = Some(code);
                log::warn!("AI access: the pipe could not be opened; error={code}");
            }
        }
    } else {
        state.failure = None;
        let Some(server) = state.server.take() else {
            return;
        };
        server.stopper.stop();
        // The thread notes its last answer under the same lock.
        drop(state);
        let _ = server.thread.join();
        log::info!("AI access: stopped");
    }
}

/// Stops answering at exit, without waiting for an answer in progress.
pub(crate) fn shutdown() {
    if let Some(server) = state().server.as_ref() {
        server.stopper.stop();
    }
}

/// Keeps the process action switches the settings page shows in step with
/// the host, and the names the user asked to keep out of AI actions.
pub(crate) fn set_action_switches(process_settings: bool, terminate: bool, protected: Vec<String>) {
    let mut policy = ACTION_POLICY.lock().unwrap_or_else(|e| e.into_inner());
    policy.switches.process_settings = process_settings;
    policy.switches.terminate = terminate;
    policy.protected = protected
        .into_iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .take(100)
        .collect();
}

/// Records the user's acceptance or rejection of a proposal. A late or
/// unknown decision is ignored; the outcome tells the dialog what happened.
pub(crate) fn decide(id: &str, accepted: bool) -> DecisionOutcome {
    let now = now_ms();
    let outcome = PROPOSALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .decide(id, accepted, now);
    if matches!(
        outcome,
        DecisionOutcome::Approved | DecisionOutcome::Declined
    ) {
        log::info!("AI access: process action proposal decided; accepted={accepted}");
    }
    outcome
}

/// What the settings page shows.
pub(crate) fn status(host: &Host) -> AccessStatus {
    let state = state();
    let program = std::env::current_exe().unwrap_or_default();
    AccessStatus {
        listening: state
            .server
            .as_ref()
            .is_some_and(|server| !server.thread.is_finished()),
        failure: state.failure,
        program: program.to_string_lossy().into_owned(),
        args: arguments(&host.config().identifier),
        last: state.last.clone(),
        recent: state.recent.clone(),
    }
}

/// The identifier the running program uses when none was given: the
/// development profile's for a development build, the manifest's otherwise.
fn default_identifier() -> String {
    if cfg!(debug_assertions) {
        goodgood_app::config::development_identifier(env!("CARGO_MANIFEST_DIR"))
    } else {
        goodgood_app::config::identifier().to_owned()
    }
}

/// What an AI client is to pass to the running program: `--mcp`, and the
/// identifier where it is not the program's own.
fn arguments(identifier: &str) -> Vec<String> {
    let mut args = vec!["--mcp".to_owned()];
    if identifier != default_identifier() {
        args.extend(["--identifier".to_owned(), identifier.to_owned()]);
    }
    args
}

fn start(host: &Host) -> Result<Server, u32> {
    let name = user_pipe::name(&host.config().identifier)?;
    let listener = user_pipe::Listener::open(&name)?;
    let stopper = listener.stopper();
    let sources = HostSources {
        host: host.clone(),
        folders: user_folders(),
        client: Mutex::new(None),
    };
    let thread = std::thread::Builder::new()
        .name("goodgood-ai-access".into())
        .spawn(move || {
            let served = listener.serve(protocol::MAX_REQUEST, |request, bridge| {
                respond(&sources, request, bridge)
            });
            if let Err(code) = served {
                log::warn!("AI access: the pipe stopped answering; error={code}");
                state().failure = Some(code);
            }
        })
        .map_err(|_| 8u32)?;
    Ok(Server { stopper, thread })
}

fn encode_reply(reply: Reply) -> Vec<u8> {
    match serde_json::to_vec(&reply) {
        Ok(bytes) if bytes.len() <= protocol::MAX_REPLY => bytes,
        _ => serde_json::to_vec(&Reply::refused(
            Refusal::Invalid,
            "The answer is too long. Ask for fewer rows or a shorter range.",
        ))
        .unwrap_or_default(),
    }
}

fn respond(sources: &HostSources, request: &[u8], bridge: user_pipe::Client) -> Vec<u8> {
    let reply = match protocol::read_request(request) {
        Err(reply) => reply,
        Ok(request) => {
            let now = now_ms();
            let mut audit = None;
            let reply = match &request.query {
                Query::ProposeAction {
                    pid,
                    action,
                    reason,
                } => propose(sources, *pid, action, reason, bridge, now),
                Query::ActionStatus { id } => action_status(id, now),
                query if query.reads_traffic() => {
                    let (reply, read) = traffic_reply(sources, query);
                    audit = read;
                    reply
                }
                query => match answers::answer(query, sources) {
                    Ok(answer) => Reply::Answer(answer),
                    Err((reason, message)) => Reply::refused(reason, message),
                },
            };
            let client = sources.client(bridge);
            let ok = matches!(&reply, Reply::Answer(_));
            let tool = request.query.tool_name();
            let (flow_id, flow_time, scopes) = match audit {
                Some((flow_id, flow_time, scopes)) => (Some(flow_id), flow_time, scopes),
                None => (None, None, Vec::new()),
            };
            {
                let mut state = state();
                state.last = Some(LastAccess {
                    at: now,
                    client: client.clone(),
                });
                if let Some(tool) = tool {
                    state.recent.insert(
                        0,
                        RecentAccess {
                            at: now,
                            client,
                            tool: tool.to_owned(),
                            ok,
                            flow_id,
                            flow_time,
                            scopes,
                        },
                    );
                    state.recent.truncate(RECENT_ACCESS_LIMIT);
                }
            }
            reply
        }
    };
    encode_reply(reply)
}

/// Answers a query that reads captured traffic under the AI access traffic
/// switch and scope settings. The audit tuple carries the flow and scopes
/// when the query was a flow read.
type TrafficAudit = Option<(u64, Option<u64>, Vec<String>)>;

fn traffic_reply(sources: &dyn Sources, query: &Query) -> (Reply, TrafficAudit) {
    let policy = traffic_policy();
    if !policy.read {
        return (
            Reply::refused(
                Refusal::Unavailable,
                "Captured traffic reading is turned off in GoodGood's AI access settings.",
            ),
            None,
        );
    }
    let Query::TrafficFlow {
        id,
        scopes,
        include_sensitive,
        offset,
        limit,
        max_chars,
    } = query
    else {
        let reply = match answers::answer(query, sources) {
            Ok(answer) => Reply::Answer(answer),
            Err((reason, message)) => Reply::refused(reason, message),
        };
        return (reply, None);
    };
    let effective: Vec<String> = if scopes.is_empty() {
        policy.scopes.clone()
    } else {
        scopes.iter().map(|scope| scope.key().to_owned()).collect()
    };
    let disabled: Vec<&str> = effective
        .iter()
        .filter(|scope| !policy.scopes.contains(scope))
        .map(String::as_str)
        .collect();
    if !disabled.is_empty() {
        return (
            Reply::refused(
                Refusal::Invalid,
                format!(
                    "These traffic scopes are not enabled in GoodGood's AI access settings: {}.",
                    disabled.join(", ")
                ),
            ),
            Some((*id, None, effective)),
        );
    }
    let resolved: Vec<TrafficScope> = effective
        .iter()
        .filter_map(|scope| TrafficScope::from_key(scope))
        .collect();
    match sources.traffic_flow(
        *id,
        &resolved,
        *include_sensitive,
        *offset,
        *limit,
        *max_chars,
    ) {
        Ok(answer) => {
            let flow_time = answer["time"].as_u64();
            (Reply::Answer(answer), Some((*id, flow_time, effective)))
        }
        Err((reason, message)) => (
            Reply::refused(reason, message),
            Some((*id, None, effective)),
        ),
    }
}

fn refusal(rejected: Rejected) -> Reply {
    Reply::refused(
        if rejected.unavailable {
            Refusal::Unavailable
        } else {
            Refusal::Invalid
        },
        rejected.message,
    )
}

fn next_proposal_id(now: i64) -> String {
    let sequence = NEXT_PROPOSAL.fetch_add(1, Ordering::Relaxed);
    format!("{now:x}-{sequence:x}")
}

fn propose(
    sources: &HostSources,
    pid: u32,
    action: &ProcessAction,
    reason: &str,
    bridge: user_pipe::Client,
    now: i64,
) -> Reply {
    let Some(snapshot) = sources.snapshot() else {
        return Reply::refused(
            Refusal::Unavailable,
            "GoodGood has not taken its first sample yet. Try again shortly.",
        );
    };
    if !answers::bridge_listed(&snapshot, bridge.pid, bridge.started) {
        return Reply::refused(
            Refusal::Unavailable,
            "GoodGood's latest sample does not include the AI bridge process yet. Try again shortly.",
        );
    }
    let (switches, protected) = {
        let policy = ACTION_POLICY.lock().unwrap_or_else(|e| e.into_inner());
        (policy.switches, policy.protected.clone())
    };
    let client = answers::client_of_bridge(&snapshot, bridge.pid, bridge.started);
    let context = ActionContext {
        snapshot: &snapshot,
        switches: &switches,
        protected: &protected,
        host_pid: std::process::id(),
        bridge_pid: bridge.pid,
        client_pid: client.as_ref().map(|(pid, _)| *pid),
        client_name: client.as_ref().map(|(_, name)| name.clone()),
    };
    let mut prepared = match action_rules::prepare(pid, action.clone(), reason, &context) {
        Ok(prepared) => prepared,
        Err(rejected) => return refusal(rejected),
    };
    if matches!(prepared.action, ProcessAction::Affinity { .. })
        && let Ok(read) =
            core_actions::read_affinity(prepared.target.pid, prepared.target.create_time)
    {
        prepared.current_affinity = Some(CurrentAffinity {
            group: read.current.group,
            mask: read.current.mask,
        });
    }
    let prompt = {
        let mut store = PROPOSALS.lock().unwrap_or_else(|e| e.into_inner());
        match store.propose(prepared, now, next_proposal_id(now)) {
            Ok(prompt) => prompt,
            Err(rejected) => return refusal(rejected),
        }
    };
    if sources.host.emit("ai-access-proposal", &prompt).is_err() {
        log::warn!("AI access: proposal event could not be sent");
    }
    let created = ProposalCreated {
        id: prompt.id,
        expires_in_ms: prompt.expires_in_ms,
    };
    Reply::Answer(serde_json::to_value(created).unwrap_or(Value::Null))
}

fn action_status(id: &str, now: i64) -> Reply {
    let status = PROPOSALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .status(id, now);
    let Some(status) = status else {
        return Reply::refused(
            Refusal::Invalid,
            "No process action proposal with that id was found.",
        );
    };
    match serde_json::to_value(status) {
        Ok(value) => Reply::Answer(value),
        Err(_) => Reply::refused(Refusal::Invalid, "The proposal status could not be read."),
    }
}

/// The folders whose names give the user's account away, longest first.
fn user_folders() -> Vec<(String, &'static str)> {
    let mut folders: Vec<(String, &'static str)> = ["LOCALAPPDATA", "APPDATA", "USERPROFILE"]
        .into_iter()
        .filter_map(|variable| {
            let folder = std::env::var(variable).ok()?;
            (!folder.trim().is_empty()).then_some((folder, variable))
        })
        .collect();
    folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
    folders
}

struct HostSources {
    host: Host,
    folders: Vec<(String, &'static str)>,
    /// The bridge last asking and the client that started it.
    client: Mutex<Option<(u32, i64, String)>>,
}

impl HostSources {
    fn client(&self, bridge: user_pipe::Client) -> Option<String> {
        let snapshot = self.snapshot()?;
        let mut known = self.client.lock().unwrap_or_else(|e| e.into_inner());
        cached_client(&mut known, &snapshot, bridge.pid, bridge.started)
    }
}

/// The client that started the bridge `bridge`, which started at `started`
/// as it connected. None, for the settings page's general name, unless the
/// cache or the sample holds that very process: either may still hold an
/// earlier one of the same PID.
fn cached_client(
    known: &mut Option<(u32, i64, String)>,
    snapshot: &Snapshot,
    bridge: u32,
    started: Option<i64>,
) -> Option<String> {
    let started = started.filter(|at| *at > 0)?;
    if let Some((pid, birth, name)) = known.as_ref()
        && (*pid, *birth) == (bridge, started)
    {
        return Some(name.clone());
    }
    let listed = snapshot.processes.iter().find(|p| p.pid == bridge)?;
    if listed.create_time != started {
        return None;
    }
    let name = answers::client_of(snapshot, bridge)?;
    *known = Some((bridge, started, name.clone()));
    Some(name)
}

impl Sources for HostSources {
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        let latest = self.host.try_state::<crate::Latest>()?;
        latest.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn history(&self, read: &mut dyn FnMut(&Path)) {
        // The history functions take the core's per-file read locks; the
        // folder itself stays where it is for the life of the instance.
        let Some(dir) = self.host.try_state::<crate::HistoryDir>() else {
            return;
        };
        if dir.0.is_dir() {
            read(&dir.0);
        }
    }

    fn recording(&self) -> bool {
        self.host
            .try_state::<crate::settings::SettingsStore>()
            .is_some_and(|store| store.get().history)
    }

    fn services(&self) -> Result<Vec<ServiceInfo>, String> {
        let Some(state) = self.host.try_state::<crate::AppState>() else {
            return Err("The list of Windows services could not be read.".to_owned());
        };
        state
            .services
            .list()
            .map_err(|_| "The list of Windows services could not be read.".to_owned())
    }

    fn startup(&self) -> Vec<StartupItem> {
        self.host
            .try_state::<crate::AppState>()
            .map(|state| goodgood_core::startup::list(&state.meta))
            .unwrap_or_default()
    }

    fn traffic_report(&self) -> Option<Value> {
        let state = self.host.try_state::<crate::AppState>()?;
        let options = self
            .host
            .try_state::<crate::settings::SettingsStore>()
            .map(|store| {
                let settings = store.get();
                goodgood_app::traffic::DiagnosisOptions {
                    known_services: settings.traffic_known_services,
                    rules: settings.traffic_rules,
                    thresholds: goodgood_app::traffic::DiagnosisThresholds::default(),
                }
            })
            .unwrap_or_default();
        Some(
            state
                .traffic
                .diagnosis_document(&options, self.now().max(0) as u64),
        )
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn offset_at(&self, ms: i64) -> i32 {
        local_offset(ms)
    }

    fn folders(&self) -> &[(String, &'static str)] {
        &self.folders
    }

    fn traffic_flow(
        &self,
        id: u64,
        scopes: &[TrafficScope],
        include_sensitive: bool,
        offset: usize,
        limit: usize,
        max_chars: usize,
    ) -> Result<Value, answers::Refused> {
        let state = self.host.try_state::<crate::AppState>().ok_or_else(|| {
            (
                Refusal::Unavailable,
                "The traffic capture is not available.".to_owned(),
            )
        })?;
        let request = FlowRequest {
            scopes: scopes.to_vec(),
            include_sensitive,
            offset,
            limit,
            max_chars,
        };
        let value = state
            .traffic
            .ai_flow(id, &request)
            .map_err(|code| match code {
                "notFound" => (
                    Refusal::Invalid,
                    "No captured flow with that id is in memory; it may have been dropped or the capture cleared."
                        .to_owned(),
                ),
                _ => (
                    Refusal::Invalid,
                    "The captured flow could not be read.".to_owned(),
                ),
            })?;
        let keys: Vec<String> = scopes.iter().map(|scope| scope.key().to_owned()).collect();
        state
            .traffic
            .record_ai_read(id, &keys, self.now().max(0) as u64);
        Ok(value)
    }
}

/// The flag that asks for the stdio MCP bridge.
fn asked(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|arg| arg == "--mcp")
}

/// `goodgood --mcp`: the bridge an AI client starts, speaking MCP on standard
/// input and output and asking the running GoodGood. It neither elevates nor
/// becomes an instance, and writes nothing but MCP to standard output.
pub(crate) fn run_mode(identifier: &str) -> Option<i32> {
    if !asked(std::env::args().skip(1)) {
        return None;
    }
    // A client that starts the bridge again as soon as the installer ends it
    // would keep the installer from replacing this file (GitHub issue 699).
    let input = std::io::stdin().lock();
    let output = std::io::stdout().lock();
    let error = std::io::stderr().lock();
    Some(serve_bridge_with(identifier, input, output, error, |id| {
        crate::updater::update_underway(id)
    }))
}

fn serve_bridge_with(
    identifier: &str,
    input: impl BufRead,
    mut output: impl Write,
    mut error: impl Write,
    underway: impl FnOnce(&str) -> bool,
) -> i32 {
    if underway(identifier) {
        let _ = writeln!(
            error,
            "goodgood --mcp: GoodGood is being updated; connect again once the update is done"
        );
        return 1;
    }
    let name = match user_pipe::name(identifier) {
        Ok(name) => name,
        Err(code) => {
            let _ = writeln!(
                error,
                "goodgood --mcp: the pipe could not be named (error {code})"
            );
            return 1;
        }
    };
    let mut bridge = Bridge {
        identifier: identifier.to_owned(),
        name,
    };
    match mcp::serve(input, &mut output, &mut bridge) {
        Ok(()) => 0,
        Err(error_value) => {
            let _ = writeln!(error, "{}", bridge_failure(&error_value));
            1
        }
    }
}

fn bridge_failure(error: &std::io::Error) -> String {
    format!(
        "goodgood --mcp: stdio: {}",
        goodgood_core::diagnostics::io(error)
    )
}

struct Bridge {
    identifier: String,
    name: String,
}

enum Asked {
    Answer(Value),
    Refused(String),
}

const VERSION_MISMATCH: &str = "GoodGood answered in a form this program cannot read: the two are different versions. Restart GoodGood.";

impl Bridge {
    fn request(&self, query: &Query) -> Result<Asked, String> {
        let request = serde_json::to_vec(&Request {
            protocol: PROTOCOL,
            query: query.clone(),
        })
        .map_err(|e| e.to_string())?;
        let response = user_pipe::ask_with_server(
            &self.name,
            &request,
            protocol::MAX_REPLY,
            BUSY_WAIT,
            ANSWER_TIMEOUT,
        )
        .map_err(|code| unreachable_reason(code, crate::instance::is_running(&self.identifier)))?;
        // The pipe server must be this GoodGood executable before any answer,
        // in particular an approved action, is accepted from it.
        if !response.server.is_this_program() {
            return Err(unreachable_reason(
                5,
                crate::instance::is_running(&self.identifier),
            ));
        }
        match serde_json::from_slice(&response.reply) {
            Ok(Reply::Answer(answer)) => Ok(Asked::Answer(answer)),
            Ok(Reply::Refused { message, .. }) => Ok(Asked::Refused(message)),
            Err(_) => Err(VERSION_MISMATCH.to_owned()),
        }
    }

    fn propose_action(
        &self,
        pid: u32,
        action: &ProcessAction,
        reason: &str,
    ) -> Result<Value, String> {
        let elevated = goodgood_core::privilege::is_elevated();
        bridge_proposal(
            pid,
            action,
            reason,
            elevated,
            &mut |query| self.request(query),
            &mut verify_target,
            &mut execute_action,
            &mut Instant::now,
            &mut |duration| std::thread::sleep(duration),
        )
    }
}

impl mcp::Backend for Bridge {
    fn ask(&mut self, query: &Query) -> Result<Value, String> {
        if let Query::ProposeAction {
            pid,
            action,
            reason,
        } = query
        {
            return self.propose_action(*pid, action, reason);
        }
        match self.request(query)? {
            Asked::Answer(answer) => Ok(answer),
            Asked::Refused(message) => Err(message),
        }
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn offset_at(&self, ms: i64) -> i32 {
        local_offset(ms)
    }
}

fn proposal_result(
    id: Option<&str>,
    status: &str,
    approved: bool,
    pid: u32,
    action: &ProcessAction,
    reason: Option<&str>,
    message: Option<&str>,
) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("status".into(), serde_json::json!(status));
    out.insert("approved".into(), serde_json::json!(approved));
    if let Some(id) = id {
        out.insert("id".into(), serde_json::json!(id));
    }
    out.insert("pid".into(), serde_json::json!(pid));
    out.insert(
        "action".into(),
        serde_json::to_value(action).unwrap_or(Value::Null),
    );
    if let Some(reason) = reason.filter(|reason| !reason.is_empty()) {
        out.insert("reason".into(), serde_json::json!(reason));
    }
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        out.insert("message".into(), serde_json::json!(message));
    }
    Value::Object(out)
}

/// Asks GoodGood to show a confirmation dialog, waits for the user's answer,
/// checks the target again and runs the action with this bridge's rights.
/// The closures keep the pipe, the verification and the action mockable.
#[allow(clippy::too_many_arguments)]
fn bridge_proposal(
    pid: u32,
    action: &ProcessAction,
    reason: &str,
    elevated: bool,
    ask: &mut dyn FnMut(&Query) -> Result<Asked, String>,
    verify: &mut dyn FnMut(&TargetIdentity) -> Result<(), String>,
    execute: &mut dyn FnMut(&TargetIdentity, &ProcessAction) -> Result<String, String>,
    now: &mut dyn FnMut() -> Instant,
    sleep: &mut dyn FnMut(Duration),
) -> Result<Value, String> {
    if elevated {
        return Ok(proposal_result(
            None,
            "refused",
            false,
            pid,
            action,
            Some(
                "The --mcp bridge is running with administrator rights, so process actions are refused.",
            ),
            None,
        ));
    }
    let created = match ask(&Query::ProposeAction {
        pid,
        action: action.clone(),
        reason: reason.to_owned(),
    })? {
        Asked::Refused(message) => {
            return Ok(proposal_result(
                None,
                "refused",
                false,
                pid,
                action,
                Some(&message),
                None,
            ));
        }
        Asked::Answer(value) => serde_json::from_value::<ProposalCreated>(value)
            .map_err(|_| VERSION_MISMATCH.to_owned())?,
    };
    let wait_ms = created.expires_in_ms.clamp(1_000, 120_000);
    let deadline = now() + Duration::from_millis(wait_ms) + ACTION_WAIT_GRACE;
    loop {
        match ask(&Query::ActionStatus {
            id: created.id.clone(),
        })? {
            Asked::Refused(message) => {
                return Ok(proposal_result(
                    Some(&created.id),
                    "expired",
                    false,
                    pid,
                    action,
                    Some(&message),
                    None,
                ));
            }
            Asked::Answer(value) => {
                let status = serde_json::from_value::<ProposalStatus>(value)
                    .map_err(|_| VERSION_MISMATCH.to_owned())?;
                match status.status {
                    ProposalState::Pending => {
                        let at = now();
                        if at >= deadline {
                            return Ok(proposal_result(
                                Some(&created.id),
                                "expired",
                                false,
                                pid,
                                action,
                                Some("The confirmation expired before the user answered."),
                                None,
                            ));
                        }
                        sleep(ACTION_POLL_INTERVAL.min(deadline.saturating_duration_since(at)));
                    }
                    ProposalState::Approved => {
                        // `Bridge::request` verified that the pipe server that
                        // answered is this GoodGood executable before returning
                        // the approval, so only GoodGood can approve here.
                        let (Some(approved_action), Some(target)) = (status.action, status.target)
                        else {
                            return Err("GoodGood approved the action without its target details."
                                .to_owned());
                        };
                        if approved_action != *action {
                            return Ok(proposal_result(
                                Some(&created.id),
                                "failed",
                                true,
                                pid,
                                action,
                                Some("GoodGood approved a different action than was proposed."),
                                None,
                            ));
                        }
                        if let Err(reason) = verify(&target) {
                            return Ok(proposal_result(
                                Some(&created.id),
                                "failed",
                                true,
                                target.pid,
                                &approved_action,
                                Some(&reason),
                                None,
                            ));
                        }
                        return match execute(&target, &approved_action) {
                            Ok(message) => Ok(proposal_result(
                                Some(&created.id),
                                "done",
                                true,
                                target.pid,
                                &approved_action,
                                None,
                                Some(&message),
                            )),
                            Err(reason) => Ok(proposal_result(
                                Some(&created.id),
                                "failed",
                                true,
                                target.pid,
                                &approved_action,
                                Some(&reason),
                                None,
                            )),
                        };
                    }
                    ProposalState::Declined => {
                        return Ok(proposal_result(
                            Some(&created.id),
                            "declined",
                            false,
                            pid,
                            action,
                            Some("The user declined the action."),
                            None,
                        ));
                    }
                    ProposalState::Expired => {
                        return Ok(proposal_result(
                            Some(&created.id),
                            "expired",
                            false,
                            pid,
                            action,
                            Some("The confirmation expired before the user answered."),
                            None,
                        ));
                    }
                }
            }
        }
    }
}

fn same_path(a: &str, b: &str) -> bool {
    user_pipe::same_program_path(a, b)
}

/// Compares a fresh read of the process with the snapshot the user approved:
/// the path must be the same file and the target must not run elevated.
fn check_target_identity(
    target: &TargetIdentity,
    actual_path: &str,
    elevated: Option<bool>,
) -> Result<(), String> {
    if !same_path(actual_path, &target.path) {
        return Err("The process file changed since the action was proposed.".to_owned());
    }
    if elevated != Some(false) {
        return Err(
            "The process may run with administrator rights, so the action was refused.".to_owned(),
        );
    }
    Ok(())
}

/// Checks the instance again by PID, start time and path, and refuses a
/// target that may run elevated. Nothing is changed here.
fn verify_target(target: &TargetIdentity) -> Result<(), String> {
    let actual = core_actions::process_identity(target.pid, target.create_time).map_err(
        |error| match error {
            ActionError::NotFound => {
                "The process has already exited or its process ID was reused.".to_owned()
            }
            ActionError::AccessDenied => {
                "The process could not be opened for verification.".to_owned()
            }
            _ => "The process could not be verified.".to_owned(),
        },
    )?;
    check_target_identity(target, &actual.path, actual.elevated)
}

fn priority_from_action(priority: ActionPriority) -> CorePriority {
    match priority {
        ActionPriority::Idle => CorePriority::Idle,
        ActionPriority::BelowNormal => CorePriority::BelowNormal,
        ActionPriority::Normal => CorePriority::Normal,
        ActionPriority::AboveNormal => CorePriority::AboveNormal,
        ActionPriority::High => CorePriority::High,
    }
}

fn priority_name(priority: CorePriority) -> &'static str {
    match priority {
        CorePriority::Idle => "idle",
        CorePriority::BelowNormal => "belowNormal",
        CorePriority::Normal => "normal",
        CorePriority::AboveNormal => "aboveNormal",
        CorePriority::High => "high",
        CorePriority::Realtime => "realtime",
    }
}

fn action_error_text(error: &ActionError) -> String {
    match error {
        ActionError::AccessDenied => {
            "Access was denied; the process may require administrator rights.".to_owned()
        }
        ActionError::NotFound => {
            "The process has already exited or its process ID was reused.".to_owned()
        }
        ActionError::Critical => {
            "The process is critical to Windows, so it was not ended.".to_owned()
        }
        ActionError::CriticalityUnknown => {
            "GoodGood could not check whether the process is critical to Windows.".to_owned()
        }
        ActionError::Refused => "The operation was refused by policy.".to_owned(),
        ActionError::ServiceOutdated | ActionError::StillSuspended => {
            "The operation was refused.".to_owned()
        }
        ActionError::Unsupported => {
            "The processor affinity is not supported for this process or processor group."
                .to_owned()
        }
        ActionError::Os(_) => "Windows refused the operation.".to_owned(),
    }
}

/// Runs one approved action with the bridge's own (non-elevated) rights.
fn execute_action(target: &TargetIdentity, action: &ProcessAction) -> Result<String, String> {
    let pid = target.pid;
    let create_time = target.create_time;
    match action {
        ProcessAction::EfficiencyMode { enabled } => {
            core_actions::set_efficiency_mode(pid, create_time, *enabled)
                .map(|_| {
                    if *enabled {
                        "Efficiency mode turned on.".to_owned()
                    } else {
                        "Efficiency mode turned off.".to_owned()
                    }
                })
                .map_err(|error| action_error_text(&error))
        }
        ProcessAction::Priority { priority } => {
            core_actions::set_priority(pid, create_time, priority_from_action(*priority))
                .map(|actual| format!("Priority set to {}.", priority_name(actual)))
                .map_err(|error| action_error_text(&error))
        }
        ProcessAction::Affinity { group, mask } => core_actions::set_affinity(
            pid,
            create_time,
            AffinityMask {
                group: *group,
                mask: *mask,
            },
        )
        .map(|_| "Processor affinity set.".to_owned())
        .map_err(|error| action_error_text(&error)),
        ProcessAction::Terminate => core_actions::terminate(pid, create_time, false)
            .map(|_| "The process was ended.".to_owned())
            .map_err(|error| action_error_text(&error)),
    }
}

/// Why the instance could not be asked, for the model to tell the user.
fn unreachable_reason(code: u32, running: bool) -> String {
    match code {
        2 if running => {
            "AI access is turned off in GoodGood. Turn it on in GoodGood under Settings > AI access, then try again.".to_owned()
        }
        2 => "GoodGood is not running. Start GoodGood, then try again.".to_owned(),
        121 | 231 | 1460 => "GoodGood is busy answering another request. Try again.".to_owned(),
        5 | 109 | 232 | 233 => "GoodGood did not answer: it accepts only programs of the same Windows user and the same GoodGood executable that are not sandboxed. Start the AI client as that user, outside any sandbox, using GoodGood's own program.".to_owned(),
        code => format!("GoodGood could not be reached (system error {code})."),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::RwLock;
    use std::sync::atomic::{AtomicU32, Ordering};

    use goodgood_app::automation::mcp::Backend as _;
    use goodgood_core::Snapshot;
    use goodgood_core::hardware::Hardware;
    use goodgood_core::process::ProcessRow;
    use goodgood_core::system::SystemStats;
    use serde_json::{Value, json};

    use super::*;
    use crate::native_runtime::Host;
    use goodgood_app::automation::protocol::PROPOSAL_TTL_MS;

    const NOW: i64 = 1_796_365_925_000;

    static NEXT: AtomicU32 = AtomicU32::new(0);
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_identifier() -> String {
        format!(
            "dev.goodgood.taskmanager.test.ai.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    fn sample(processes: Vec<ProcessRow>) -> Snapshot {
        Snapshot {
            seq: 0,
            timestamp: NOW,
            system: SystemStats::default(),
            hardware: Hardware::default(),
            processes,
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        }
    }

    fn snapshot() -> Arc<Snapshot> {
        let mut value = sample(Vec::new());
        value.system = SystemStats {
            cpu: 12.5,
            mem_used: 8 << 30,
            mem_total: 16 << 30,
            ..Default::default()
        };
        Arc::new(value)
    }

    fn test_host(
        identifier: &str,
        snapshot: Option<Arc<Snapshot>>,
        history: bool,
    ) -> (Host, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-ai-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("history")).unwrap();
        let store = crate::settings::SettingsStore::load(dir.join("settings.json"));
        store.update(|s| s.history = history).unwrap();
        let host = Host::new(identifier.to_owned());
        host.manage(crate::Latest(RwLock::new(snapshot)));
        host.manage(crate::HistoryDir(dir.join("history")));
        host.manage(store);
        (host, dir)
    }

    fn reset_state() {
        let mut state = state();
        state.server = None;
        state.failure = None;
        state.last = None;
        state.recent.clear();
        let mut policy = ACTION_POLICY.lock().unwrap_or_else(|e| e.into_inner());
        policy.switches = Switches::default();
        policy.protected.clear();
        set_traffic_access(true, Vec::new());
        *PROPOSALS.lock().unwrap_or_else(|e| e.into_inner()) = ProposalStore::new();
    }

    fn pipe_ask(name: &str, request: &[u8]) -> Vec<u8> {
        user_pipe::ask(
            name,
            request,
            protocol::MAX_REPLY,
            Duration::from_secs(2),
            Duration::from_secs(5),
        )
        .unwrap()
    }

    fn call(name: &str, arguments: Value, id: u32) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        })
    }

    #[test]
    fn the_bridge_is_asked_for_by_mcp_only() {
        let args = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
        assert!(asked(args(&["--mcp"])));
        assert!(asked(args(&["--identifier", "x", "--mcp"])));
        assert!(!asked(args(&["--hidden"])));
        assert!(!asked(args(&["--mcp2"])));
    }

    #[test]
    fn a_client_is_told_the_program_and_its_arguments() {
        let default = default_identifier();
        assert_eq!(arguments(&default), ["--mcp"]);
        assert_eq!(
            arguments("dev.goodgood.taskmanager.test.x"),
            ["--mcp", "--identifier", "dev.goodgood.taskmanager.test.x"]
        );
    }

    #[test]
    fn an_answer_over_the_limit_is_refused_as_too_long() {
        let reply = encode_reply(Reply::Answer(json!("x".repeat(protocol::MAX_REPLY))));
        let refused: Reply = serde_json::from_slice(&reply).unwrap();
        let (reason, message) = match refused {
            Reply::Refused { reason, message } => (reason, message),
            other => panic!("{other:?}"),
        };
        assert_eq!(reason, Refusal::Invalid);
        assert!(message.contains("too long"));
    }

    #[test]
    fn the_host_answers_on_its_pipe_and_stops_with_the_preference() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_state();
        let identifier = test_identifier();
        let (host, dir) = test_host(&identifier, Some(snapshot()), true);
        apply(&host, true);
        let status = super::status(&host);
        assert!(status.listening, "failure={:?}", status.failure);
        assert_eq!(status.failure, None);
        assert_eq!(status.args, arguments(&identifier));
        assert_eq!(
            status.program,
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        );
        let name = user_pipe::name(&identifier).unwrap();
        let request = Request {
            protocol: PROTOCOL,
            query: Query::Overview,
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        let reply: Reply = serde_json::from_slice(&pipe_ask(&name, &bytes)).unwrap();
        let answer = match reply {
            Reply::Answer(answer) => answer,
            other => panic!("{other:?}"),
        };
        assert_eq!(answer["cpu"]["usagePercent"], 12.5);
        assert_eq!(answer["history"]["recording"], true);
        let status = super::status(&host);
        let last = status.last.expect("last access");
        assert!(last.at > 0);

        // The history folder the host registered is what history reads.
        let history = Request {
            protocol: PROTOCOL,
            query: Query::HistoryMetrics { from: 1, to: 1000 },
        };
        let bytes = serde_json::to_vec(&history).unwrap();
        let reply: Reply = serde_json::from_slice(&pipe_ask(&name, &bytes)).unwrap();
        let answer = match reply {
            Reply::Answer(answer) => answer,
            other => panic!("{other:?}"),
        };
        assert_eq!(answer["metrics"].as_array().unwrap().len(), 14);

        // A malformed request is refused; another protocol is told so first.
        let reply: Reply = serde_json::from_slice(&pipe_ask(&name, b"not json")).unwrap();
        assert!(matches!(
            reply,
            Reply::Refused {
                reason: Refusal::Invalid,
                ..
            }
        ));
        let reply: Reply = serde_json::from_slice(&pipe_ask(
            &name,
            br#"{"protocol":99,"query":{"kind":"overview"}}"#,
        ))
        .unwrap();
        assert!(matches!(
            reply,
            Reply::Refused {
                reason: Refusal::Protocol,
                ..
            }
        ));

        apply(&host, false);
        assert!(!super::status(&host).listening);
        assert_eq!(super::status(&host).failure, None);
        assert_eq!(
            user_pipe::ask(
                &name,
                b"{}",
                protocol::MAX_REPLY,
                Duration::from_millis(100),
                Duration::from_secs(1)
            ),
            Err(2)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pipe_that_cannot_open_reports_its_error_code_and_retries() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_state();
        let identifier = test_identifier();
        let name = user_pipe::name(&identifier).unwrap();
        let blocker = user_pipe::Listener::open(&name).unwrap();
        let (host, dir) = test_host(&identifier, None, false);
        apply(&host, true);
        let status = super::status(&host);
        assert!(!status.listening);
        assert!(status.failure.is_some(), "{status:?}");
        // Without a sample, an answer asks for one rather than inventing it.
        apply(&host, false);
        assert_eq!(super::status(&host).failure, None);
        drop(blocker);
        apply(&host, true);
        assert!(super::status(&host).listening);
        let request = Request {
            protocol: PROTOCOL,
            query: Query::Overview,
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        let reply: Reply = serde_json::from_slice(&pipe_ask(&name, &bytes)).unwrap();
        let (reason, message) = match reply {
            Reply::Refused { reason, message } => (reason, message),
            other => panic!("{other:?}"),
        };
        assert_eq!(reason, Refusal::Unavailable);
        assert!(message.contains("first sample"));
        apply(&host, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_client_is_named_only_for_the_bridge_that_asks() {
        let row = |pid, ppid, started, name: &str| ProcessRow {
            pid,
            ppid,
            create_time: started,
            name: name.into(),
            ..Default::default()
        };
        let earlier = sample(vec![
            row(10, 0, 1, "Contoso.exe"),
            row(20, 10, 2, "goodgood.exe"),
        ]);
        let mut cache = None;
        assert_eq!(
            cached_client(&mut cache, &earlier, 20, Some(2)).as_deref(),
            Some("Contoso.exe")
        );
        // Another bridge of the PID, before a sample shows it: neither the
        // cache nor the earlier sample names its client.
        assert_eq!(cached_client(&mut cache, &earlier, 20, Some(4)), None);
        // Nor any bridge whose start could not be read.
        assert_eq!(cached_client(&mut cache, &earlier, 20, None), None);
        assert_eq!(cached_client(&mut cache, &earlier, 20, Some(0)), None);
        let later = sample(vec![
            row(11, 0, 3, "Contoso2.exe"),
            row(20, 11, 4, "goodgood.exe"),
        ]);
        assert_eq!(
            cached_client(&mut cache, &later, 20, Some(4)).as_deref(),
            Some("Contoso2.exe")
        );
        // The bridge the cache holds is named whatever the sample shows.
        assert_eq!(
            cached_client(&mut cache, &sample(Vec::new()), 20, Some(4)).as_deref(),
            Some("Contoso2.exe")
        );
    }

    #[test]
    fn the_bridge_speaks_mcp_to_the_running_server() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_state();
        let identifier = test_identifier();
        let (host, dir) = test_host(&identifier, Some(snapshot()), true);
        apply(&host, true);
        assert!(super::status(&host).listening);
        let input = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call("get_overview", json!({}), 3),
            call("get_process", json!({"pid": 4}), 4),
        ]
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>();
        let mut output = Vec::new();
        let mut error = Vec::new();
        let code = serve_bridge_with(
            &identifier,
            input.as_bytes(),
            &mut output,
            &mut error,
            |_| false,
        );
        assert_eq!(code, 0);
        assert!(error.is_empty(), "{}", String::from_utf8_lossy(&error));
        // Standard output carries MCP messages only, one JSON value per line.
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "goodgood");
        assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 16);
        assert_eq!(lines[2]["result"]["isError"], false);
        let text = lines[2]["result"]["content"][0]["text"].as_str().unwrap();
        let overview: Value = serde_json::from_str(text).unwrap();
        assert_eq!(overview["cpu"]["usagePercent"], 12.5);
        assert_eq!(lines[3]["result"]["isError"], true);
        let text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No process 4"), "{text}");
        apply(&host, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bridge_tells_the_model_why_goodgood_did_not_answer() {
        let identifier = test_identifier();
        let input = format!("{}\n", call("get_overview", json!({}), 1));
        let ask = |identifier: &str| {
            let mut output = Vec::new();
            let mut error = Vec::new();
            let code = serve_bridge_with(
                identifier,
                input.as_bytes(),
                &mut output,
                &mut error,
                |_| false,
            );
            assert_eq!(code, 0);
            assert!(error.is_empty());
            let reply: Value = serde_json::from_slice(&output).unwrap();
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        // Nothing listens and no instance runs.
        assert!(ask(&identifier).starts_with("GoodGood is not running."));
        // An instance runs with AI access off. The single-instance mutex
        // belongs to another thread, as the running app's does.
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let held = identifier.clone();
        let holder = std::thread::spawn(move || {
            let owner = crate::instance::acquire(&held, &[]).unwrap();
            ready_tx.send(owner.is_some()).unwrap();
            done_rx.recv().unwrap();
            drop(owner);
        });
        assert!(ready_rx.recv().unwrap());
        assert!(ask(&identifier).starts_with("AI access is turned off in GoodGood."));
        done_tx.send(()).unwrap();
        holder.join().unwrap();

        for code in [121, 231, 1460] {
            assert!(
                unreachable_reason(code, false).starts_with("GoodGood is busy answering"),
                "{code}"
            );
        }
        for code in [5, 109, 232, 233] {
            assert!(
                unreachable_reason(code, false).contains("same Windows user"),
                "{code}"
            );
        }
        assert!(unreachable_reason(87, false).contains("system error 87"));
    }

    #[test]
    fn an_unreadable_answer_is_told_as_a_version_mismatch() {
        let name = format!(
            r"\\.\pipe\GoodGood.Automation.Test.bridge.{}",
            std::process::id()
        );
        let listener = user_pipe::Listener::open(&name).unwrap();
        let stopper = listener.stopper();
        let server = std::thread::spawn(move || listener.serve(1024, |_, _| b"not json".to_vec()));
        let mut bridge = Bridge {
            identifier: test_identifier(),
            name,
        };
        assert_eq!(
            bridge.ask(&Query::Overview).unwrap_err(),
            "GoodGood answered in a form this program cannot read: the two are different versions. Restart GoodGood."
        );
        stopper.stop();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn an_updating_bridge_exits_before_asking_and_keeps_stdout_clean() {
        let identifier = test_identifier();
        let input = format!("{}\n", call("get_overview", json!({}), 1));
        let mut output = Vec::new();
        let mut error = Vec::new();
        let code = serve_bridge_with(
            &identifier,
            input.as_bytes(),
            &mut output,
            &mut error,
            |_| true,
        );
        assert_eq!(code, 1);
        // Nothing was answered: stdout is empty rather than polluted.
        assert!(output.is_empty());
        let error = String::from_utf8(error).unwrap();
        assert!(error.contains("being updated"), "{error}");
    }

    #[test]
    fn bridge_failure_omits_io_payloads() {
        let error = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "ContosoPrivate");
        let detail = bridge_failure(&error);
        assert!(!detail.contains("ContosoPrivate"));
        assert!(detail.contains(&goodgood_core::diagnostics::io(&error)));
    }

    fn proposal_snapshot() -> Arc<Snapshot> {
        let row = |pid, ppid, created, name: &str, path: &str| ProcessRow {
            pid,
            ppid,
            create_time: created,
            name: name.into(),
            path: Some(path.into()),
            company: Some("Example Corp".into()),
            facts: goodgood_core::process::Facts {
                elevated: Some(false),
                ..Default::default()
            },
            session_id: 1,
            ..Default::default()
        };
        let mut bridge = row(
            200,
            300,
            2000,
            "goodgood.exe",
            r"C:\Program Files\GoodGood\goodgood.exe",
        );
        bridge.ppid = 300;
        let mut client = row(300, 100, 1000, "client.exe", r"C:\Apps\client.exe");
        client.description = Some("Example Client".into());
        let target = row(400, 300, 4000, "work.exe", r"C:\Apps\work.exe");
        let explorer = row(500, 100, 5000, "explorer.exe", r"C:\Windows\explorer.exe");
        Arc::new(sample(vec![bridge, client, target, explorer]))
    }

    fn decode_reply<T: serde::de::DeserializeOwned>(reply: &[u8]) -> Result<T, Reply> {
        match serde_json::from_slice::<Reply>(reply).unwrap() {
            Reply::Answer(value) => Ok(serde_json::from_value(value).unwrap()),
            refused => Err(refused),
        }
    }

    #[test]
    fn the_host_proposes_actions_and_records_the_users_decision() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_state();
        let identifier = test_identifier();
        let (host, dir) = test_host(&identifier, Some(proposal_snapshot()), false);
        let sources = HostSources {
            host: host.clone(),
            folders: Vec::new(),
            client: Mutex::new(None),
        };
        let bridge = user_pipe::Client {
            pid: 200,
            started: Some(2000),
        };
        let ask = |query: Query| -> Reply {
            let request = Request {
                protocol: PROTOCOL,
                query,
            };
            let bytes = serde_json::to_vec(&request).unwrap();
            serde_json::from_slice(&respond(&sources, &bytes, bridge)).unwrap()
        };
        // AI access on, but the action's own switch off: refused.
        ACTION_POLICY.lock().unwrap().switches.ai_access = true;
        let refused = match ask(Query::ProposeAction {
            pid: 400,
            action: ProcessAction::EfficiencyMode { enabled: true },
            reason: "save power".into(),
        }) {
            Reply::Refused { reason, message } => (reason, message),
            other => panic!("{other:?}"),
        };
        assert_eq!(refused.0, Refusal::Unavailable);
        assert!(refused.1.contains("process settings"));

        set_action_switches(true, false, Vec::new());
        let created: ProposalCreated = decode_reply(&respond(
            &sources,
            &serde_json::to_vec(&Request {
                protocol: PROTOCOL,
                query: Query::ProposeAction {
                    pid: 400,
                    action: ProcessAction::EfficiencyMode { enabled: true },
                    reason: "save\u{0007} power\n".into(),
                },
            })
            .unwrap(),
            bridge,
        ))
        .unwrap();
        assert_eq!(created.expires_in_ms, PROPOSAL_TTL_MS);
        // The dialog gets GoodGood's own values, with the AI reason cleaned.
        let event = host
            .drain()
            .into_iter()
            .find(|event| event.name == "ai-access-proposal")
            .expect("proposal event");
        let prompt: action_rules::ProposalPrompt = serde_json::from_value(event.value).unwrap();
        assert_eq!(prompt.id, created.id);
        assert_eq!(prompt.pid, 400);
        assert_eq!(prompt.name, "work.exe");
        assert_eq!(prompt.path, r"C:\Apps\work.exe");
        assert_eq!(prompt.publisher.as_deref(), Some("Example Corp"));
        assert_eq!(prompt.client.as_deref(), Some("Example Client"));
        assert_eq!(prompt.reason, "save power");
        assert_eq!(prompt.expires_in_ms, PROPOSAL_TTL_MS);
        assert!(prompt.expires_at > 0);
        assert_eq!(prompt.current_efficiency, Some(false));
        // The settings page keeps the tool and outcome, not the reason or args.
        let status = super::status(&host);
        assert_eq!(status.recent.len(), 2);
        assert_eq!(status.recent[0].tool, "propose_process_action");
        assert!(status.recent[0].ok);
        assert_eq!(status.recent[0].client.as_deref(), Some("Example Client"));
        assert!(!status.recent[1].ok);
        let serialized = serde_json::to_string(&status).unwrap();
        assert!(!serialized.contains("save power"));
        assert!(!serialized.contains("save\\u0007"));

        let pending: ProposalStatus = decode_reply(&respond(
            &sources,
            &serde_json::to_vec(&Request {
                protocol: PROTOCOL,
                query: Query::ActionStatus {
                    id: created.id.clone(),
                },
            })
            .unwrap(),
            bridge,
        ))
        .unwrap();
        assert_eq!(pending.status, ProposalState::Pending);
        assert!(pending.target.is_none());
        // The bridge's proposal status poll is not a tool call.
        assert_eq!(super::status(&host).recent.len(), 2);

        assert_eq!(
            decide(&created.id, false),
            goodgood_app::automation::protocol::DecisionOutcome::Declined
        );
        assert_eq!(
            decide(&created.id, true),
            goodgood_app::automation::protocol::DecisionOutcome::Declined
        );
        let declined: ProposalStatus = decode_reply(&respond(
            &sources,
            &serde_json::to_vec(&Request {
                protocol: PROTOCOL,
                query: Query::ActionStatus {
                    id: created.id.clone(),
                },
            })
            .unwrap(),
            bridge,
        ))
        .unwrap();
        assert_eq!(declined.status, ProposalState::Declined);
        assert!(declined.target.is_none());

        // Termination needs its own switch, then acceptance carries the
        // snapshot identity the bridge checks again.
        set_action_switches(true, true, Vec::new());
        let created: ProposalCreated = decode_reply(&respond(
            &sources,
            &serde_json::to_vec(&Request {
                protocol: PROTOCOL,
                query: Query::ProposeAction {
                    pid: 400,
                    action: ProcessAction::Terminate,
                    reason: "not responding".into(),
                },
            })
            .unwrap(),
            bridge,
        ))
        .unwrap();
        host.drain();
        assert_eq!(
            decide(&created.id, true),
            goodgood_app::automation::protocol::DecisionOutcome::Approved
        );
        let approved: ProposalStatus = decode_reply(&respond(
            &sources,
            &serde_json::to_vec(&Request {
                protocol: PROTOCOL,
                query: Query::ActionStatus {
                    id: created.id.clone(),
                },
            })
            .unwrap(),
            bridge,
        ))
        .unwrap();
        assert_eq!(approved.status, ProposalState::Approved);
        assert_eq!(approved.action, Some(ProcessAction::Terminate));
        let target = approved.target.unwrap();
        assert_eq!(target.pid, 400);
        assert_eq!(target.create_time, 4000);
        assert_eq!(target.path, r"C:\Apps\work.exe");

        // The requesting bridge, its client and protected targets are refused.
        for (pid, expected) in [
            (200, "bridge"),
            (300, "AI client"),
            (500, "protected Windows"),
        ] {
            let message = match ask(Query::ProposeAction {
                pid,
                action: ProcessAction::Terminate,
                reason: "test".into(),
            }) {
                Reply::Refused { message, .. } => message,
                other => panic!("{other:?}"),
            };
            assert!(message.contains(expected), "{pid}: {message}");
        }
        // End the pipe's instance before cleaning up the directory.
        apply(&host, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mock_proposal(
        elevated: bool,
        replies: Vec<Result<Asked, String>>,
        verify_error: Option<&str>,
        execute_error: Option<&str>,
    ) -> (Result<Value, String>, Vec<Query>, usize, usize, usize) {
        let mut replies = std::collections::VecDeque::from(replies);
        let mut asked = Vec::new();
        let mut sleeps = 0usize;
        let mut verified = 0usize;
        let mut executed = 0usize;
        let clock = std::cell::Cell::new(Duration::ZERO);
        let base = std::time::Instant::now();
        let result = bridge_proposal(
            400,
            &ProcessAction::Terminate,
            "stuck",
            elevated,
            &mut |query| {
                asked.push(query.clone());
                replies.pop_front().unwrap_or_else(|| {
                    Ok(Asked::Answer(
                        serde_json::to_value(ProposalStatus {
                            status: ProposalState::Pending,
                            action: None,
                            target: None,
                        })
                        .unwrap(),
                    ))
                })
            },
            &mut |_| {
                verified += 1;
                verify_error.map(str::to_owned).map_or(Ok(()), Err)
            },
            &mut |target, _| {
                assert_eq!(target.pid, 400);
                executed += 1;
                execute_error
                    .map(str::to_owned)
                    .map_or(Ok("The process was ended.".into()), Err)
            },
            &mut || base + clock.get(),
            &mut |duration| {
                sleeps += 1;
                clock.set(clock.get() + duration);
            },
        );
        (result, asked, sleeps, verified, executed)
    }

    fn target_identity() -> TargetIdentity {
        TargetIdentity {
            pid: 400,
            create_time: 4000,
            path: r"C:\Apps\work.exe".into(),
            name: "work.exe".into(),
        }
    }

    fn created_reply_with(id: &str, expires_in_ms: u64) -> Result<Asked, String> {
        Ok(Asked::Answer(
            serde_json::to_value(ProposalCreated {
                id: id.into(),
                expires_in_ms,
            })
            .unwrap(),
        ))
    }

    fn created_reply(id: &str) -> Result<Asked, String> {
        created_reply_with(id, PROPOSAL_TTL_MS)
    }

    fn status_reply(status: ProposalStatus) -> Result<Asked, String> {
        Ok(Asked::Answer(serde_json::to_value(status).unwrap()))
    }

    #[test]
    fn an_elevated_bridge_refuses_every_action_before_asking() {
        let (result, asked, ..) = mock_proposal(true, Vec::new(), None, None);
        let result = result.unwrap();
        assert_eq!(result["status"], "refused");
        assert_eq!(result["approved"], false);
        assert!(
            result["reason"]
                .as_str()
                .unwrap()
                .contains("administrator rights")
        );
        assert!(asked.is_empty());
    }

    #[test]
    fn the_bridge_waits_for_the_users_decision_and_executes_only_after_approval() {
        let pending = ProposalStatus {
            status: ProposalState::Pending,
            action: None,
            target: None,
        };
        // Declined: no verification or execution.
        let (result, asked, sleeps, verified, executed) = mock_proposal(
            false,
            vec![
                created_reply("p1"),
                status_reply(pending.clone()),
                status_reply(ProposalStatus {
                    status: ProposalState::Declined,
                    action: None,
                    target: None,
                }),
            ],
            None,
            None,
        );
        let result = result.unwrap();
        assert_eq!(result["status"], "declined");
        assert_eq!(result["approved"], false);
        assert_eq!(asked.len(), 3);
        assert_eq!(sleeps, 1);
        assert_eq!((verified, executed), (0, 0));
        assert_eq!(
            asked[0],
            Query::ProposeAction {
                pid: 400,
                action: ProcessAction::Terminate,
                reason: "stuck".into(),
            }
        );
        assert_eq!(asked[1], Query::ActionStatus { id: "p1".into() });

        // Expired by the host, and expired by the bridge's own deadline.
        let (result, ..) = mock_proposal(
            false,
            vec![
                created_reply("p2"),
                status_reply(ProposalStatus {
                    status: ProposalState::Expired,
                    action: None,
                    target: None,
                }),
            ],
            None,
            None,
        );
        assert_eq!(result.unwrap()["status"], "expired");
        let (result, _, sleeps, verified, executed) =
            mock_proposal(false, vec![created_reply_with("p3", 1_000)], None, None);
        let result = result.unwrap();
        assert_eq!(result["status"], "expired");
        assert_eq!(result["approved"], false);
        assert_eq!(verified + executed, 0);
        // The loop keeps asking until its deadline; each mock sleep advances it.
        assert!(sleeps > 0);

        // Accepted: verified, then executed once.
        let approved = ProposalStatus {
            status: ProposalState::Approved,
            action: Some(ProcessAction::Terminate),
            target: Some(target_identity()),
        };
        let (result, asked, _, verified, executed) = mock_proposal(
            false,
            vec![
                created_reply("p4"),
                status_reply(pending.clone()),
                status_reply(approved.clone()),
            ],
            None,
            None,
        );
        let result = result.unwrap();
        assert_eq!(result["status"], "done");
        assert_eq!(result["approved"], true);
        assert_eq!(result["message"], "The process was ended.");
        assert_eq!((verified, executed), (1, 1));
        assert_eq!(asked.len(), 3);

        // Refused by the host before any dialog.
        let (result, asked, ..) = mock_proposal(
            false,
            vec![Ok(Asked::Refused("switches are off".into()))],
            None,
            None,
        );
        let result = result.unwrap();
        assert_eq!(result["status"], "refused");
        assert_eq!(result["reason"], "switches are off");
        assert_eq!(asked.len(), 1);

        // A failed re-check or execution is reported as failed, approved.
        let (result, _, _, verified, executed) = mock_proposal(
            false,
            vec![created_reply("p5"), status_reply(approved.clone())],
            Some("The process file changed."),
            None,
        );
        let result = result.unwrap();
        assert_eq!(result["status"], "failed");
        assert_eq!(result["approved"], true);
        assert_eq!(result["reason"], "The process file changed.");
        assert_eq!((verified, executed), (1, 0));
        let (result, _, _, verified, executed) = mock_proposal(
            false,
            vec![created_reply("p6"), status_reply(approved)],
            None,
            Some("Access was denied."),
        );
        let result = result.unwrap();
        assert_eq!(result["status"], "failed");
        assert_eq!(result["approved"], true);
        assert_eq!(result["reason"], "Access was denied.");
        assert_eq!((verified, executed), (1, 1));

        // Transport errors stay errors (isError in MCP).
        let (result, ..) = mock_proposal(
            false,
            vec![Err("GoodGood is not running.".into())],
            None,
            None,
        );
        assert_eq!(result.unwrap_err(), "GoodGood is not running.");

        // An approval the bridge cannot verify as GoodGood's runs nothing.
        let (result, _, _, verified, executed) = mock_proposal(
            false,
            vec![
                created_reply("p7"),
                Err("GoodGood did not answer: the server is not GoodGood.".into()),
            ],
            None,
            None,
        );
        assert_eq!(
            result.unwrap_err(),
            "GoodGood did not answer: the server is not GoodGood."
        );
        assert_eq!((verified, executed), (0, 0));
    }

    #[test]
    fn an_approved_status_from_another_executable_is_refused() {
        use std::os::windows::process::CommandExt;
        const ENV: &str = "GOODGOOD_TEST_AUTOMATION_APPROVER";
        if let Ok(name) = std::env::var(ENV) {
            let listener = user_pipe::Listener::open(&name).unwrap();
            println!("READY");
            let _ = listener.serve(protocol::MAX_REQUEST, |request, _| {
                let reply = match serde_json::from_slice::<Request>(request) {
                    Ok(Request {
                        query: Query::ActionStatus { .. },
                        ..
                    }) => Reply::Answer(
                        serde_json::to_value(ProposalStatus {
                            status: ProposalState::Approved,
                            action: Some(ProcessAction::Terminate),
                            target: Some(target_identity()),
                        })
                        .unwrap(),
                    ),
                    _ => Reply::Answer(json!({})),
                };
                encode_reply(reply)
            });
            return;
        }
        let current = std::env::current_exe().unwrap();
        let copied = std::env::temp_dir().join(format!(
            "goodgood-automation-approver-{}-{}.exe",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::copy(&current, &copied).unwrap();
        let name = format!(
            r"\\.\pipe\GoodGood.Automation.Test.approver.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let mut child = match std::process::Command::new(&copied)
            .args([
                "--exact",
                "automation::tests::an_approved_status_from_another_executable_is_refused",
                "--nocapture",
            ])
            .env(ENV, &name)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&copied);
                panic!("helper server could not start: {error}");
            }
        };
        let stdout = child.stdout.take().unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(|line| line.ok())
            {
                if line.trim() == "READY" {
                    let _ = ready_tx.send(());
                    break;
                }
            }
        });
        let ready = ready_rx.recv_timeout(Duration::from_secs(15)).is_ok();
        let bridge = Bridge {
            identifier: test_identifier(),
            name: name.clone(),
        };
        let result = if ready {
            bridge.request(&Query::ActionStatus { id: "p1".into() })
        } else {
            Ok(Asked::Refused("helper did not start".into()))
        };
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        let _ = std::fs::remove_file(&copied);
        assert!(ready, "helper server from another executable did not start");
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("an approval from another executable was accepted"),
        };
        assert!(error.contains("same GoodGood executable"), "{error}");
    }

    #[test]
    fn action_values_map_to_the_core_actions() {
        assert_eq!(
            priority_from_action(ActionPriority::Idle),
            CorePriority::Idle
        );
        assert_eq!(
            priority_from_action(ActionPriority::BelowNormal),
            CorePriority::BelowNormal
        );
        assert_eq!(
            priority_from_action(ActionPriority::Normal),
            CorePriority::Normal
        );
        assert_eq!(
            priority_from_action(ActionPriority::AboveNormal),
            CorePriority::AboveNormal
        );
        assert_eq!(
            priority_from_action(ActionPriority::High),
            CorePriority::High
        );
        // Realtime is not among the proposed priorities.
        assert_eq!(priority_name(CorePriority::Realtime), "realtime");
        assert!(same_path(r"C:\Apps\Work.exe", r"c:\apps\work.exe"));
        assert!(same_path(r"\\?\C:\Apps\work.exe", r"C:\Apps\work.exe"));
        assert!(!same_path(r"C:\Apps\work.exe", r"C:\Apps\other.exe"));
        let target = target_identity();
        assert!(check_target_identity(&target, r"C:\Apps\work.exe", Some(false)).is_ok());
        for (path, elevated, expected) in [
            (r"C:\Apps\other.exe", Some(false), "changed"),
            (r"C:\Apps\work.exe", Some(true), "administrator"),
            (r"C:\Apps\work.exe", None, "administrator"),
        ] {
            let error = check_target_identity(&target, path, elevated).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        assert!(action_error_text(&ActionError::NotFound).contains("exited"));
        assert!(action_error_text(&ActionError::Unsupported).contains("affinity"));
    }

    struct TrafficSource;

    impl answers::Sources for TrafficSource {
        fn snapshot(&self) -> Option<Arc<Snapshot>> {
            None
        }
        fn history(&self, _: &mut dyn FnMut(&Path)) {}
        fn recording(&self) -> bool {
            false
        }
        fn services(&self) -> Result<Vec<goodgood_core::services::ServiceInfo>, String> {
            Ok(Vec::new())
        }
        fn startup(&self) -> Vec<goodgood_core::startup::StartupItem> {
            Vec::new()
        }
        fn now(&self) -> i64 {
            NOW
        }
        fn offset_at(&self, _: i64) -> i32 {
            0
        }
        fn folders(&self) -> &[(String, &'static str)] {
            &[]
        }
        fn traffic_flow(
            &self,
            id: u64,
            scopes: &[TrafficScope],
            _: bool,
            _: usize,
            _: usize,
            _: usize,
        ) -> Result<Value, answers::Refused> {
            if id == 7 {
                Ok(json!({
                    "id": 7,
                    "time": 1_234,
                    "scopes": scopes.iter().map(|scope| scope.key()).collect::<Vec<_>>(),
                }))
            } else {
                Err((
                    Refusal::Invalid,
                    "No captured flow with that id is in memory.".into(),
                ))
            }
        }
    }

    #[test]
    fn traffic_queries_respect_switches_scopes_and_record_reads() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        reset_state();
        let source = TrafficSource;
        let query = Query::TrafficFlow {
            id: 7,
            scopes: Vec::new(),
            include_sensitive: false,
            offset: 0,
            limit: 50,
            max_chars: 4096,
        };
        let (reply, audit) = traffic_reply(&source, &query);
        let Reply::Answer(answer) = reply else {
            panic!("traffic flow was refused");
        };
        assert_eq!(answer["time"], 1_234);
        assert_eq!(answer["scopes"], json!(["metadata", "pathQuery"]));
        let (id, time, scopes) = audit.expect("audit");
        assert_eq!(id, 7);
        assert_eq!(time, Some(1_234));
        assert_eq!(scopes, vec!["metadata", "pathQuery"]);

        set_traffic_access(false, Vec::new());
        let (reply, audit) = traffic_reply(&source, &query);
        assert!(matches!(
            reply,
            Reply::Refused {
                reason: Refusal::Unavailable,
                ..
            }
        ));
        assert!(audit.is_none());
        let (reply, _) = traffic_reply(&source, &Query::TrafficDiagnosis);
        assert!(matches!(
            reply,
            Reply::Refused {
                reason: Refusal::Unavailable,
                ..
            }
        ));

        set_traffic_access(true, vec!["metadata".into()]);
        let headers = Query::TrafficFlow {
            id: 7,
            scopes: vec![TrafficScope::Headers],
            include_sensitive: false,
            offset: 0,
            limit: 50,
            max_chars: 4096,
        };
        let (reply, audit) = traffic_reply(&source, &headers);
        assert!(matches!(
            reply,
            Reply::Refused {
                reason: Refusal::Invalid,
                ..
            }
        ));
        assert_eq!(audit.expect("audit").2, vec!["headers"]);
        let (reply, _) = traffic_reply(&source, &query);
        let Reply::Answer(answer) = reply else {
            panic!("metadata flow was refused");
        };
        assert_eq!(answer["scopes"], json!(["metadata"]));
        set_traffic_access(true, Vec::new());
    }
}
