mod activation;
mod admin;
mod async_runtime;
mod audio_actions;
mod automation;

mod catalog;
mod cli;
mod commands;

mod diagnostics;
mod dispatch;
mod explorer;
mod frontend;
mod hotkey;
mod installer;
mod instance;
mod leftovers;
mod logging;
mod memory_pressure;
mod native_runtime;
mod osd;
mod packaging;
mod platform;
mod power;
mod regional;
mod sampler;
mod settings;
mod shell;
mod tasks;
mod update_transport;
mod updater;
mod window_motion;
mod window_pick;
mod window_state;

include!(concat!(env!("OUT_DIR"), "/taskmgr-assets.rs"));

use goodgood_core::{Collector, MetaStore, Snapshot, services::ServiceCatalog};
use goodgood_service::RuleRunner;
use native_runtime::{Channel, Host};
use sampler::{Control, Sampler};
use settings::SettingsStore;
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
static TASKMGR_COMPLETED: AtomicBool = AtomicBool::new(false);
static NETWORK_OWNED: AtomicBool = AtomicBool::new(false);
static NETWORK_SESSION: OnceLock<String> = OnceLock::new();
/// The name of the network ETW session. Such names are the machine's, while
/// GoodGood runs once in each logon session: without the session in the name,
/// two elevated instances would each take the other's for one left behind by a
/// crash (`net_process`) and stop it. Old names without a session number are
/// left to Windows until the next restart.
fn network_session_name(product: &str, identifier: &str, logon_session: Option<u32>) -> String {
    match logon_session {
        Some(session) => format!("{product} Network ({identifier}; session {session})"),
        None => format!("{product} Network ({identifier})"),
    }
}
pub(crate) fn stop_network_session() {
    if NETWORK_OWNED.swap(false, Ordering::AcqRel)
        && let Some(session) = NETWORK_SESSION.get()
    {
        goodgood_core::net_process::stop_session(session);
    }
}
/// The rules runner that owns the power arbiter. Set once at startup outside test runs.
static POWER_RULES: OnceLock<Arc<RuleRunner>> = OnceLock::new();
/// Restores the power plan GoodGood switched. Called from the app quit handler
/// (which also runs synchronously on Windows session end before the message
/// loop exits), from the updater's `process::exit`, and at the end of `run`.
/// Safe to call more than once and does not wait for the rules worker.
pub(crate) fn release_power_rules() {
    if let Some(rules) = POWER_RULES.get() {
        rules.release_power();
    }
}
pub struct HistoryDir(pub PathBuf);
pub struct AppState {
    sampler: Sampler,
    elevated: bool,
    task_manager_start: bool,
    meta: Arc<MetaStore>,
    signatures: Arc<goodgood_core::SignatureStore>,
    /// Whether snapshots map listening ports onto their processes.
    listening_ports: Arc<AtomicBool>,
    /// Whether signatures may be checked in the background: not in a test
    /// instance, which would read the desktop's programs beside every check.
    signature_checks: bool,
    dump_cancel: commands::DumpCancel,
    folder_usage: commands::FolderUsage,
    services: ServiceCatalog,
    rules: Arc<RuleRunner>,
    traffic: goodgood_app::traffic::Traffic,
    /// Chrome profile opened through the capture proxy (`open_traffic_browser`).
    traffic_profile: std::path::PathBuf,
}
#[derive(Default)]
pub struct Latest(pub RwLock<Option<Arc<Snapshot>>>);
#[derive(Clone)]
pub struct Options {
    pub hidden: bool,
    pub identifier: String,
    pub fixture: Option<PathBuf>,
    pub page: String,
    pub stop_after: Option<u64>,
    pub test: bool,
    pub control_stdin: bool,
    /// A file or folder opened from Explorer's context menu.
    pub find_lockers: Option<String>,
    /// Asked for by the GoodGood before this one.
    pub next: Option<admin::Continue>,
    pub width: f32,
    pub height: f32,
}
impl Options {
    fn parse() -> Self {
        let args: Vec<_> = std::env::args().collect();
        let value = |name: &str| {
            args.iter()
                .position(|s| s == name)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        let fixture = value("--fixture").map(PathBuf::from);
        let identifier = value("--identifier").unwrap_or_else(|| {
            if cfg!(debug_assertions) {
                goodgood_app::config::development_identifier(env!("CARGO_MANIFEST_DIR"))
            } else {
                goodgood_app::config::identifier().into()
            }
        });
        let window = &goodgood_app::config::manifest()["window"];
        Self {
            hidden: args.iter().any(|s| s == "--hidden"),
            test: args.iter().any(|s| s == "--test") || fixture.is_some(),
            control_stdin: args.iter().any(|s| s == "--control-stdin"),
            find_lockers: commands::explorer_menu::find_lockers_path(&args),
            identifier,
            fixture,
            next: admin::audit_continue(&args),
            page: value("--page").unwrap_or_default(),
            stop_after: value("--stop-after").and_then(|s| s.parse().ok()),
            width: value("--width")
                .and_then(|s| s.parse().ok())
                .unwrap_or(window["width"].as_f64().expect("configured window width") as f32),
            height: value("--height")
                .and_then(|s| s.parse().ok())
                .unwrap_or(window["height"].as_f64().expect("configured window height") as f32),
        }
    }
}

pub fn run() -> anyhow::Result<()> {
    // Development builds never install the per-account administrator grant.
    goodgood_service::admin::configure_support(!cfg!(debug_assertions));
    for mode in [
        updater::run_mode,
        packaging::run_mode,
        installer::run_mode,
        explorer::run_mode,
        tasks::run_mode,
        commands::editors::run_mode,
    ] {
        if let Some(code) = mode() {
            std::process::exit(code);
        }
    }
    if let Some(code) = goodgood_service::taskmgr::run_mode(ASSETS) {
        std::process::exit(code);
    }
    if let Some(code) = goodgood_service::run_mode() {
        std::process::exit(code);
    }
    if let Some(code) = cli::run_mode() {
        std::process::exit(code);
    }
    let mut options = Options::parse();
    anyhow::ensure!(
        !options.test || options.identifier != goodgood_app::config::identifier(),
        "tests require an isolated identifier"
    );
    anyhow::ensure!(
        goodgood_app::config::valid_identifier(&options.identifier),
        "invalid application identifier"
    );
    anyhow::ensure!(
        options.width.is_finite()
            && options.height.is_finite()
            && options.width > 0.
            && options.height > 0.,
        "invalid window dimensions"
    );
    // The AI client's bridge speaks MCP over stdio and asks the running
    // instance: no elevation, instance or window.
    if let Some(code) = automation::run_mode(&options.identifier) {
        std::process::exit(code);
    }
    let _ = NETWORK_SESSION.set(network_session_name(
        goodgood_app::config::product_name(),
        &options.identifier,
        platform::logon_session(),
    ));
    if let Some(code) = goodgood_service::admin::run_mode(&options.identifier) {
        std::process::exit(code);
    }
    let host = Host::new(options.identifier.clone());
    if std::env::args().any(|a| leftovers::is_close_arg(&a)) {
        leftovers::close_copies(&options.identifier);
        return Ok(());
    }
    let launch_args = std::env::args().collect::<Vec<_>>();
    match admin::route_after_desktop_check(platform::require_interactive_desktop(), || {
        admin::wait_for_previous(&launch_args);
        admin::route(&options.identifier, &launch_args)
    }) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(session) => {
            if let Ok(directory) = host.path().app_log_dir()
                && logging::init(
                    directory.join("diagnostics"),
                    std::env::args().any(|arg| arg == "--startup-trace"),
                )
                .is_ok()
            {
                log::error!(
                    "cannot start desktop interface: window station is not interactive; session={}; station_flags={}",
                    session.session_label(),
                    session.station_flags_label(),
                );
                log::logger().flush();
            }
            return Err(anyhow::anyhow!("{session}"));
        }
    }
    let _owner = match instance::acquire(&options.identifier, &launch_args) {
        Ok(Some(owner)) => owner,
        Ok(None) => {
            commands::autostart::repair_once(goodgood_app::config::product_name());
            return Ok(());
        }
        Err(error) => {
            error.report();
            return Err(anyhow::anyhow!(
                "single-instance startup failed: HRESULT={:#x}",
                error.code().0
            ));
        }
    };
    catalog::register();
    let config_dir = host.path().app_config_dir()?;
    let settings_path = config_dir.join("settings.json");
    let had_settings = settings_path.exists();
    let settings = SettingsStore::load(settings_path);
    catalog::set_locale(settings.get().language.resolve());
    // Before the event loop creates the graphics device.
    let hardware_acceleration = settings.get().hardware_acceleration;
    gpui_kit::gpui::set_windows_software_rendering(!hardware_acceleration);
    logging::init(
        host.path().app_log_dir()?.join("diagnostics"),
        std::env::args().any(|arg| arg == "--startup-trace"),
    )?;
    // A new version first reading settings saved by an older one backs them up
    // once; a failure is logged and does not delay startup.
    if had_settings && settings.get().seen_version != env!("CARGO_PKG_VERSION") {
        let preferences = goodgood_app::preferences::load(&config_dir.join("preferences.json"))
            .unwrap_or_default();
        match host.path().app_local_data_dir() {
            Ok(local) => {
                goodgood_app::settings::backup::ensure_update_backup(
                    &goodgood_app::settings::backup::folder(&local),
                    &settings.get(),
                    &preferences,
                    env!("GOODGOOD_VERSION"),
                    goodgood_app::settings::transfer::now_unix_secs(),
                );
            }
            Err(error) => goodgood_core::diagnostics::warn(
                "create settings backup",
                format!(
                    "reason=update; error=io; detail={}",
                    goodgood_core::diagnostics::failure(&error.to_string())
                ),
            ),
        }
    }
    log::info!(
        "GoodGood {} started; renderer=GPUI; hardware_acceleration={}; hidden={}; isolated_test={}",
        env!("GOODGOOD_VERSION"),
        hardware_acceleration,
        options.hidden,
        options.test
    );
    let elevated = goodgood_core::privilege::is_elevated();
    diagnostics::log_environment(elevated);
    if !options.test {
        // Refresh the command of an Explorer menu entry the user turned on;
        // server SKUs and machines where it was never enabled are untouched.
        commands::explorer_menu::repair_if_registered(&host);
    }
    if !options.test {
        diagnostics::log_privileged_state();
    }
    if !options.test {
        goodgood_core::privilege::raise_self_priority();
        if elevated {
            goodgood_core::privilege::enable_debug_privilege();
        }
    }
    let meta = goodgood_core::diagnostics::startup_phase("host.metadata", MetaStore::new);
    // A fixture's programs are made up: there is nothing to check.
    let signatures = if options.fixture.is_some() {
        goodgood_core::SignatureStore::inactive()
    } else {
        goodgood_core::SignatureStore::new()
    };
    let signature_checks = !options.test
        || std::env::var_os("GOODGOOD_TEST_SIGNATURES").is_some_and(|value| value == "1");
    let images = if options.fixture.is_some() {
        goodgood_core::image_state::ImageStore::inactive()
    } else {
        goodgood_core::image_state::ImageStore::new()
    };
    let listening_ports = Arc::new(AtomicBool::new(false));
    let rules = Arc::new(RuleRunner::spawn(elevated));
    // The guard must read the marker (and set the sampler hold) before the
    // sampler thread builds its disk collector.
    let local_data = host.path().app_local_data_dir()?;
    host.manage(goodgood_core::hardware::disk_details::guard::Guard::open(
        local_data.join(goodgood_core::hardware::disk_details::guard::MARKER_FILE),
    ));
    if !options.test {
        // Recovers a plan switch an earlier run never restored, then arms the
        // power rules. Test instances never touch the machine's power plan.
        rules.enable_power(local_data.join(goodgood_core::power::MARKER_FILE));
        let _ = POWER_RULES.set(rules.clone());
        // Rule events are kept in a file only while history recording is on.
        // Test instances run no rules and never create the file.
        rules.enable_events(
            local_data.join(goodgood_core::rules::events::FILE_NAME),
            settings.get().history,
        );
    }
    let sampler = if options.fixture.is_some() {
        log::info!(target: "goodgood_startup", "phase=host.sampler; fixture=true; native_collection=false");
        Sampler::inactive()
    } else {
        Sampler::spawn(
            {
                let meta = meta.clone();
                let signatures = signatures.clone();
                let listening_ports = listening_ports.clone();
                let images = images.clone();
                let test = options.test;
                move || {
                    let mut collector =
                        goodgood_core::diagnostics::startup_phase("collector.construct", || {
                            Collector::new(meta)
                        });
                    collector.set_signatures(signatures);
                    collector.set_listening_ports(listening_ports);
                    collector.set_image_states(images);
                    if !test {
                        collector.defer_process_network(
                            NETWORK_SESSION.get().expect("network identity initialized"),
                            elevated,
                            |owned| NETWORK_OWNED.store(owned, Ordering::Release),
                        );
                    }
                    collector
                }
            },
            rules.clone(),
        )
    };
    let task_manager_start =
        goodgood_service::taskmgr::ready::queue(&std::env::args().collect::<Vec<_>>());
    options.hidden |= task_manager_start;
    let traffic = goodgood_app::traffic::Traffic::new(&local_data);
    host.manage(AppState {
        sampler,
        elevated,
        task_manager_start,
        meta,
        signatures,
        listening_ports,
        signature_checks,
        dump_cancel: commands::DumpCancel::default(),
        folder_usage: commands::FolderUsage::default(),
        services: ServiceCatalog::default(),
        rules,
        traffic,
        traffic_profile: local_data.join("traffic").join("browser-profile"),
    });
    host.manage(settings);
    host.manage(hotkey::HotkeyState::default());
    host.manage(hotkey::KillHotkeyState::default());
    host.manage(hotkey::ExtraHotkeysState::default());
    host.manage(audio_actions::AudioActionState::default());
    host.manage(Latest::default());
    // Opens no pipe by itself: the containers page asks for each round.
    host.manage(goodgood_core::docker::Shared::default());
    let history = local_data.join("history");
    if !options.test {
        goodgood_core::history::prune_expired(&history);
        goodgood_core::history::start_compression(history.clone());
    }
    leftovers::remove_webview_data(local_data);
    host.manage(HistoryDir(history.clone()));
    let saved = host.state::<SettingsStore>().get();
    let state = host.state::<AppState>();
    if !options.test {
        state.rules.set_rules(saved.rules.clone());
        state
            .sampler
            .send(Control::SetHistoryDir(saved.history.then_some(history)));
        state
            .sampler
            .send(Control::SetKernelSensors(saved.kernel_sensors));
    }
    state.sampler.send(saved.background_intervals());
    state.sampler.send(Control::Subscribe(Channel::new({
        let host = host.clone();
        let test = options.test;
        move |snapshot: Snapshot| {
            diagnostics::log_hardware_once(&snapshot);
            if !test || shell::test_tray_delay().is_some() {
                shell::set_tray_sample(&host, &snapshot);
            }
            *host.state::<Latest>().0.write().unwrap() = Some(Arc::new(snapshot));
            host.wake();
            Ok(())
        }
    })));
    drop(state);
    if task_manager_start && !options.test {
        let host = host.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(15));
            if !TASKMGR_COMPLETED.load(Ordering::Acquire) {
                log::error!("task manager launch timed out before first frame");
                host.exit(1);
            }
        });
    }
    updater::init(&host);
    options.hidden |= updater::take_relaunch_hidden(&host);
    if let Some(seconds) = options.stop_after {
        let host = host.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            host.exit(0);
        });
    }
    let output = goodgood_core::diagnostics::startup_phase("graphics.event-loop", || {
        frontend::run(host.clone(), options)
    });
    commands::devices::finish_dropout_stop();
    commands::shutdown_dump(host.state::<AppState>());
    automation::shutdown();
    shell::shutdown(&host);
    instance::shutdown(&host);
    release_power_rules();
    stop_network_session();
    output
}

#[cfg(test)]
mod tests {
    use super::network_session_name;

    /// Two users signed in at once may both run GoodGood as administrator; each
    /// start stops only the ETW session it finds under its own name.
    #[test]
    fn each_logon_session_has_a_network_session_name_of_its_own() {
        let name = |session| network_session_name("GoodGood", "dev.goodgood.taskmanager", session);
        assert_ne!(name(Some(1)), name(Some(2)));
        assert_ne!(name(Some(1)), name(Some(11)));
        assert_ne!(name(Some(1)), name(None));
        assert_eq!(name(Some(2)), name(Some(2)), "a restart finds its leftover");
        assert_ne!(
            name(Some(1)),
            network_session_name("GoodGood", "dev.goodgood.taskmanager.test.x", Some(1))
        );
        // ETW logger names may have at most 1024 characters; identifiers are at
        // most 128, and the rest of the name is fixed.
        let longest = network_session_name(
            goodgood_app::config::product_name(),
            &"a".repeat(128),
            Some(u32::MAX),
        );
        assert!(
            longest.encode_utf16().count() < 1024,
            "{} chars",
            longest.encode_utf16().count()
        );
    }
}
