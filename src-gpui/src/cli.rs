//! Console entry point for Windows Server Core and other machines without a
//! GPU or interactive desktop: `goodgood --cli ...`.
//!
//! This gate runs before the windowing, single-instance and graphics startup,
//! so the CLI never creates a Direct3D device or touches the tray.

use std::io::Write;
use std::time::Duration;

use goodgood_core::{
    Collector, MetaStore, Snapshot,
    actions::{self, ActionError},
    connections::{self, Connection},
    i18n::{self, Locale},
    net_process,
    process::ProcessRow,
    services::{ServiceAction, ServiceCatalog, ServiceInfo, StartType},
    startup::{self, StartupItem},
    tr,
};
use goodgood_service::{Operation, Reply, Routed};
use serde_json::{Value, json};

mod audit;
mod devices;
mod settings;
pub(crate) use audit::{font_from_preferences, local_time};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ErrorKind {
    Usage,
    Runtime,
    /// A remedy command without elevation.
    #[cfg(feature = "remediation")]
    NeedsAdministrator,
    /// Some of the approved changes were not made or undone.
    #[cfg(feature = "remediation")]
    Incomplete,
    /// A change failed and could not be put back: a person has to look.
    #[cfg(feature = "remediation")]
    NeedsAttention,
    /// The plan is not the one that was approved; nothing was written.
    #[cfg(feature = "remediation")]
    PlanChanged,
    #[cfg(feature = "remediation")]
    NothingToUndo,
    /// The folder of saved values was refused or could not be opened.
    #[cfg(feature = "remediation")]
    StoreRejected,
}

impl ErrorKind {
    fn exit_code(self) -> i32 {
        match self {
            Self::Runtime => 1,
            Self::Usage => 2,
            #[cfg(feature = "remediation")]
            Self::NeedsAdministrator => 3,
            #[cfg(feature = "remediation")]
            Self::Incomplete => 4,
            #[cfg(feature = "remediation")]
            Self::NeedsAttention => 5,
            #[cfg(feature = "remediation")]
            Self::PlanChanged => 6,
            #[cfg(feature = "remediation")]
            Self::NothingToUndo => 7,
            #[cfg(feature = "remediation")]
            Self::StoreRejected => 8,
        }
    }
}

#[derive(Debug)]
struct CliError {
    kind: ErrorKind,
    message: String,
}

impl CliError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Usage,
            message: message.into(),
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Runtime,
            message: message.into(),
        }
    }

    #[cfg(feature = "remediation")]
    fn of(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// Handles `--cli` before the GUI host acquires a single-instance lock or
/// initializes DirectX. Returns the process exit code when this is a CLI
/// invocation; `None` leaves normal startup untouched.
pub fn run_mode() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("--cli") {
        return None;
    }
    crate::catalog::register();
    let console = console::prepare();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let code = match run_with(&args[1..], &mut out) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(err, "{}", error.message);
            error.kind.exit_code()
        }
    };
    let _ = out.flush();
    let _ = err.flush();
    drop(console);
    Some(code)
}

fn run_with(args: &[String], out: &mut dyn Write) -> Result<(), CliError> {
    let mut index = 0;
    let mut json = false;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--locale" => {
                let tag = value(args, &mut index, "--locale")?;
                let locale = Locale::from_tag(tag).ok_or_else(|| {
                    CliError::usage(tr!("cli.invalidValue", option = "--locale", value = tag))
                })?;
                i18n::set_locale(locale);
            }
            "--help" | "-h" => {
                write_usage(out)?;
                return Ok(());
            }
            "--version" | "-V" => {
                return print_version(out, json);
            }
            _ => break,
        }
    }
    if index >= args.len() {
        write_usage(out)?;
        return Ok(());
    }
    let command = args[index].as_str();
    let rest = &args[index + 1..];
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        write_usage(out)?;
        return Ok(());
    }
    match command {
        "help" => write_usage(out),
        "version" => print_version(out, json),
        "system" | "status" => cmd_system(rest, json, out),
        "processes" | "ps" => cmd_processes(rest, json, out),
        "services" => cmd_services(rest, json, out),
        "service" => cmd_service(rest, json, out),
        "connections" | "netstat" => cmd_connections(rest, json, out),
        "startup" => cmd_startup(rest, json, out),
        "audit" => audit::cmd_audit(rest, json, out),
        "devices" => devices::cmd_devices(rest, json, out),
        "settings" => settings::cmd_settings(rest, json, out),
        "kill" => cmd_kill(rest, json, out),
        other => Err(CliError::usage(tr!("cli.unknownCommand", command = other))),
    }
}

fn write_usage(out: &mut dyn Write) -> Result<(), CliError> {
    write_text(out, &tr!("cli.usage"))?;
    #[cfg(feature = "remediation")]
    write_text(out, &tr!("cli.audit.remedyUsage"))?;
    Ok(())
}

fn print_version(out: &mut dyn Write, json: bool) -> Result<(), CliError> {
    if json {
        write_json(
            out,
            &json!({
                "version": env!("GOODGOOD_VERSION"),
                "packageVersion": env!("CARGO_PKG_VERSION"),
            }),
        )
    } else {
        write_text(out, &tr!("cli.version", version = env!("GOODGOOD_VERSION")))
    }
}

fn value<'a>(args: &'a [String], index: &mut usize, option: &str) -> Result<&'a str, CliError> {
    let Some(found) = args.get(*index + 1) else {
        return Err(CliError::usage(tr!("cli.missingValue", option = option)));
    };
    *index += 2;
    Ok(found)
}

fn write_text(out: &mut dyn Write, text: &str) -> Result<(), CliError> {
    writeln!(out, "{text}").map_err(|error| CliError::runtime(error.to_string()))
}

fn write_table(
    out: &mut dyn Write,
    headers: &[String],
    rows: &[Vec<String>],
) -> Result<(), CliError> {
    write!(out, "{}", table(headers, rows)).map_err(|error| CliError::runtime(error.to_string()))
}

fn write_json(out: &mut dyn Write, value: &Value) -> Result<(), CliError> {
    serde_json::to_writer(&mut *out, value)
        .map_err(|error| CliError::runtime(error.to_string()))?;
    writeln!(out).map_err(|error| CliError::runtime(error.to_string()))
}

// ---- system -----------------------------------------------------------------

fn cmd_system(args: &[String], mut json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            other => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = other)));
            }
        }
    }
    let snapshot = collect_snapshot()?;
    if json {
        return write_json(
            out,
            &json!({
                "timestamp": snapshot.timestamp,
                "system": snapshot.system,
            }),
        );
    }
    let system = &snapshot.system;
    write_text(
        out,
        &tr!("cli.system.cpu", value = format!("{:.1}", system.cpu)),
    )?;
    write_text(
        out,
        &tr!(
            "cli.system.memory",
            used = bytes(system.mem_used),
            total = bytes(system.mem_total)
        ),
    )?;
    write_text(
        out,
        &tr!(
            "cli.system.commit",
            used = bytes(system.commit_used),
            total = bytes(system.commit_limit)
        ),
    )?;
    write_text(
        out,
        &tr!("cli.system.processes", count = system.process_count),
    )?;
    write_text(out, &tr!("cli.system.threads", count = system.thread_count))?;
    write_text(out, &tr!("cli.system.handles", count = system.handle_count))?;
    write_text(
        out,
        &tr!("cli.system.uptime", value = duration(system.uptime_ms)),
    )
}

// ---- processes ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessSort {
    Cpu,
    Memory,
    Pid,
    ParentPid,
    Name,
    Io,
    Threads,
    Handles,
}

impl ProcessSort {
    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "cpu" => Some(Self::Cpu),
            "mem" | "memory" => Some(Self::Memory),
            "pid" => Some(Self::Pid),
            "ppid" => Some(Self::ParentPid),
            "name" => Some(Self::Name),
            "io" => Some(Self::Io),
            "threads" => Some(Self::Threads),
            "handles" => Some(Self::Handles),
            _ => None,
        }
    }
}

struct ProcessOptions {
    sort: ProcessSort,
    limit: usize,
    filter: Option<String>,
    pid: Option<u32>,
    json: bool,
}

fn parse_process_options(args: &[String], mut json: bool) -> Result<ProcessOptions, CliError> {
    let mut sort = ProcessSort::Cpu;
    let mut limit = 0;
    let mut filter = None;
    let mut pid = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--sort" => {
                let found = value(args, &mut index, "--sort")?;
                sort = ProcessSort::parse(found).ok_or_else(|| {
                    CliError::usage(tr!("cli.invalidValue", option = "--sort", value = found))
                })?;
            }
            "--limit" => {
                let found = value(args, &mut index, "--limit")?;
                limit = found.parse().map_err(|_| {
                    CliError::usage(tr!("cli.invalidValue", option = "--limit", value = found))
                })?;
            }
            "--filter" => {
                filter = Some(value(args, &mut index, "--filter")?.to_owned());
            }
            "--pid" => {
                let found = value(args, &mut index, "--pid")?;
                pid = Some(found.parse().map_err(|_| {
                    CliError::usage(tr!("cli.invalidValue", option = "--pid", value = found))
                })?);
            }
            other => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = other)));
            }
        }
    }
    Ok(ProcessOptions {
        sort,
        limit,
        filter,
        pid,
        json,
    })
}

fn cmd_processes(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let options = parse_process_options(args, json)?;
    let snapshot = collect_snapshot()?;
    let mut rows = snapshot.processes;
    filter_processes(&mut rows, options.filter.as_deref(), options.pid);
    sort_processes(&mut rows, options.sort);
    if options.limit > 0 {
        rows.truncate(options.limit);
    }
    if options.json {
        let items: Vec<Value> = rows.iter().map(process_json).collect();
        return write_json(out, &Value::Array(items));
    }
    if rows.is_empty() {
        return write_text(out, &tr!("cli.noItems"));
    }
    let headers = vec![
        tr!("processes.column.pid.label"),
        tr!("processes.column.ppid.label"),
        tr!("processes.column.cpu.label"),
        tr!("processes.column.mem.label"),
        tr!("processes.column.io.label"),
        tr!("processes.column.threads.label"),
        tr!("processes.column.handles.label"),
        tr!("processes.column.name.label"),
        tr!("processes.column.description.label"),
    ];
    let table_rows = rows
        .iter()
        .map(|process| {
            vec![
                process.pid.to_string(),
                process.ppid.to_string(),
                format!("{:.1}", process.cpu),
                bytes(process.private_ws),
                rate(process.io_read + process.io_write + process.io_other),
                process.threads.to_string(),
                process.handles.to_string(),
                clip(process.name.as_ref(), 28),
                clip(process.description.as_deref().unwrap_or(""), 48),
            ]
        })
        .collect::<Vec<_>>();
    write_table(out, &headers, &table_rows)
}

fn process_json(process: &ProcessRow) -> Value {
    json!({
        "pid": process.pid,
        "ppid": process.ppid,
        "createTime": process.create_time,
        "name": process.name.as_ref(),
        "description": process.description.as_deref(),
        "path": process.path.as_deref(),
        "cpu": process.cpu,
        "memory": process.private_ws,
        "workingSet": process.working_set,
        "commit": process.commit,
        "ioRead": process.io_read,
        "ioWrite": process.io_write,
        "ioOther": process.io_other,
        "threads": process.threads,
        "handles": process.handles,
        "sessionId": process.session_id,
        "suspended": process.suspended,
        "gpu": process.gpu,
        "netSent": process.net_sent,
        "netReceived": process.net_received,
    })
}

fn filter_processes(rows: &mut Vec<ProcessRow>, filter: Option<&str>, pid: Option<u32>) {
    let needle = filter.map(str::to_lowercase);
    rows.retain(|process| {
        if pid.is_some_and(|pid| process.pid != pid) {
            return false;
        }
        let Some(needle) = &needle else {
            return true;
        };
        process.name.to_lowercase().contains(needle)
            || process
                .path
                .as_deref()
                .is_some_and(|path| path.to_lowercase().contains(needle))
            || process
                .description
                .as_deref()
                .is_some_and(|text| text.to_lowercase().contains(needle))
            || process.pid.to_string().contains(needle)
    });
}

fn sort_processes(rows: &mut [ProcessRow], sort: ProcessSort) {
    rows.sort_by(|a, b| match sort {
        ProcessSort::Cpu => b
            .cpu
            .total_cmp(&a.cpu)
            .then_with(|| b.private_ws.cmp(&a.private_ws)),
        ProcessSort::Memory => b.private_ws.cmp(&a.private_ws),
        ProcessSort::Pid => a.pid.cmp(&b.pid),
        ProcessSort::ParentPid => a.ppid.cmp(&b.ppid).then_with(|| a.pid.cmp(&b.pid)),
        ProcessSort::Name => a
            .name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.pid.cmp(&b.pid)),
        ProcessSort::Io => {
            let io = |p: &ProcessRow| p.io_read + p.io_write + p.io_other;
            io(b).cmp(&io(a))
        }
        ProcessSort::Threads => b.threads.cmp(&a.threads).then_with(|| a.pid.cmp(&b.pid)),
        ProcessSort::Handles => b.handles.cmp(&a.handles).then_with(|| a.pid.cmp(&b.pid)),
    });
}

// ---- services ----------------------------------------------------------------

struct ServiceOptions {
    state: Option<String>,
    filter: Option<String>,
    json: bool,
}

fn parse_service_options(args: &[String], mut json: bool) -> Result<ServiceOptions, CliError> {
    let mut state = None;
    let mut filter = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--state" => {
                let found = value(args, &mut index, "--state")?;
                state = match found.to_ascii_lowercase().as_str() {
                    "all" => None,
                    "running" => Some("running".to_owned()),
                    "stopped" => Some("stopped".to_owned()),
                    _ => {
                        return Err(CliError::usage(tr!(
                            "cli.invalidValue",
                            option = "--state",
                            value = found
                        )));
                    }
                };
            }
            "--filter" => {
                filter = Some(value(args, &mut index, "--filter")?.to_owned());
            }
            other => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = other)));
            }
        }
    }
    Ok(ServiceOptions {
        state,
        filter,
        json,
    })
}

fn cmd_services(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let options = parse_service_options(args, json)?;
    let catalog = ServiceCatalog::default();
    let mut services = catalog
        .list()
        .map_err(|error| CliError::runtime(service_error_text(&error)))?;
    filter_services(
        &mut services,
        options.state.as_deref(),
        options.filter.as_deref(),
    );
    if options.json {
        return serde_json::to_writer(&mut *out, &services)
            .map_err(|error| CliError::runtime(error.to_string()))
            .and_then(|()| writeln!(out).map_err(|error| CliError::runtime(error.to_string())));
    }
    if services.is_empty() {
        return write_text(out, &tr!("cli.noItems"));
    }
    let headers = vec![
        tr!("services.column.display"),
        tr!("services.copied.name"),
        tr!("common.status"),
        tr!("services.column.startType"),
        tr!("processes.column.pid.label"),
    ];
    let rows = services
        .iter()
        .map(|service| {
            vec![
                clip(&service.display_name, 36),
                service.name.clone(),
                dynamic(&format!("services.state.{}", service.state), service.state),
                service
                    .start_type
                    .map(|kind| dynamic(&format!("services.startType.{kind}"), kind))
                    .unwrap_or_else(|| tr!("common.none")),
                service.pid.to_string(),
            ]
        })
        .collect::<Vec<_>>();
    write_table(out, &headers, &rows)
}

fn filter_services(services: &mut Vec<ServiceInfo>, state: Option<&str>, filter: Option<&str>) {
    let needle = filter.map(str::to_lowercase);
    services.retain(|service| {
        if state.is_some_and(|state| service.state != state) {
            return false;
        }
        let Some(needle) = &needle else {
            return true;
        };
        service.name.to_lowercase().contains(needle)
            || service.display_name.to_lowercase().contains(needle)
            || service
                .description
                .as_deref()
                .is_some_and(|text| text.to_lowercase().contains(needle))
            || service.pid.to_string().contains(needle)
    });
}

fn parse_start_type(value: &str) -> Option<StartType> {
    match value.to_ascii_lowercase().as_str() {
        "auto" => Some(StartType::Auto),
        "autodelayed" | "auto-delayed" | "delayed" => Some(StartType::AutoDelayed),
        "manual" => Some(StartType::Manual),
        "disabled" => Some(StartType::Disabled),
        _ => None,
    }
}

fn service_action(value: &str) -> Option<ServiceAction> {
    match value.to_ascii_lowercase().as_str() {
        "start" => Some(ServiceAction::Start),
        "stop" => Some(ServiceAction::Stop),
        "restart" => Some(ServiceAction::Restart),
        _ => None,
    }
}

fn cmd_service(args: &[String], mut json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let mut positional = Vec::new();
    for arg in args {
        if arg == "--json" {
            json = true;
        } else {
            positional.push(arg.as_str());
        }
    }
    let Some(name) = positional.first().copied() else {
        return Err(CliError::usage(tr!("cli.missingValue", option = "service")));
    };
    let Some(action) = positional.get(1) else {
        return Err(CliError::usage(tr!("cli.missingValue", option = "service")));
    };
    let catalog = ServiceCatalog::default();
    let (action_name, result) = if action.eq_ignore_ascii_case("start-type") {
        let Some(value) = positional.get(2) else {
            return Err(CliError::usage(tr!(
                "cli.missingValue",
                option = "start-type"
            )));
        };
        let start_type = parse_start_type(value).ok_or_else(|| {
            CliError::usage(tr!(
                "cli.invalidValue",
                option = "start-type",
                value = *value
            ))
        })?;
        let name = name.to_string();
        let result = privileged(
            Operation::ServiceStartType {
                name: name.clone(),
                start_type,
            },
            || catalog.set_start_type(&name, start_type),
        );
        ("start-type", result)
    } else {
        let action_value = service_action(action).ok_or_else(|| {
            CliError::usage(tr!("cli.invalidValue", option = "action", value = *action))
        })?;
        let name = name.to_string();
        let result = privileged(
            Operation::ControlService {
                name: name.clone(),
                action: action_value,
            },
            || catalog.control(&name, action_value),
        );
        (*action, result)
    };
    result.map_err(|error| {
        CliError::runtime(match &error {
            ActionError::AccessDenied => tr!("cli.accessDenied"),
            ActionError::ServiceOutdated => tr!("cli.serviceOutdated"),
            ActionError::Os(message) => message.clone(),
            other => format!("{other:?}"),
        })
    })?;
    if json {
        write_json(
            out,
            &json!({"ok": true, "service": name, "action": action_name}),
        )
    } else {
        write_text(out, &tr!("cli.serviceDone", name = name))
    }
}

// ---- connections -------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProtocolFilter {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
    Ipv4,
    Ipv6,
}

impl ProtocolFilter {
    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "tcp" => Some(Self::Tcp),
            "tcp6" | "tcpv6" => Some(Self::Tcp6),
            "udp" => Some(Self::Udp),
            "udp6" | "udpv6" => Some(Self::Udp6),
            "ipv4" => Some(Self::Ipv4),
            "ipv6" => Some(Self::Ipv6),
            _ => None,
        }
    }

    fn matches(self, connection: &Connection) -> bool {
        match self {
            Self::Tcp => connection.protocol == "tcp" && !connection.ipv6,
            Self::Tcp6 => connection.protocol == "tcp" && connection.ipv6,
            Self::Udp => connection.protocol == "udp" && !connection.ipv6,
            Self::Udp6 => connection.protocol == "udp" && connection.ipv6,
            Self::Ipv4 => !connection.ipv6,
            Self::Ipv6 => connection.ipv6,
        }
    }
}

struct ConnectionOptions {
    state: Option<String>,
    pid: Option<u32>,
    port: Option<u16>,
    protocol: Option<ProtocolFilter>,
    filter: Option<String>,
    json: bool,
}

fn parse_connection_options(
    args: &[String],
    mut json: bool,
) -> Result<ConnectionOptions, CliError> {
    let mut state = None;
    let mut pid = None;
    let mut port = None;
    let mut protocol = None;
    let mut filter = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--state" => {
                let found = value(args, &mut index, "--state")?;
                state = (!found.eq_ignore_ascii_case("all")).then(|| found.to_ascii_lowercase());
            }
            "--pid" => {
                let found = value(args, &mut index, "--pid")?;
                pid = Some(found.parse().map_err(|_| {
                    CliError::usage(tr!("cli.invalidValue", option = "--pid", value = found))
                })?);
            }
            "--port" => {
                let found = value(args, &mut index, "--port")?;
                port = Some(found.parse().map_err(|_| {
                    CliError::usage(tr!("cli.invalidValue", option = "--port", value = found))
                })?);
            }
            "--protocol" => {
                let found = value(args, &mut index, "--protocol")?;
                protocol = Some(ProtocolFilter::parse(found).ok_or_else(|| {
                    CliError::usage(tr!(
                        "cli.invalidValue",
                        option = "--protocol",
                        value = found
                    ))
                })?);
            }
            "--filter" => {
                filter = Some(value(args, &mut index, "--filter")?.to_owned());
            }
            other => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = other)));
            }
        }
    }
    Ok(ConnectionOptions {
        state,
        pid,
        port,
        protocol,
        filter,
        json,
    })
}

fn cmd_connections(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let options = parse_connection_options(args, json)?;
    let mut rows = connections::list();
    filter_connections(&mut rows, &options);
    if options.json {
        return serde_json::to_writer(&mut *out, &rows)
            .map_err(|error| CliError::runtime(error.to_string()))
            .and_then(|()| writeln!(out).map_err(|error| CliError::runtime(error.to_string())));
    }
    if rows.is_empty() {
        return write_text(out, &tr!("cli.noItems"));
    }
    let headers = vec![
        tr!("connections.column.protocol"),
        tr!("connections.column.direction"),
        tr!("connections.column.service"),
        tr!("connections.copied.local"),
        tr!("connections.copied.remote"),
        tr!("common.status"),
        tr!("processes.column.pid.label"),
    ];
    let table_rows = rows
        .iter()
        .map(|connection| {
            let protocol_key = match (connection.protocol, connection.ipv6) {
                ("tcp", false) => "connections.protocolFilter.tcp",
                ("tcp", true) => "connections.protocolFilter.tcp6",
                ("udp", false) => "connections.protocolFilter.udp",
                _ => "connections.protocolFilter.udp6",
            };
            vec![
                i18n::text(protocol_key),
                dynamic(
                    &format!("connections.direction.{}", connection.direction),
                    connection.direction,
                ),
                connection.service.unwrap_or_default().to_owned(),
                endpoint(
                    connection.local_address.as_str(),
                    connection.local_port,
                    connection.ipv6,
                ),
                connection
                    .remote_address
                    .as_deref()
                    .zip(connection.remote_port)
                    .map(|(address, port)| endpoint(address, port, connection.ipv6))
                    .unwrap_or_default(),
                connection
                    .state
                    .map(|state| dynamic(&format!("connections.state.{state}"), state))
                    .unwrap_or_default(),
                connection.pid.to_string(),
            ]
        })
        .collect::<Vec<_>>();
    write_table(out, &headers, &table_rows)
}

fn filter_connections(rows: &mut Vec<Connection>, options: &ConnectionOptions) {
    let needle = options.filter.as_ref().map(|text| text.to_lowercase());
    rows.retain(|connection| {
        if let Some(state) = options.state.as_deref()
            && !connection
                .state
                .is_some_and(|value| value.eq_ignore_ascii_case(state))
        {
            return false;
        }
        if options.pid.is_some_and(|pid| connection.pid != pid) {
            return false;
        }
        if options.port.is_some_and(|port| {
            connection.local_port != port && connection.remote_port != Some(port)
        }) {
            return false;
        }
        if options
            .protocol
            .is_some_and(|protocol| !protocol.matches(connection))
        {
            return false;
        }
        let Some(needle) = &needle else {
            return true;
        };
        connection.local_address.to_lowercase().contains(needle)
            || connection
                .remote_address
                .as_deref()
                .is_some_and(|address| address.to_lowercase().contains(needle))
            || connection
                .state
                .is_some_and(|state| state.to_lowercase().contains(needle))
            || connection.pid.to_string().contains(needle)
    });
}

// ---- startup -----------------------------------------------------------------

struct StartupOptions {
    state: Option<bool>,
    filter: Option<String>,
    json: bool,
}

fn parse_startup_options(args: &[String], mut json: bool) -> Result<StartupOptions, CliError> {
    let mut state = None;
    let mut filter = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--state" => {
                let found = value(args, &mut index, "--state")?;
                state = match found.to_ascii_lowercase().as_str() {
                    "all" => None,
                    "enabled" => Some(true),
                    "disabled" => Some(false),
                    _ => {
                        return Err(CliError::usage(tr!(
                            "cli.invalidValue",
                            option = "--state",
                            value = found
                        )));
                    }
                };
            }
            "--filter" => {
                filter = Some(value(args, &mut index, "--filter")?.to_owned());
            }
            other => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = other)));
            }
        }
    }
    Ok(StartupOptions {
        state,
        filter,
        json,
    })
}

fn cmd_startup(args: &[String], mut json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    if let Some(first) = args.first()
        && matches!(first.as_str(), "enable" | "disable")
    {
        let enabled = first == "enable";
        let mut id = None;
        for arg in &args[1..] {
            if arg == "--json" {
                json = true;
            } else if id.is_none() {
                id = Some(arg.as_str());
            } else {
                return Err(CliError::usage(tr!("cli.unknownOption", option = arg)));
            }
        }
        let Some(id) = id else {
            return Err(CliError::usage(tr!("cli.missingValue", option = first)));
        };
        startup::set_enabled(id, enabled).map_err(|error| {
            CliError::runtime(match &error {
                ActionError::AccessDenied => tr!("cli.accessDenied"),
                ActionError::Os(message) => message.clone(),
                other => format!("{other:?}"),
            })
        })?;
        if json {
            return write_json(out, &json!({"id": id, "enabled": enabled}));
        }
        let state = if enabled {
            tr!("common.enabled")
        } else {
            tr!("common.disabled")
        };
        return write_text(out, &tr!("cli.startupDone", id = id, state = state));
    }
    let options = parse_startup_options(args, json)?;
    let meta = MetaStore::new();
    let mut items = startup::list(&meta);
    // Read-only locations have no on or off state for this list to show.
    items.retain(|item| !item.advanced);
    filter_startup(&mut items, options.state, options.filter.as_deref());
    if options.json {
        return serde_json::to_writer(&mut *out, &items)
            .map_err(|error| CliError::runtime(error.to_string()))
            .and_then(|()| writeln!(out).map_err(|error| CliError::runtime(error.to_string())));
    }
    if items.is_empty() {
        return write_text(out, &tr!("cli.noItems"));
    }
    let headers = vec![
        tr!("common.name"),
        tr!("common.status"),
        tr!("startup.column.location"),
        tr!("startup.column.publisher"),
        tr!("common.command"),
    ];
    let rows = items
        .iter()
        .map(|item| {
            vec![
                clip(&item.name, 36),
                if item.enabled {
                    tr!("common.enabled")
                } else {
                    tr!("common.disabled")
                },
                dynamic(
                    &format!("startup.location.{}", item.location),
                    item.location,
                ),
                item.publisher.clone().unwrap_or_default(),
                clip(&item.command, 56),
            ]
        })
        .collect::<Vec<_>>();
    write_table(out, &headers, &rows)
}

fn filter_startup(items: &mut Vec<StartupItem>, state: Option<bool>, filter: Option<&str>) {
    let needle = filter.map(str::to_lowercase);
    items.retain(|item| {
        if state.is_some_and(|state| item.enabled != state) {
            return false;
        }
        let Some(needle) = &needle else {
            return true;
        };
        item.name.to_lowercase().contains(needle)
            || item.command.to_lowercase().contains(needle)
            || item
                .publisher
                .as_deref()
                .is_some_and(|publisher| publisher.to_lowercase().contains(needle))
            || item
                .path
                .as_deref()
                .is_some_and(|path| path.to_lowercase().contains(needle))
    });
}

// ---- kill --------------------------------------------------------------------

fn cmd_kill(args: &[String], mut json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let mut pid = None;
    let mut tree = false;
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--tree" => tree = true,
            "--force" => force = true,
            value if value.starts_with('-') => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = value)));
            }
            value => {
                if pid.is_some() {
                    return Err(CliError::usage(tr!(
                        "cli.invalidValue",
                        option = "PID",
                        value = value
                    )));
                }
                pid = Some(value.parse::<u32>().map_err(|_| {
                    CliError::usage(tr!("cli.invalidValue", option = "PID", value = value))
                })?);
            }
        }
    }
    let Some(pid) = pid else {
        return Err(CliError::usage(tr!("cli.missingValue", option = "PID")));
    };
    let snapshot = collect_snapshot()?;
    let Some(process) = snapshot.processes.iter().find(|process| process.pid == pid) else {
        return Err(CliError::runtime(tr!("cli.processNotFound", pid = pid)));
    };
    if process.create_time <= 0 {
        return Err(CliError::runtime(tr!("cli.processNotFound", pid = pid)));
    }
    let name = process.name.clone();
    if tree {
        let report = actions::terminate_tree_with(pid, process.create_time, |child, created| {
            privileged(
                Operation::Terminate {
                    pid: child,
                    create_time: created,
                },
                || actions::terminate(child, created, force),
            )
        })
        .map_err(|error| CliError::runtime(action_error_text(&error, &name)))?;
        if json {
            return write_json(
                out,
                &json!({
                    "pid": pid,
                    "terminated": report.terminated,
                    "failed": report.failed,
                    "criticalityUnknown": report.criticality_unknown,
                }),
            );
        }
        return write_text(
            out,
            &tr!(
                "cli.killedTree",
                terminated = report.terminated,
                failed = report.failed
            ),
        );
    }
    privileged(
        Operation::Terminate {
            pid,
            create_time: process.create_time,
        },
        || actions::terminate(pid, process.create_time, force),
    )
    .map_err(|error| CliError::runtime(action_error_text(&error, &name)))?;
    if json {
        write_json(out, &json!({"pid": pid}))
    } else {
        write_text(out, &tr!("cli.killed", pid = pid))
    }
}

fn action_error_text(error: &ActionError, name: &str) -> String {
    match error {
        ActionError::AccessDenied => tr!("actions.error.accessDenied", name = name),
        ActionError::NotFound => tr!("actions.error.notFound", name = name),
        ActionError::Critical => tr!("actions.error.critical", name = name),
        ActionError::CriticalityUnknown => {
            tr!("actions.error.criticalityUnknown", name = name)
        }
        ActionError::Refused => tr!("actions.error.refused", name = name),
        ActionError::ServiceOutdated => tr!("actions.error.serviceOutdated", name = name),
        ActionError::Unsupported => tr!("actions.error.unsupported", name = name),
        ActionError::StillSuspended => {
            tr!("actions.suspend.error.stillSuspended", name = name)
        }
        ActionError::Os(message) => tr!("actions.error.generic", name = name, error = message),
    }
}

fn service_error_text(error: &ActionError) -> String {
    match error {
        ActionError::AccessDenied => tr!("cli.accessDenied"),
        ActionError::ServiceOutdated => tr!("cli.serviceOutdated"),
        ActionError::Os(message) => message.clone(),
        other => format!("{other:?}"),
    }
}

/// Runs an operation through the privileged service when one is installed,
/// otherwise with the current account's rights, matching the desktop host.
fn privileged(
    operation: Operation,
    local: impl FnOnce() -> Result<(), ActionError>,
) -> Result<(), ActionError> {
    match goodgood_service::route(operation).map_err(ActionError::Os)? {
        Routed::Absent => local(),
        Routed::Outdated(_) => local().map_err(|error| match error {
            ActionError::AccessDenied => ActionError::ServiceOutdated,
            error => error,
        }),
        Routed::Replied(reply) => match *reply {
            Reply::Done => Ok(()),
            Reply::Error(error) => Err(error),
            _ => Err(ActionError::Os(tr!("host.serviceReply"))),
        },
    }
}

fn collect_snapshot() -> Result<Snapshot, CliError> {
    let session = format!("GoodGood CLI Network {}", std::process::id());
    let mut collector = Collector::new(MetaStore::new());
    let network = collector.enable_process_network(&session);
    std::thread::sleep(Duration::from_millis(1000));
    let snapshot = collector.sample();
    if network {
        net_process::stop_session(&session);
    }
    Ok(snapshot)
}

// ---- formatting --------------------------------------------------------------

fn dynamic(key: &str, fallback: &str) -> String {
    let text = i18n::text(key);
    if text == key {
        fallback.to_owned()
    } else {
        text
    }
}

fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if value < 1024 {
        return format!("{value} B");
    }
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit + 1 < UNITS.len() {
        scaled /= 1024.0;
        unit += 1;
    }
    format!("{scaled:.1} {}", UNITS[unit])
}

fn rate(value: u64) -> String {
    format!("{}/s", bytes(value))
}

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    let days = seconds / 86_400;
    let hours = seconds % 86_400 / 3_600;
    let minutes = seconds % 3_600 / 60;
    let secs = seconds % 60;
    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

fn endpoint(address: &str, port: u16, ipv6: bool) -> String {
    if ipv6 {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(max.saturating_sub(3)).collect();
    clipped.push_str("...");
    clipped
}

fn display_width(text: &str) -> usize {
    text.chars()
        .map(|character| match character {
            '\u{1100}'..='\u{115f}'
            | '\u{2e80}'..='\u{a4cf}'
            | '\u{ac00}'..='\u{d7a3}'
            | '\u{f900}'..='\u{faff}'
            | '\u{fe30}'..='\u{fe4f}'
            | '\u{ff00}'..='\u{ff60}'
            | '\u{ffe0}'..='\u{ffe6}'
            | '\u{1f300}'..='\u{1faff}' => 2,
            _ => 1,
        })
        .sum()
}

fn table(headers: &[String], rows: &[Vec<String>]) -> String {
    let columns = headers.len();
    let mut widths = headers
        .iter()
        .map(|header| display_width(header))
        .collect::<Vec<_>>();
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(columns) {
            widths[index] = widths[index].max(display_width(cell));
        }
    }
    let line = |cells: &[String]| {
        let mut line = String::new();
        for (index, cell) in cells.iter().enumerate().take(columns) {
            if index > 0 {
                line.push_str("  ");
            }
            line.push_str(cell);
            let padding = widths[index].saturating_sub(display_width(cell));
            line.extend(std::iter::repeat_n(' ', padding));
        }
        line.trim_end().to_owned()
    };
    let mut out = line(headers);
    out.push('\n');
    for row in rows {
        out.push_str(&line(row));
        out.push('\n');
    }
    out
}

// ---- console -----------------------------------------------------------------

#[cfg(windows)]
mod console {
    use windows::Win32::Foundation::{GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, CONSOLE_MODE, GetConsoleCP, GetConsoleMode,
        GetConsoleOutputCP, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP,
        SetConsoleOutputCP, SetStdHandle,
    };
    use windows::core::PCWSTR;

    pub(super) struct ConsoleState {
        restore: Option<(u32, u32)>,
    }

    impl Drop for ConsoleState {
        fn drop(&mut self) {
            if let Some((output, input)) = self.restore {
                let _ = unsafe { SetConsoleOutputCP(output) };
                let _ = unsafe { SetConsoleCP(input) };
            }
        }
    }

    fn valid_handle(handle: windows::core::Result<HANDLE>) -> Option<HANDLE> {
        handle.ok().filter(|handle| !handle.is_invalid())
    }

    fn open_console(name: &str) -> Option<HANDLE> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .ok()
    }

    fn is_console(handle: HANDLE) -> bool {
        let mut mode = CONSOLE_MODE::default();
        unsafe { GetConsoleMode(handle, &mut mode) }.is_ok()
    }

    /// A GUI-subsystem executable usually has no console handles of its own.
    /// Attach to the invoking terminal when one is available, and switch the
    /// console to UTF-8 for the process's output while it runs.
    pub(super) fn prepare() -> ConsoleState {
        let output = valid_handle(unsafe { GetStdHandle(STD_OUTPUT_HANDLE) });
        let error = valid_handle(unsafe { GetStdHandle(STD_ERROR_HANDLE) });
        if output.is_none() || error.is_none() {
            let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok();
            if attached && let Some(handle) = open_console("CONOUT$") {
                if output.is_none() {
                    let _ = unsafe { SetStdHandle(STD_OUTPUT_HANDLE, handle) };
                }
                if error.is_none() {
                    let _ = unsafe { SetStdHandle(STD_ERROR_HANDLE, handle) };
                }
            }
        }
        let output = valid_handle(unsafe { GetStdHandle(STD_OUTPUT_HANDLE) });
        let error = valid_handle(unsafe { GetStdHandle(STD_ERROR_HANDLE) });
        let console = output.is_some_and(is_console) || error.is_some_and(is_console);
        let restore = if console {
            let old_output = unsafe { GetConsoleOutputCP() };
            let old_input = unsafe { GetConsoleCP() };
            let _ = unsafe { SetConsoleOutputCP(65_001) };
            let _ = unsafe { SetConsoleCP(65_001) };
            Some((old_output, old_input))
        } else {
            None
        };
        ConsoleState { restore }
    }
}

#[cfg(not(windows))]
mod console {
    pub(super) struct ConsoleState;
    pub(super) fn prepare() -> ConsoleState {
        ConsoleState
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ErrorKind, ProcessSort, ProtocolFilter, clip, display_width, duration, endpoint,
        filter_connections, filter_processes, filter_services, parse_process_options,
        parse_start_type, parse_startup_options, process_json, run_with, sort_processes, table,
    };
    use goodgood_core::{
        connections::Connection,
        process::ProcessRow,
        services::{ServiceInfo, StartType},
        startup::StartupItem,
    };
    use std::sync::Arc;

    fn process(pid: u32, name: &str, cpu: f32, memory: u64) -> ProcessRow {
        ProcessRow {
            pid,
            ppid: 1,
            create_time: 1000,
            name: Arc::from(name),
            cpu,
            private_ws: memory,
            io_read: memory,
            ..ProcessRow::default()
        }
    }

    #[test]
    fn process_filters_match_name_path_description_and_pid() {
        let mut rows = vec![
            ProcessRow {
                description: Some(Arc::from("Example Service")),
                ..process(1, "svchost.exe", 1.0, 10)
            },
            ProcessRow {
                path: Some(Arc::from(r"C:\tools\Worker.exe")),
                ..process(2, "worker.exe", 2.0, 20)
            },
        ];
        filter_processes(&mut rows, Some("service"), None);
        assert_eq!(rows.iter().map(|row| row.pid).collect::<Vec<_>>(), [1]);
        let mut rows = vec![process(10, "a.exe", 1.0, 10), process(11, "b.exe", 2.0, 20)];
        filter_processes(&mut rows, Some("worker"), None);
        assert!(rows.is_empty());
        let mut rows = vec![process(10, "a.exe", 1.0, 10), process(11, "b.exe", 2.0, 20)];
        filter_processes(&mut rows, None, Some(11));
        assert_eq!(rows.iter().map(|row| row.pid).collect::<Vec<_>>(), [11]);
    }

    #[test]
    fn process_sort_orders_numeric_and_name_fields() {
        let mut rows = vec![
            process(30, "z.exe", 1.0, 10),
            process(10, "a.exe", 5.0, 20),
            process(20, "m.exe", 5.0, 40),
        ];
        sort_processes(&mut rows, ProcessSort::Cpu);
        assert_eq!(
            rows.iter().map(|row| row.pid).collect::<Vec<_>>(),
            [20, 10, 30]
        );
        sort_processes(&mut rows, ProcessSort::Memory);
        assert_eq!(
            rows.iter().map(|row| row.pid).collect::<Vec<_>>(),
            [20, 10, 30]
        );
        sort_processes(&mut rows, ProcessSort::Pid);
        assert_eq!(
            rows.iter().map(|row| row.pid).collect::<Vec<_>>(),
            [10, 20, 30]
        );
        sort_processes(&mut rows, ProcessSort::Name);
        assert_eq!(
            rows.iter().map(|row| row.name.as_ref()).collect::<Vec<_>>(),
            ["a.exe", "m.exe", "z.exe"]
        );
    }

    #[test]
    fn process_options_accept_json_after_command() {
        let args = vec![
            "--sort".to_owned(),
            "mem".to_owned(),
            "--limit".to_owned(),
            "3".to_owned(),
            "--json".to_owned(),
        ];
        let options = parse_process_options(&args, false).unwrap();
        assert!(options.json);
        assert_eq!(options.sort, ProcessSort::Memory);
        assert_eq!(options.limit, 3);
    }

    #[test]
    fn process_json_exposes_identity_and_counters() {
        let value = process_json(&process(42, "demo.exe", 3.5, 4096));
        assert_eq!(value["pid"], 42);
        assert_eq!(value["createTime"], 1000);
        assert_eq!(value["name"], "demo.exe");
        assert_eq!(value["memory"], 4096);
        assert!(value.get("workingSet").is_some());
    }

    #[test]
    fn service_filters_and_start_types_parse() {
        let service = |name: &str, state: &'static str| ServiceInfo {
            name: name.to_owned(),
            display_name: name.to_owned(),
            kind: "service",
            description: None,
            state,
            start_type: Some("auto"),
            pid: 0,
            path: None,
            account: None,
            can_stop: false,
            shared: false,
        };
        let mut list = vec![
            service("dnscache", "running"),
            service("spooler", "stopped"),
        ];
        filter_services(&mut list, Some("running"), None);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "dnscache");
        filter_services(&mut list, None, Some("spool"));
        assert!(list.is_empty());
        assert_eq!(
            parse_start_type("auto-delayed"),
            Some(StartType::AutoDelayed)
        );
        assert_eq!(parse_start_type("manual"), Some(StartType::Manual));
        assert_eq!(parse_start_type("unknown"), None);
    }

    #[test]
    fn connection_filters_by_protocol_state_port_and_pid() {
        let connection = |protocol: &'static str, ipv6: bool, port: u16, pid: u32| Connection {
            protocol,
            ipv6,
            local_address: "127.0.0.1".to_owned(),
            local_port: port,
            remote_address: Some("10.0.0.1".to_owned()),
            remote_port: Some(443),
            state: Some("established"),
            pid,
            direction: "outbound",
            scope: "private",
            service: Some("HTTPS"),
        };
        let mut rows = vec![
            connection("tcp", false, 443, 100),
            connection("tcp", true, 8080, 200),
            connection("udp", false, 53, 300),
        ];
        let mut options = super::ConnectionOptions {
            state: Some("ESTABLISHED".to_owned()),
            pid: Some(200),
            port: Some(8080),
            protocol: Some(ProtocolFilter::Tcp6),
            filter: None,
            json: false,
        };
        filter_connections(&mut rows, &options);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pid, 200);
        options.protocol = Some(ProtocolFilter::Udp);
        options.pid = None;
        options.port = Some(53);
        let mut udp = vec![connection("udp", false, 53, 300)];
        filter_connections(&mut udp, &options);
        assert_eq!(udp.len(), 1);
    }

    #[test]
    fn startup_options_filter_enabled_and_text() {
        let options = parse_startup_options(
            &[
                "--state".to_owned(),
                "disabled".to_owned(),
                "--filter".to_owned(),
                "tool".to_owned(),
            ],
            false,
        )
        .unwrap();
        assert_eq!(options.state, Some(false));
        let item = |enabled: bool| StartupItem {
            id: "id".to_owned(),
            name: "tool".to_owned(),
            entry: "tool".to_owned(),
            command: "tool.exe".to_owned(),
            path: None,
            location: "hkcuRun",
            triggers: Vec::new(),
            extra_actions: 0,
            machine: false,
            enabled,
            blocked: None,
            exists: true,
            publisher: None,
            description: None,
            icon: None,
            advanced: false,
            is_default: None,
        };
        let mut items = vec![item(true), item(false)];
        super::filter_startup(&mut items, Some(false), Some("tool"));
        assert_eq!(items.len(), 1);
        assert!(!items[0].enabled);
    }

    #[test]
    fn help_version_and_usage_errors_do_not_touch_the_system() {
        let mut out = Vec::new();
        assert!(run_with(&["--help".to_owned()], &mut out).is_ok());
        assert!(!out.is_empty());
        out.clear();
        assert!(run_with(&["--version".to_owned()], &mut out).is_ok());
        assert!(!out.is_empty());
        let error = run_with(&["no-such-command".to_owned()], &mut out).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Usage);
        assert!(!error.message.is_empty());
        let error = run_with(
            &[
                "processes".to_owned(),
                "--sort".to_owned(),
                "bogus".to_owned(),
            ],
            &mut out,
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Usage);
    }

    #[test]
    fn formatting_helpers_keep_units_and_columns() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(90_000), "1m 30s");
        assert_eq!(duration(90_000_000), "1d 1h 0m");
        assert_eq!(endpoint("::1", 80, true), "[::1]:80");
        assert_eq!(endpoint("127.0.0.1", 80, false), "127.0.0.1:80");
        assert_eq!(clip("abcdef", 5), "ab...");
        assert_eq!(display_width("가"), 2);
        let rendered = table(
            &["A".to_owned(), "B".to_owned()],
            &[vec!["1".to_owned(), "two".to_owned()]],
        );
        assert_eq!(rendered, "A  B\n1  two\n");
    }
}
