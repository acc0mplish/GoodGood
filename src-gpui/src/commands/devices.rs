//! Device list reads, change notifications and Device Manager launch.
//!
//! The core returns devices whose display name and instance ID are private
//! text. The screen needs both, so the adapter copies them into a screen-only
//! record here; the record is sent with the command response and is never
//! written to preferences or diagnostic logs. Instance IDs and user-given
//! names stay out of the list copy and the hardware ID copy built by the
//! frontend.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goodgood_core::devices::{self, Device, DeviceBus, DeviceKind, DeviceLink, DriverInfo};
use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

/// How often the watch thread checks the stop flag between change waits.
const WATCH_POLL: Duration = Duration::from_millis(100);

/// One devnode as the screen receives it, with its private display text.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceView {
    pub group: u32,
    pub kind: DeviceKind,
    pub bus: DeviceBus,
    /// Friendly name Windows shows; it can be a name the user gave the device.
    pub display_name: Option<String>,
    /// The devnode's instance ID, which can carry a serial number or address.
    pub instance_id: String,
    pub manufacturer: Option<String>,
    pub description: Option<String>,
    pub hardware_id: Option<String>,
    pub problem_code: Option<u32>,
    pub software: bool,
    pub driver: Option<DriverInfo>,
    pub link: Option<DeviceLink>,
}

impl From<Device> for DeviceView {
    fn from(device: Device) -> Self {
        Self {
            group: device.group,
            kind: device.kind,
            bus: device.bus,
            display_name: device.display_name.map(|name| name.as_str().to_owned()),
            instance_id: device.instance_id.as_str().to_owned(),
            manufacturer: device.manufacturer,
            description: device.description,
            hardware_id: device.hardware_id,
            problem_code: device.problem_code,
            software: device.software,
            driver: device.driver,
            link: device.link,
        }
    }
}

impl std::fmt::Debug for DeviceView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceView")
            .field("group", &self.group)
            .field("kind", &self.kind)
            .field("bus", &self.bus)
            .field(
                "display_name",
                &self.display_name.as_ref().map(|_| "PrivateText(<hidden>)"),
            )
            .field("instance_id", &"PrivateText(<hidden>)")
            .field("manufacturer", &self.manufacturer)
            .field("description", &self.description)
            .field("hardware_id", &self.hardware_id)
            .field("problem_code", &self.problem_code)
            .field("software", &self.software)
            .field("driver", &self.driver)
            .field("link", &self.link)
            .finish()
    }
}

/// Reads every present device on the caller's worker thread.
///
/// A panic inside a CfgMgr32 call becomes a read failure instead of taking the
/// command thread down without an answer.
pub(crate) fn list_devices() -> Result<Vec<DeviceView>, String> {
    let devices = std::panic::catch_unwind(devices::list).map_err(|_| "readFailed".to_owned())?;
    Ok(devices.into_iter().map(DeviceView::from).collect())
}

fn system_directory() -> Option<String> {
    let mut buffer = [0u16; 1024];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    (length > 0 && length < buffer.len()).then(|| String::from_utf16_lossy(&buffer[..length]))
}

fn device_manager_command(system: &str) -> String {
    let base = system.trim_end_matches(['\\', '/']);
    let mmc = format!(r"{base}\mmc.exe");
    let console = format!(r"{base}\devmgmt.msc");
    format!(
        "{} {}",
        crate::tasks::quote(&mmc),
        crate::tasks::quote(&console)
    )
}

/// Opens Device Manager with standard rights through the shared task launch
/// path, using the full paths of mmc.exe and devmgmt.msc in the system folder.
pub(crate) fn open_device_manager(host: crate::native_runtime::Host) -> Result<(), String> {
    let system =
        system_directory().ok_or_else(|| goodgood_core::tr!("devicesPage.openFailed", code = 0))?;
    let owner = host
        .get_window("main")
        .and_then(|window| window.hwnd().ok())
        .map_or(0, |handle| handle.0 as usize);
    crate::tasks::launch(owner, device_manager_command(&system), false)
        .map_err(|error| goodgood_core::tr!("devicesPage.openFailed", code = error.code))
}

struct Watch {
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
}

impl Watch {
    fn is_running(&self) -> bool {
        self.alive.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire)
    }
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

/// Starts the single device change subscription. The thread owns the
/// subscription and unregisters it on its own thread, so stopping never blocks
/// the screen thread.
pub(crate) fn watch_devices(host: crate::native_runtime::Host) -> Result<(), String> {
    let mut slot = WATCH.lock().unwrap_or_else(|error| error.into_inner());
    if slot.as_ref().is_some_and(Watch::is_running) {
        return Ok(());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicBool::new(true));
    let thread_stop = stop.clone();
    let thread_alive = alive.clone();
    let spawn = std::thread::Builder::new()
        .name("goodgood-device-watch-ui".into())
        .spawn(move || {
            let Some(watch) = devices::DeviceWatch::subscribe() else {
                thread_alive.store(false, Ordering::Release);
                return;
            };
            while !thread_stop.load(Ordering::Acquire) {
                if watch.changed_timeout(WATCH_POLL) {
                    if thread_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = host.emit("devices-changed", serde_json::json!({}));
                }
            }
            drop(watch);
            thread_alive.store(false, Ordering::Release);
        });
    if spawn.is_err() {
        return Err("watchFailed".into());
    }
    *slot = Some(Watch { stop, alive });
    Ok(())
}

/// Signals the watch thread to stop and return its subscription; it does not
/// wait for the thread.
pub(crate) fn stop_watch() {
    let watch = WATCH
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(watch) = watch {
        watch.stop.store(true, Ordering::Release);
    }
}

pub(crate) fn stop_devices_watch() -> Result<(), String> {
    stop_watch();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DeviceView, device_manager_command, stop_watch};
    use goodgood_core::devices::{DeviceBus, DeviceKind};
    use serde_json::json;

    #[test]
    fn device_manager_uses_full_system_paths() {
        assert_eq!(
            device_manager_command(r"C:\Windows\System32"),
            r#""C:\Windows\System32\mmc.exe" "C:\Windows\System32\devmgmt.msc""#
        );
        assert_eq!(
            device_manager_command(r"C:\Windows\System32\\"),
            r#""C:\Windows\System32\mmc.exe" "C:\Windows\System32\devmgmt.msc""#
        );
    }

    #[test]
    fn screen_record_carries_private_text_but_debug_output_does_not() {
        let view = DeviceView {
            group: 3,
            kind: DeviceKind::Mouse,
            bus: DeviceBus::Usb,
            display_name: Some("Emily's Mouse".into()),
            instance_id: r"USB\VID_045E&PID_0825\EMILYSERIAL".into(),
            manufacturer: Some("Contoso".into()),
            description: Some("USB Optical Mouse".into()),
            hardware_id: Some(r"USB\VID_045E&PID_0825".into()),
            problem_code: Some(0),
            software: false,
            driver: None,
            link: None,
        };
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["displayName"], "Emily's Mouse");
        assert_eq!(json["instanceId"], r"USB\VID_045E&PID_0825\EMILYSERIAL");
        let debug = format!("{view:?}");
        for hidden in ["Emily", "EMILYSERIAL"] {
            assert!(!debug.contains(hidden), "Debug leaked {hidden}");
        }
        assert_eq!(
            serde_json::to_value(json!({
                "group": 3,
                "kind": "mouse",
                "bus": "usb",
            }))
            .unwrap()["kind"],
            "mouse"
        );
    }

    #[test]
    fn stopping_without_a_watch_is_safe() {
        stop_watch();
        stop_watch();
    }
}
