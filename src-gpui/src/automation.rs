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
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use goodgood_app::automation::answers::{self, Sources};
use goodgood_app::automation::format::{local_offset, now_ms};
use goodgood_app::automation::mcp;
use goodgood_app::automation::protocol::{
    self, AccessStatus, LastAccess, PROTOCOL, Query, Refusal, Reply, Request,
};
use goodgood_core::Snapshot;
use goodgood_core::services::ServiceInfo;
use goodgood_core::startup::StartupItem;
use goodgood_service::user_pipe;
use serde_json::Value;

use crate::native_runtime::Host;

/// How long a bridge waits while the instance answers another client.
const BUSY_WAIT: Duration = Duration::from_secs(10);
/// How long a bridge waits for an answer: a year of history takes seconds.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

struct Server {
    stopper: user_pipe::Stopper,
    thread: JoinHandle<()>,
}

struct State {
    server: Option<Server>,
    /// Why the pipe could not be opened or stopped answering.
    failure: Option<u32>,
    last: Option<LastAccess>,
}

static STATE: Mutex<State> = Mutex::new(State {
    server: None,
    failure: None,
    last: None,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Opens the pipe or closes it, as the preference says. Opening again after
/// a failure tries again.
pub(crate) fn apply(host: &Host, on: bool) {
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
            let reply = match answers::answer(&request.query, sources) {
                Ok(answer) => Reply::Answer(answer),
                Err((reason, message)) => Reply::refused(reason, message),
            };
            let client = sources.client(bridge);
            state().last = Some(LastAccess {
                at: now_ms(),
                client,
            });
            reply
        }
    };
    encode_reply(reply)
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

    fn now(&self) -> i64 {
        now_ms()
    }

    fn offset_at(&self, ms: i64) -> i32 {
        local_offset(ms)
    }

    fn folders(&self) -> &[(String, &'static str)] {
        &self.folders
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

impl mcp::Backend for Bridge {
    fn ask(&mut self, query: &Query) -> Result<Value, String> {
        let request = serde_json::to_vec(&Request {
            protocol: PROTOCOL,
            query: query.clone(),
        })
        .map_err(|e| e.to_string())?;
        let reply = user_pipe::ask(
            &self.name,
            &request,
            protocol::MAX_REPLY,
            BUSY_WAIT,
            ANSWER_TIMEOUT,
        )
        .map_err(|code| unreachable_reason(code, crate::instance::is_running(&self.identifier)))?;
        match serde_json::from_slice(&reply) {
            Ok(Reply::Answer(answer)) => Ok(answer),
            Ok(Reply::Refused { message, .. }) => Err(message),
            Err(_) => Err(
                "GoodGood answered in a form this program cannot read: the two are different versions. Restart GoodGood."
                    .to_owned(),
            ),
        }
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn offset_at(&self, ms: i64) -> i32 {
        local_offset(ms)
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
        5 | 109 | 232 | 233 => "GoodGood did not answer: it answers only programs of the same Windows user that are not sandboxed. Start the AI client as that user, outside any sandbox.".to_owned(),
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
        assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 12);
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
}
