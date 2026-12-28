//! `--cli devices`: the device list as console text, the save struct as JSON,
//! or a CSV/HTML report file. No elevation, service or window is needed.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use goodgood_core::devices::{
    export::{self, Options, Report},
    inventory,
};
use goodgood_core::{i18n, tr};
use serde_json::json;

use super::{CliError, local_time, table, value, write_json, write_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Csv,
    Html,
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Show { json: bool, all: bool },
    Save(Save),
}

#[derive(Debug, PartialEq, Eq)]
struct Save {
    json: bool,
    all: bool,
    out: PathBuf,
    overwrite: bool,
}

pub(super) fn cmd_devices(
    args: &[String],
    json: bool,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    match parse(args, json)? {
        Command::Show { json, all } => {
            let inventory = inventory::read();
            let now = now_ms();
            let report = export::build_with_read_at(&inventory, all, now, now);
            show(&report, json, local_time(now), out)
        }
        Command::Save(request) => save(&request, out),
    }
}

/// Parsed in full before the device list is read.
fn parse(args: &[String], mut json: bool) -> Result<Command, CliError> {
    let mut all = false;
    let mut out = None;
    let mut overwrite = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--all" => {
                all = true;
                index += 1;
            }
            "--out" => {
                let given = value(args, &mut index, "--out")?;
                if given.is_empty() {
                    return Err(invalid("--out", given));
                }
                out = Some(PathBuf::from(given));
            }
            "--overwrite" => {
                overwrite = true;
                index += 1;
            }
            other => return Err(CliError::usage(tr!("cli.unknownOption", option = other))),
        }
    }
    match out {
        Some(out) => Ok(Command::Save(Save {
            json,
            all,
            out,
            overwrite,
        })),
        None => Ok(Command::Show { json, all }),
    }
}

fn invalid(option: &str, given: &str) -> CliError {
    CliError::usage(tr!("cli.invalidValue", option = option, value = given))
}

fn format_of(path: &Path) -> OutputFormat {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if extension.eq_ignore_ascii_case("csv") => OutputFormat::Csv,
        _ => OutputFormat::Html,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn show(
    report: &Report,
    json: bool,
    created_at: Option<String>,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    if json {
        return write_json(out, &export::json(report));
    }
    let options = Options {
        read_at: created_at.clone(),
        created_at,
    };
    let console = export::console(report, &i18n::text, &options);
    let table = table(&console.headers, &console.rows);
    write_text(
        out,
        format!("{}\n{table}\n{}", console.before, console.after).trim_end(),
    )
}

fn save(request: &Save, out: &mut dyn Write) -> Result<(), CliError> {
    // Checked before reading the device list, which can take a moment;
    // `export::save` still refuses if the file appears meanwhile.
    if !request.overwrite && request.out.exists() {
        return Err(exists(&request.out));
    }
    let inventory = inventory::read();
    let now = now_ms();
    let report = export::build_with_read_at(&inventory, request.all, now, now);
    save_report(request, &report, local_time(now), out)
}

fn save_report(
    request: &Save,
    report: &Report,
    created_at: Option<String>,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let format = format_of(&request.out);
    let options = Options {
        read_at: created_at.clone(),
        created_at,
    };
    let contents = match format {
        OutputFormat::Csv => export::csv(report, &i18n::text, &options),
        OutputFormat::Html => export::html(report, &i18n::text, &options),
    };
    export::save(&request.out, &contents, request.overwrite).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists && !request.overwrite {
            exists(&request.out)
        } else {
            CliError::runtime(tr!(
                "cli.devices.writeFailed",
                path = request.out.display().to_string(),
                error = error.to_string()
            ))
        }
    })?;
    let path = request.out.display().to_string();
    if request.json {
        return write_json(
            out,
            &json!({
                "out": path,
                "format": match format {
                    OutputFormat::Csv => "csv",
                    OutputFormat::Html => "html",
                },
                "includeSoftware": request.all,
                "summary": report.summary,
            }),
        );
    }
    write_text(out, &tr!("cli.devices.saved", path = path))
}

fn exists(path: &Path) -> CliError {
    CliError::runtime(tr!("cli.devices.exists", path = path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use goodgood_core::{
        devices::{
            DeviceBus, DeviceKind,
            export::{
                BiosReport, BoardReport, DeviceReport, ProcessorReport, Report, Summary,
                SystemReport,
            },
            judge::Outcome,
        },
        i18n::Locale,
    };

    use super::*;
    use crate::cli::ErrorKind;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn sample() -> Report {
        Report {
            created_at: 0,
            read_at: 0,
            summary: Summary {
                total: 2,
                included: 2,
                excluded_software: 0,
                software: 0,
                problems: 0,
                slow: 1,
                disabled: 0,
            },
            links: goodgood_core::devices::LinkReadStatus::Complete,
            system: SystemReport {
                board: BoardReport {
                    manufacturer: Some("Contoso".to_owned()),
                    product: Some("Board".to_owned()),
                    version: None,
                },
                bios: BiosReport {
                    manufacturer: None,
                    version: None,
                    release_date: None,
                },
                processor: ProcessorReport {
                    manufacturer: None,
                    name: Some("Example CPU".to_owned()),
                    socket: None,
                    cores: 8,
                    threads: 16,
                    base_mhz: 3000,
                    max_mhz: 0,
                },
                memory_modules: Vec::new(),
                virtual_machine: None,
            },
            devices: vec![
                DeviceReport {
                    kind: DeviceKind::Storage,
                    bus: DeviceBus::Usb,
                    software: false,
                    manufacturer: Some("Contoso".to_owned()),
                    model: Some("<Slow Disk>".to_owned()),
                    current_speed: Some(goodgood_core::devices::LinkSpeed::Usb { mbps: 480 }),
                    maximum_speed: Some(goodgood_core::devices::LinkSpeed::Usb { mbps: 5_000 }),
                    port_maximum: None,
                    problem_code: Some(0),
                    problem: None,
                    judgment: Some(goodgood_core::devices::judge::Judgment {
                        outcome: Outcome::Problem,
                        reason: goodgood_core::devices::judge::Reason::UsbCauseUnknown,
                    }),
                    driver_version: Some("1.0".to_owned()),
                    driver_date: Some("2024-01-01".to_owned()),
                    driver_provider: Some("Contoso".to_owned()),
                    hardware_id: Some("USB\\VID_045E&PID_0825".to_owned()),
                },
                DeviceReport {
                    kind: DeviceKind::Earbuds,
                    bus: DeviceBus::Bluetooth,
                    software: false,
                    manufacturer: None,
                    model: None,
                    current_speed: None,
                    maximum_speed: None,
                    port_maximum: None,
                    problem_code: Some(0),
                    problem: None,
                    judgment: None,
                    driver_version: None,
                    driver_date: None,
                    driver_provider: None,
                    hardware_id: None,
                },
            ],
        }
    }

    #[test]
    fn options_parse_and_wrong_arguments_are_usage_errors() {
        assert_eq!(
            parse(&[], false).unwrap(),
            Command::Show {
                json: false,
                all: false
            }
        );
        assert_eq!(
            parse(&args(&["--json", "--all"]), false).unwrap(),
            Command::Show {
                json: true,
                all: true
            }
        );
        let Command::Save(save) = parse(
            &args(&["--out", "devices.CSV", "--all", "--overwrite"]),
            false,
        )
        .unwrap() else {
            panic!("expected a save request");
        };
        assert_eq!(save.out, PathBuf::from("devices.CSV"));
        assert!(save.all && save.overwrite && !save.json);
        assert_eq!(format_of(Path::new("devices.CSV")), OutputFormat::Csv);
        assert_eq!(format_of(Path::new("devices.html")), OutputFormat::Html);
        assert_eq!(format_of(Path::new("devices.txt")), OutputFormat::Html);

        for wrong in [&["--out"][..], &["--out", ""], &["--unknown"]] {
            let error = parse(&args(wrong), false).expect_err("usage error");
            assert_eq!(error.kind, ErrorKind::Usage, "{wrong:?}");
        }
    }

    #[test]
    fn text_and_json_output_use_the_save_struct_without_private_fields() {
        crate::catalog::register();
        let report = sample();
        let mut text = Vec::new();
        show(&report, false, Some("2026-12-28".to_owned()), &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains(&i18n::text("devicesReport.counts.total")));
        assert!(text.contains("<Slow Disk>"));
        assert!(text.contains("2026-12-28"));
        assert!(!text.contains("displayName") && !text.contains("instanceId"));
        assert!(!text.contains("Hong"));

        let mut json_out = Vec::new();
        show(&report, true, None, &mut json_out).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(value["summary"]["slow"], 1);
        assert_eq!(value["devices"][0]["kind"], "storage");
        assert!(value["devices"][0].get("displayName").is_none());
        assert!(value["devices"][0].get("instanceId").is_none());
        let top: std::collections::BTreeSet<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            top,
            std::collections::BTreeSet::from([
                "createdAt",
                "readAt",
                "devices",
                "links",
                "summary",
                "system"
            ])
        );
        let device: std::collections::BTreeSet<&str> = value["devices"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            device,
            std::collections::BTreeSet::from([
                "bus",
                "currentSpeed",
                "driverDate",
                "driverProvider",
                "driverVersion",
                "hardwareId",
                "judgment",
                "kind",
                "manufacturer",
                "maximumSpeed",
                "model",
                "portMaximum",
                "problem",
                "problemCode",
                "software"
            ])
        );
    }

    #[test]
    fn cli_output_uses_the_same_device_groups_as_the_page() {
        crate::catalog::register();
        let make = |group: u32, kind: DeviceKind, description: &str, hardware: Option<&str>| {
            goodgood_core::devices::Device {
                group,
                kind,
                bus: DeviceBus::Usb,
                display_name: None,
                manufacturer: Some("Contoso".to_owned()),
                description: Some(description.to_owned()),
                hardware_id: hardware.map(str::to_owned),
                parent: None,
                instance_id: goodgood_core::devices::inventory::private_text(format!(
                    "TEST\\DEVICE\\{group}"
                )),
                problem_code: Some(0),
                software: false,
                driver: None,
                link: None,
            }
        };
        let inventory = inventory::build(
            goodgood_core::devices::DeviceList {
                devices: vec![
                    make(
                        1,
                        DeviceKind::Mouse,
                        "Grouped Model",
                        Some("USB\\VID_1111&PID_2222"),
                    ),
                    make(1, DeviceKind::Keyboard, "Grouped Interface", None),
                ],
                links: goodgood_core::devices::LinkReadStatus::Complete,
                ports: Default::default(),
            },
            goodgood_core::smbios::Smbios::default(),
            None,
        );
        let report = export::build(&inventory, false, 0);
        assert_eq!(report.devices.len(), 1);
        let mut json_out = Vec::new();
        show(&report, true, None, &mut json_out).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(value["devices"].as_array().unwrap().len(), 1);
        assert_eq!(value["summary"]["included"], 1);
        assert_eq!(value["summary"]["total"], 1);
        assert_eq!(value["devices"][0]["model"], "Grouped Model");
        let mut text_out = Vec::new();
        show(&report, false, None, &mut text_out).unwrap();
        let text = String::from_utf8(text_out).unwrap();
        assert_eq!(text.matches("Grouped Model").count(), 1);
        assert!(!text.contains("Grouped Interface"));
        assert!(text.contains(&format!(
            "{}: 1",
            i18n::text("devicesReport.counts.included")
        )));
    }

    #[test]
    fn json_output_fields_are_unchanged_with_performance_identities() {
        crate::catalog::register();
        let device = goodgood_core::devices::Device {
            group: 0,
            kind: DeviceKind::Storage,
            bus: DeviceBus::Usb,
            display_name: None,
            manufacturer: Some("Contoso".to_owned()),
            description: Some("Disk".to_owned()),
            hardware_id: None,
            parent: None,
            instance_id: goodgood_core::devices::inventory::private_text(r"TEST\DISK\1".to_owned()),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
        };
        let mut inventory = inventory::build(
            goodgood_core::devices::DeviceList {
                devices: vec![device],
                links: goodgood_core::devices::LinkReadStatus::Complete,
                ports: Default::default(),
            },
            goodgood_core::smbios::Smbios::default(),
            None,
        );
        let plain = export::build(&inventory, true, 0);
        inventory.devices[0].performance = goodgood_core::devices::PerformanceIdentity {
            disk_number: Some(3),
            adapter_luid: Some("7001".to_owned()),
            interface_id: Some("2".to_owned()),
        };
        let identified = export::build(&inventory, true, 0);
        let encoded = |report: &Report| {
            let mut out = Vec::new();
            show(report, true, None, &mut out).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
            let mut keys: Vec<String> = value
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            keys.sort();
            let mut device_keys: Vec<String> = value["devices"][0]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            device_keys.sort();
            (keys, device_keys)
        };
        assert_eq!(encoded(&plain), encoded(&identified));
        let mut out = Vec::new();
        show(&identified, true, None, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        for hidden in ["performance", "diskNumber", "adapterLuid", "interfaceId"] {
            assert!(!text.contains(hidden), "CLI JSON leaked {hidden}");
        }
    }

    #[test]
    fn cli_reports_record_the_query_time_as_the_read_time() {
        crate::catalog::register();
        let inventory = inventory::build(
            goodgood_core::devices::DeviceList {
                devices: Vec::new(),
                links: goodgood_core::devices::LinkReadStatus::Complete,
                ports: Default::default(),
            },
            goodgood_core::smbios::Smbios::default(),
            None,
        );
        let now = 1_800_000_000_123i64;
        let report = export::build_with_read_at(&inventory, false, now, now);
        assert_eq!(report.created_at, now);
        assert_eq!(report.read_at, now);
        let mut json_out = Vec::new();
        show(&report, true, None, &mut json_out).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(value["createdAt"], now);
        assert_eq!(value["readAt"], now);
        let mut text_out = Vec::new();
        show(&report, false, Some("2026-12-28".to_owned()), &mut text_out).unwrap();
        let text = String::from_utf8(text_out).unwrap();
        assert!(text.contains(&format!(
            "{}: 2026-12-28",
            i18n::text("devicesReport.readAt")
        )));
        assert!(text.contains(&format!(
            "{}: 2026-12-28",
            i18n::text("devicesReport.createdAt")
        )));
    }

    #[test]
    fn saving_picks_the_format_and_keeps_existing_files_unless_asked() {
        crate::catalog::register();
        let directory =
            std::env::temp_dir().join(format!("goodgood-cli-devices-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let report = sample();
        let csv_path = directory.join("devices.csv");
        let mut out = Vec::new();
        save_report(
            &Save {
                json: false,
                all: false,
                out: csv_path.clone(),
                overwrite: false,
            },
            &report,
            Some("2026-12-28".to_owned()),
            &mut out,
        )
        .unwrap();
        let saved = fs::read_to_string(&csv_path).unwrap();
        assert!(saved.starts_with('\u{feff}'));
        assert!(saved.contains(&i18n::text("devicesReport.createdAt")));
        let html_path = directory.join("devices.html");
        let mut out = Vec::new();
        save_report(
            &Save {
                json: true,
                all: true,
                out: html_path.clone(),
                overwrite: false,
            },
            &report,
            Some("2026-12-28".to_owned()),
            &mut out,
        )
        .unwrap();
        let confirmation: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(confirmation["format"], "html");
        assert_eq!(confirmation["includeSoftware"], true);
        let page = fs::read_to_string(&html_path).unwrap();
        assert!(page.starts_with("<!doctype html>"));
        assert!(page.contains("&lt;Slow Disk&gt;"));

        let mut out = Vec::new();
        let error = save_report(
            &Save {
                json: false,
                all: false,
                out: csv_path.clone(),
                overwrite: false,
            },
            &report,
            None,
            &mut out,
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Runtime);
        save_report(
            &Save {
                json: false,
                all: false,
                out: csv_path.clone(),
                overwrite: true,
            },
            &report,
            None,
            &mut out,
        )
        .unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn every_cli_devices_key_is_in_every_catalog() {
        crate::catalog::register();
        for locale in Locale::ALL {
            for key in [
                "cli.devices.exists",
                "cli.devices.saved",
                "cli.devices.writeFailed",
            ] {
                assert_ne!(i18n::text_in(locale, key), key, "{locale:?}: {key}");
            }
        }
    }
}
