//! External storage removal notifications and the dropout watcher (HW-12).
//!
//! The watcher is created only when dropout recording is enabled; before that
//! there are no threads, handles or notifications. It registers one disk
//! interface notification for arrivals and removals and one handle notification
//! per external storage device for safe-remove requests.
//!
//! A handle notification callback only closes the device handle synchronously
//! on `DEVICEQUERYREMOVE`/removal and sends a command to the watcher thread.
//! `CM_Unregister_Notification` is never called inside a callback. After
//! `DEVICEQUERYREMOVEFAILED` the watcher thread unregisters the old handle
//! registration, opens a new access-0 handle and registers it again. Internal
//! disks are rejected from PnP properties before any handle is opened.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_NOTIFY_ACTION,
    CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL,
    CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE, CM_NOTIFY_ACTION_DEVICEREMOVEPENDING,
    CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CM_Unregister_Notification,
    CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HCMNOTIFICATION, HDEVINFO,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Ioctl::GUID_DEVINTERFACE_DISK;
use windows::core::PCWSTR;

use crate::util::{AlignedBuf, OwnedHandle, from_wide, wide};

use super::dropout::{DropoutRecord, DropoutStore, DropoutTracker, Input, StorageDevice};
use super::{DeviceKind, property, text};

/// Maximum disk interfaces enumerated at startup.
const MAX_DISK_INTERFACES: usize = 4096;
/// Maximum UTF-16 units in one disk interface path.
const MAX_INTERFACE_CHARS: usize = 2048;

/// Random value created on this PC for hashing instance IDs.
#[derive(Clone, Debug)]
pub struct IdentifierKey([u8; 32]);

impl IdentifierKey {
    /// Creates a random key with the Windows system-preferred generator.
    pub fn generate() -> Option<Self> {
        let mut bytes = [0u8; 32];
        let status = unsafe {
            windows::Win32::Security::Cryptography::BCryptGenRandom(
                None,
                &mut bytes,
                windows::Win32::Security::Cryptography::BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        status.is_ok().then_some(Self(bytes))
    }

    /// Fixed key for tests and injected callers.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// SHA-256 of the random key followed by the instance ID, in lowercase hex.
    /// Enumeration and arrival notifications spell the same ID in different
    /// case, so case is ignored.
    pub fn identify(&self, instance_id: &str) -> Option<String> {
        let instance_id = instance_id.to_ascii_lowercase();
        let mut input = Vec::with_capacity(self.0.len() + instance_id.len());
        input.extend_from_slice(&self.0);
        input.extend_from_slice(instance_id.as_bytes());
        let mut digest = [0u8; 32];
        let status = unsafe {
            windows::Win32::Security::Cryptography::BCryptHash(
                windows::Win32::Security::Cryptography::BCRYPT_SHA256_ALG_HANDLE,
                None,
                &input,
                &mut digest,
            )
        };
        status
            .is_ok()
            .then(|| digest.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Device interface paths are compared without regard to case or NUL.
fn interface_key(path: &str) -> String {
    path.trim_end_matches('\0').to_ascii_lowercase()
}

/// Extracts the device instance ID from a disk interface symbolic link.
pub(super) fn instance_id_from_interface(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('\0');
    let trimmed = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .unwrap_or(trimmed);
    let without_guid = trimmed
        .rsplit_once("#{")
        .map(|(head, _)| head)
        .unwrap_or(trimmed);
    let instance = without_guid.replace('#', "\\");
    (!instance.is_empty()).then_some(instance)
}

/// Removal policy values from cfg.h.
fn policy_is_external(policy: Option<u32>) -> Option<bool> {
    match policy {
        Some(1) => Some(false),
        Some(2 | 3) => Some(true),
        _ => None,
    }
}

fn enumerator_is_external(instance_id: &str) -> bool {
    let enumerator = instance_id
        .split('\\')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(
        enumerator.as_str(),
        "USBSTOR" | "USB" | "SD" | "MMC" | "1394" | "EUSB" | "UASPSTOR"
    )
}

/// External storage is judged by removal policy first and by the enumerator
/// bus only when no policy was reported. Unknown devices are not opened.
fn is_external(policy: Option<u32>, instance_id: &str) -> bool {
    policy_is_external(policy).unwrap_or_else(|| enumerator_is_external(instance_id))
}

fn devnode_for(instance_id: &str) -> Option<u32> {
    let wide = wide(instance_id);
    let mut devinst = 0u32;
    let status = unsafe {
        CM_Locate_DevNodeW(
            &mut devinst,
            PCWSTR(wide.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    (status == CR_SUCCESS).then_some(devinst)
}

/// Reads the PnP removal policy of a device node.
fn removal_policy(devinst: u32) -> Option<u32> {
    use windows::Win32::Devices::Properties::{
        DEVPKEY_Device_RemovalPolicy, DEVPKEY_Device_RemovalPolicyDefault,
    };
    property::u32(devinst, &DEVPKEY_Device_RemovalPolicy)
        .or_else(|| property::u32(devinst, &DEVPKEY_Device_RemovalPolicyDefault))
}

/// Vendor and product as the disk reports them in its instance ID. The serial
/// number is in a later part that is not read.
fn reported_model(instance_id: &str) -> Option<String> {
    let device = instance_id.split('\\').nth(1)?.to_ascii_uppercase();
    let part = |prefix: &str| {
        device
            .split('&')
            .find_map(|token| token.strip_prefix(prefix))
            .map(|value| value.replace('_', " ").trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let product = part("PROD_")?;
    let model = match part("VEN_") {
        Some(vendor) => format!("{vendor} {product}"),
        None => product,
    };
    text::clean_text(&model)
}

/// Driver-reported model, never the user-given friendly name.
fn driver_model(devinst: u32) -> Option<String> {
    property::string(devinst, &super::BUS_REPORTED_DESC)
        .or_else(|| property::string(devinst, &super::DEVICE_DESC))
        .and_then(|value| text::clean_text(&value))
}

struct InterfaceContext {
    commands: Sender<Command>,
}

struct SendNotification(HCMNOTIFICATION);
// SAFETY: the notification handle is only passed to CM_Unregister_Notification
// on the watcher thread after Drop requests a shutdown.
unsafe impl Send for SendNotification {}

struct SendContext(*mut InterfaceContext);
// SAFETY: the context outlives every callback until the unregister completes.
unsafe impl Send for SendContext {}

struct HandleSlot {
    handle: Mutex<Option<OwnedHandle>>,
}

struct HandleContext {
    id: String,
    generation: u64,
    slot: Arc<HandleSlot>,
    commands: Sender<Command>,
}

enum Command {
    InterfaceArrival(String),
    InterfaceRemoval(String),
    RemovalRequested { id: String },
    RemovalCanceled { id: String },
    HandleGone { id: String, generation: u64 },
    SleepEnter,
    SleepResume,
    Shutdown,
}

struct DeviceEntry {
    id: String,
    /// Which arrival this is, so a late event of an earlier one is ignored.
    generation: u64,
    path: String,
    interface_key: String,
    model: Option<String>,
    slot: Option<Arc<HandleSlot>>,
    notification: Option<HCMNOTIFICATION>,
    context: Option<*mut HandleContext>,
}

fn open_access_zero(path: &str) -> Result<OwnedHandle, u32> {
    let wide = wide(path);
    unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map(OwnedHandle)
    .map_err(|error| error.code().0 as u32)
}

fn close_slot(slot: &Arc<HandleSlot>) {
    let mut handle = slot
        .handle
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _ = handle.take();
}

/// Opens an external disk with access 0 and registers its handle notification.
fn register_device_handle(
    path: &str,
    id: &str,
    generation: u64,
    commands: &Sender<Command>,
    existing: Option<Arc<HandleSlot>>,
) -> Result<(Arc<HandleSlot>, HCMNOTIFICATION, *mut HandleContext), u32> {
    let handle = open_access_zero(path)?;
    let target = handle.0;
    let slot = match existing {
        Some(slot) => {
            *slot
                .handle
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(handle);
            slot
        }
        None => Arc::new(HandleSlot {
            handle: Mutex::new(Some(handle)),
        }),
    };
    let context = Box::into_raw(Box::new(HandleContext {
        id: id.to_owned(),
        generation,
        slot: Arc::clone(&slot),
        commands: commands.clone(),
    }));
    let mut filter = CM_NOTIFY_FILTER {
        cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
        FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
        ..Default::default()
    };
    filter.u.DeviceHandle.hTarget = target;
    let mut notification = HCMNOTIFICATION::default();
    let result = unsafe {
        CM_Register_Notification(
            &filter,
            Some(context.cast()),
            Some(on_handle_event),
            &mut notification,
        )
    };
    if result != CR_SUCCESS {
        unsafe {
            drop(Box::from_raw(context));
        }
        close_slot(&slot);
        return Err(result.0);
    }
    Ok((slot, notification, context))
}

/// Unregisters a handle notification on the watcher thread (never in a
/// callback) and frees its context only after Windows confirms no callback can
/// still use it.
fn unregister_entry(entry: &mut DeviceEntry) {
    if let Some(slot) = entry.slot.take() {
        close_slot(&slot);
    }
    let Some(notification) = entry.notification.take() else {
        entry.context = None;
        return;
    };
    let result = unsafe { CM_Unregister_Notification(notification) };
    if result == CR_SUCCESS {
        if let Some(context) = entry.context.take() {
            unsafe {
                drop(Box::from_raw(context));
            }
        }
    } else {
        // An unexpected unregister failure may leave callbacks using the
        // context, so keep it alive. The path is not logged.
        entry.context = None;
    }
}

unsafe extern "system" fn on_interface_event(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    event: *const CM_NOTIFY_EVENT_DATA,
    size: u32,
) -> u32 {
    let Some(context) = (unsafe { context.cast::<InterfaceContext>().as_ref() }) else {
        return 0;
    };
    let is_arrival = match action {
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => true,
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => false,
        _ => return 0,
    };
    let Some(path) = (unsafe { interface_event_path(event, size) }) else {
        return 0;
    };
    let command = if is_arrival {
        Command::InterfaceArrival(path)
    } else {
        Command::InterfaceRemoval(path)
    };
    let _ = context.commands.send(command);
    0
}

/// Reads a NUL-terminated device interface path from the units present in an
/// event. A slice without a terminator is a truncated event, not a path.
fn interface_event_path_units(units: &[u16]) -> Option<String> {
    let length = units.iter().position(|&unit| unit == 0)?;
    if length == 0 || length >= MAX_INTERFACE_CHARS {
        return None;
    }
    let path = String::from_utf16_lossy(&units[..length]);
    (!path.is_empty()).then_some(path)
}

unsafe fn interface_event_path(event: *const CM_NOTIFY_EVENT_DATA, size: u32) -> Option<String> {
    if event.is_null() {
        return None;
    }
    // CM_NOTIFY_EVENT_DATA::u.DeviceInterface starts with cbSize then a
    // NUL-terminated WCHAR symbolic link. Read only the units that fit inside
    // the event's reported byte size.
    let link_offset = offset_of!(CM_NOTIFY_EVENT_DATA, u.DeviceInterface.SymbolicLink);
    let size = size as usize;
    if size <= link_offset {
        return None;
    }
    let data = unsafe { &*event };
    if data.FilterType != CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE {
        return None;
    }
    let unit_count = ((size - link_offset) / 2).min(MAX_INTERFACE_CHARS);
    if unit_count == 0 {
        return None;
    }
    let pointer = unsafe { event.cast::<u8>().add(link_offset).cast::<u16>() };
    let units = unsafe { std::slice::from_raw_parts(pointer, unit_count) };
    interface_event_path_units(units)
}

unsafe extern "system" fn on_handle_event(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    let Some(context) = (unsafe { context.cast::<HandleContext>().as_ref() }) else {
        return 0;
    };
    match action {
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => {
            // The handle must be closed before this callback returns, or the
            // removal is blocked.
            close_slot(&context.slot);
            let _ = context.commands.send(Command::RemovalRequested {
                id: context.id.clone(),
            });
        }
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => {
            let _ = context.commands.send(Command::RemovalCanceled {
                id: context.id.clone(),
            });
        }
        CM_NOTIFY_ACTION_DEVICEREMOVEPENDING | CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => {
            close_slot(&context.slot);
            let _ = context.commands.send(Command::HandleGone {
                id: context.id.clone(),
                generation: context.generation,
            });
        }
        _ => {}
    }
    0
}

struct DevicesHandle(HDEVINFO);

impl Drop for DevicesHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// Present disk interface paths, bounded and without opening any disk.
fn present_disk_interfaces() -> Vec<String> {
    let Ok(set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_DISK),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return Vec::new();
    };
    let set = DevicesHandle(set);
    let mut paths = Vec::new();
    for ordinal in 0..MAX_DISK_INTERFACES {
        let mut interface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe {
            SetupDiEnumDeviceInterfaces(
                set.0,
                None,
                &GUID_DEVINTERFACE_DISK,
                ordinal as u32,
                &mut interface,
            )
        }
        .is_err()
        {
            break;
        }
        let mut needed = 0u32;
        unsafe {
            let _ = SetupDiGetDeviceInterfaceDetailW(
                set.0,
                &interface,
                None,
                0,
                Some(&mut needed),
                None,
            );
        }
        if !(size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32..=64 * 1024).contains(&needed) {
            continue;
        }
        let mut storage = AlignedBuf::with_capacity(needed as usize);
        let detail = storage
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(set.0, &interface, Some(detail), needed, None, None)
        }
        .is_err()
        {
            continue;
        }
        let path_offset = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        let slice = unsafe {
            std::slice::from_raw_parts(
                storage.as_ptr().add(path_offset).cast::<u16>(),
                (needed as usize - path_offset) / 2,
            )
        };
        let path = from_wide(slice);
        if !path.is_empty() {
            paths.push(path);
        }
    }
    paths
}

struct WorkerState {
    tracker: DropoutTracker,
    store: DropoutStore,
    key: IdentifierKey,
    commands: Sender<Command>,
    devices: HashMap<String, DeviceEntry>,
    paths: HashMap<String, String>,
    next_generation: u64,
}

impl WorkerState {
    fn record(&self, record: DropoutRecord, now_ms: i64) {
        if let Err(error) = self.store.append(&record, now_ms) {
            crate::diagnostics::warn(
                "devices.dropout.write",
                format!("io={}", error.raw_os_error().unwrap_or(0)),
            );
        }
    }

    fn apply(&mut self, input: Input, now_ms: i64) {
        if let Some(record) = self.tracker.apply(input, now_ms) {
            self.record(record, now_ms);
        }
    }

    fn arrival(&mut self, path: String, now_ms: i64) {
        let key_string = interface_key(&path);
        if self.paths.contains_key(&key_string) {
            return;
        }
        let Some(instance_id) = instance_id_from_interface(&path) else {
            return;
        };
        let Some(devinst) = devnode_for(&instance_id) else {
            return;
        };
        if !is_external(removal_policy(devinst), &instance_id) {
            return;
        }
        let Some(id) = self.key.identify(&instance_id) else {
            return;
        };
        // The driver only says "Disk drive" for most disks.
        let model = reported_model(&instance_id).or_else(|| driver_model(devinst));
        if self.devices.contains_key(&id) {
            self.paths.insert(key_string, id);
            return;
        }
        self.next_generation += 1;
        let generation = self.next_generation;
        let registered = match register_device_handle(&path, &id, generation, &self.commands, None)
        {
            Ok((slot, notification, context)) => Some((slot, notification, context)),
            Err(code) => {
                crate::diagnostics::warn(
                    "devices.dropout.handle",
                    format!("register=0x{code:08X}"),
                );
                None
            }
        };
        let (slot, notification, context) = match registered {
            Some((slot, notification, context)) => (Some(slot), Some(notification), Some(context)),
            None => (None, None, None),
        };
        self.paths.insert(key_string.clone(), id.clone());
        self.devices.insert(
            id.clone(),
            DeviceEntry {
                id: id.clone(),
                generation,
                path,
                interface_key: key_string,
                model: model.clone(),
                slot,
                notification,
                context,
            },
        );
        self.apply(
            Input::Arrived(StorageDevice {
                id,
                kind: DeviceKind::Storage,
                model,
                removal_notification: notification.is_some(),
            }),
            now_ms,
        );
    }

    fn remove_device(&mut self, id: &str, now_ms: i64) {
        let Some(mut entry) = self.devices.remove(id) else {
            return;
        };
        if let Some(mapped) = self.paths.get(&entry.interface_key)
            && mapped == id
        {
            self.paths.remove(&entry.interface_key);
        }
        unregister_entry(&mut entry);
        self.apply(Input::Disappeared { id: id.to_owned() }, now_ms);
    }

    fn removal_canceled(&mut self, id: &str, now_ms: i64) {
        self.apply(Input::RemovalCancelled { id: id.to_owned() }, now_ms);
        let Some(entry) = self.devices.get_mut(id) else {
            return;
        };
        // Unregister the old handle registration first; callbacks have
        // returned or will return promptly without waiting on this thread.
        let mut previous = DeviceEntry {
            id: entry.id.clone(),
            generation: entry.generation,
            path: String::new(),
            interface_key: String::new(),
            model: None,
            slot: None,
            notification: entry.notification.take(),
            context: entry.context.take(),
        };
        unregister_entry(&mut previous);
        let path = entry.path.clone();
        let model = entry.model.clone();
        let rearmed = register_device_handle(
            &path,
            id,
            entry.generation,
            &self.commands,
            entry.slot.take(),
        );
        match rearmed {
            Ok((slot, notification, context)) => {
                entry.slot = Some(slot);
                entry.notification = Some(notification);
                entry.context = Some(context);
                self.apply(
                    Input::Arrived(StorageDevice {
                        id: id.to_owned(),
                        kind: DeviceKind::Storage,
                        model,
                        removal_notification: true,
                    }),
                    now_ms,
                );
            }
            Err(code) => {
                crate::diagnostics::warn(
                    "devices.dropout.handle",
                    format!("reregister=0x{code:08X}"),
                );
                self.apply(
                    Input::Arrived(StorageDevice {
                        id: id.to_owned(),
                        kind: DeviceKind::Storage,
                        model,
                        removal_notification: false,
                    }),
                    now_ms,
                );
            }
        }
    }
}

fn wait_duration(tracker: &DropoutTracker, now_ms: i64) -> Option<Duration> {
    let deadline = tracker.next_deadline()?;
    if deadline <= now_ms {
        return Some(Duration::from_millis(1));
    }
    Some(Duration::from_millis(
        u64::try_from(deadline - now_ms).unwrap_or(u64::MAX),
    ))
}

fn run_worker(
    receiver: Receiver<Command>,
    SendNotification(interface_notification): SendNotification,
    SendContext(interface_context): SendContext,
    folder: PathBuf,
    key: IdentifierKey,
    commands: Sender<Command>,
) {
    let store = DropoutStore::new(folder);
    let startup_now = now_ms();
    if let Err(error) = store.retain(startup_now) {
        crate::diagnostics::warn(
            "devices.dropout.retain",
            format!("io={}", error.raw_os_error().unwrap_or(0)),
        );
    }
    let mut state = WorkerState {
        tracker: DropoutTracker::new(),
        store,
        key,
        commands,
        devices: HashMap::new(),
        paths: HashMap::new(),
        next_generation: 0,
    };
    for path in present_disk_interfaces() {
        let now = now_ms();
        state.arrival(path, now);
    }
    loop {
        let now = now_ms();
        state.tracker.prune(now);
        let command = match wait_duration(&state.tracker, now) {
            Some(timeout) => match receiver.recv_timeout(timeout) {
                Ok(command) => Some(command),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match receiver.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            },
        };
        let Some(command) = command else {
            continue;
        };
        let now = now_ms();
        match command {
            Command::InterfaceArrival(path) => state.arrival(path, now),
            Command::InterfaceRemoval(path) => {
                let key = interface_key(&path);
                if let Some(id) = state.paths.remove(&key) {
                    state.remove_device(&id, now);
                }
            }
            Command::RemovalRequested { id } => {
                state.apply(Input::RemovalRequested { id }, now);
            }
            Command::RemovalCanceled { id } => state.removal_canceled(&id, now),
            Command::HandleGone { id, generation } => {
                if state
                    .devices
                    .get(&id)
                    .is_some_and(|entry| entry.generation == generation)
                {
                    state.remove_device(&id, now);
                }
            }
            Command::SleepEnter => state.apply(Input::SleepEnter, now),
            Command::SleepResume => state.apply(Input::SleepResume, now),
            Command::Shutdown => break,
        }
    }
    for (_, mut entry) in state.devices.drain() {
        unregister_entry(&mut entry);
    }
    let result = unsafe { CM_Unregister_Notification(interface_notification) };
    if result == CR_SUCCESS && !interface_context.is_null() {
        unsafe {
            drop(Box::from_raw(interface_context));
        }
    }
}

/// Records external storage dropouts while the app runs (HW-12).
///
/// Creating the watcher starts one thread, registers the disk interface
/// notification and, for each present external disk, a handle notification.
/// Dropping it unregisters everything and joins the thread. No periodic polling
/// of devices is performed; the thread only wakes at a pending 60-second expiry
/// or when a notification arrives.
pub struct DropoutWatcher {
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl DropoutWatcher {
    /// Starts recording into `folder`. Nothing is created until this is called.
    pub fn start(folder: impl Into<PathBuf>) -> Option<Self> {
        let key = IdentifierKey::generate()?;
        let (commands, receiver) = mpsc::channel();
        let context = Box::into_raw(Box::new(InterfaceContext {
            commands: commands.clone(),
        }));
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface.ClassGuid = GUID_DEVINTERFACE_DISK;
        let mut notification = HCMNOTIFICATION::default();
        let result = unsafe {
            CM_Register_Notification(
                &filter,
                Some(context.cast()),
                Some(on_interface_event),
                &mut notification,
            )
        };
        if result != CR_SUCCESS {
            unsafe {
                drop(Box::from_raw(context));
            }
            return None;
        }
        let folder = folder.into();
        let worker_commands = commands.clone();
        let worker_notification = SendNotification(HCMNOTIFICATION(notification.0));
        let worker_context = SendContext(context);
        let spawned = thread::Builder::new()
            .name("goodgood-device-dropout".into())
            .spawn(move || {
                run_worker(
                    receiver,
                    worker_notification,
                    worker_context,
                    folder,
                    key,
                    worker_commands,
                )
            });
        match spawned {
            Ok(thread) => Some(Self {
                commands,
                thread: Some(thread),
            }),
            Err(_) => {
                let result = unsafe { CM_Unregister_Notification(notification) };
                if result == CR_SUCCESS {
                    unsafe {
                        drop(Box::from_raw(context));
                    }
                }
                None
            }
        }
    }

    /// Tells the watcher about system suspend entering. Called by the host's
    /// power broadcast handler; no notification is registered here.
    pub fn sleep_enter(&self) {
        let _ = self.commands.send(Command::SleepEnter);
    }

    /// Tells the watcher about system resume. Called by the host's power
    /// broadcast handler.
    pub fn sleep_resume(&self) {
        let _ = self.commands.send(Command::SleepResume);
    }
}

impl Drop for DropoutWatcher {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Instant;
    use windows::Win32::Devices::DeviceAndDriverInstallation::CM_NOTIFY_FILTER_TYPE;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-devices-removal-{}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn interface_event_paths_are_bounded_by_the_event_size() {
        assert_eq!(interface_event_path_units(&[]), None);
        assert_eq!(interface_event_path_units(&[0]), None);
        assert_eq!(
            interface_event_path_units(&[b'A' as u16, b'\\' as u16, b'B' as u16, 0]),
            Some(r"A\B".to_owned())
        );
        // Truncated before the NUL: no path rather than reading past the data.
        assert_eq!(
            interface_event_path_units(&[b'A' as u16, b'B' as u16]),
            None
        );
        assert_eq!(
            interface_event_path_units(&[b'A' as u16, 0]),
            Some("A".to_owned())
        );
        let mut max = vec![b'A' as u16; MAX_INTERFACE_CHARS];
        max[MAX_INTERFACE_CHARS - 1] = 0;
        assert_eq!(
            interface_event_path_units(&max),
            Some("A".repeat(MAX_INTERFACE_CHARS - 1))
        );
        assert_eq!(
            interface_event_path_units(&vec![b'A' as u16; MAX_INTERFACE_CHARS]),
            None
        );

        let link_offset = offset_of!(CM_NOTIFY_EVENT_DATA, u.DeviceInterface.SymbolicLink);
        let mut storage = [0u64; 32];
        let base = storage.as_mut_ptr().cast::<u8>();
        unsafe {
            base.cast::<CM_NOTIFY_FILTER_TYPE>()
                .write(CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE);
            let units = [b'P' as u16, 0];
            std::ptr::copy_nonoverlapping(
                units.as_ptr(),
                base.add(link_offset).cast::<u16>(),
                units.len(),
            );
        }
        let event = storage.as_mut_ptr().cast::<CM_NOTIFY_EVENT_DATA>();
        // Short sizes never read the units past the reported event length.
        assert_eq!(
            unsafe { interface_event_path(event, link_offset as u32) },
            None
        );
        assert_eq!(
            unsafe { interface_event_path(event, (link_offset + 2) as u32) },
            None,
            "the terminator lies outside the event size"
        );
        assert_eq!(
            unsafe { interface_event_path(event, (link_offset + 4) as u32) },
            Some("P".to_owned())
        );
    }

    #[test]
    fn interface_links_map_to_instance_ids() {
        assert_eq!(
            instance_id_from_interface(
                r"\\?\usbstor#disk&ven_test&prod_example&rev_1.00#serial123&0#{53f56307-b6bf-11d0-94f2-00a0c91efb8b}"
            )
            .as_deref(),
            Some(r"usbstor\disk&ven_test&prod_example&rev_1.00\serial123&0")
        );
        assert_eq!(
            instance_id_from_interface(r"\\?\usb#1"),
            Some(r"usb\1".to_owned())
        );
        assert_eq!(instance_id_from_interface(""), None);
    }

    #[test]
    fn the_model_comes_from_vendor_and_product_without_the_serial() {
        assert_eq!(
            reported_model(r"usbstor\disk&ven_test&prod_example_ssd&rev_1.00\serial123&0")
                .as_deref(),
            Some("TEST EXAMPLE SSD")
        );
        assert_eq!(
            reported_model(r"SCSI\Disk&Ven_&Prod_Example\4&1").as_deref(),
            Some("EXAMPLE")
        );
        assert_eq!(reported_model(r"SD\DISK\serial123"), None);
    }

    #[test]
    fn external_devices_follow_policy_or_external_bus() {
        assert!(!is_external(Some(1), r"USBSTOR\Disk&Ven_Example"));
        assert!(is_external(Some(2), r"SCSI\Disk&Ven_Example"));
        assert!(is_external(Some(3), r"SCSI\Disk&Ven_Example"));
        assert!(is_external(None, r"USBSTOR\Disk&Ven_Example"));
        assert!(is_external(None, r"SD\Disk&Ven_Example"));
        assert!(!is_external(None, r"SCSI\Disk&Ven_Example"));
        assert!(!is_external(None, r"NVME\Ven_Example"));
        assert!(!is_external(Some(0), r"NVME\Ven_Example"));
        assert!(is_external(Some(2), r"NVME\Ven_Example"));
    }

    #[test]
    fn identifier_uses_salted_hash_and_never_contains_the_instance_id() {
        let instance = r"USBSTOR\Disk&Ven_Test&Prod_SERIAL123\SERIAL123";
        let key = IdentifierKey::from_bytes([7u8; 32]);
        let first = key.identify(instance).unwrap();
        let second = key.identify(instance).unwrap();
        assert_eq!(first, second);
        assert_eq!(key.identify(&instance.to_ascii_lowercase()).unwrap(), first);
        assert_eq!(first.len(), 64);
        assert!(!first.contains("SERIAL123"));
        assert!(!first.contains("USBSTOR"));
        let other = IdentifierKey::from_bytes([8u8; 32])
            .identify(instance)
            .unwrap();
        assert_ne!(first, other);
        let generated = IdentifierKey::generate().expect("random key");
        assert_eq!(generated.identify(instance).unwrap().len(), 64);
    }

    #[test]
    fn dropout_file_never_contains_the_instance_id() {
        let dir = temp_dir("privacy");
        let key = IdentifierKey::from_bytes([9u8; 32]);
        let instance = r"USBSTOR\Disk&Ven_Test&Prod_SERIAL123\SERIAL123";
        let id = key.identify(instance).unwrap();
        let mut tracker = DropoutTracker::new();
        let device = StorageDevice {
            id: id.clone(),
            kind: DeviceKind::Storage,
            model: Some("Driver Model".to_owned()),
            removal_notification: true,
        };
        tracker.apply(Input::Arrived(device.clone()), 1_000);
        tracker.apply(Input::Disappeared { id: id.clone() }, 2_000);
        let record = tracker
            .apply(Input::Arrived(device), 2_200)
            .expect("dropout");
        let store = DropoutStore::new(&dir);
        store.append(&record, 2_200).unwrap();
        let text = fs::read_to_string(store.path()).unwrap();
        assert!(!text.contains("SERIAL123"));
        assert!(!text.contains("USBSTOR"));
        assert!(text.contains(&id));
        assert!(text.contains("Driver Model"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn live_interface_enumeration_is_bounded_and_does_not_stall() {
        let started = Instant::now();
        let paths = present_disk_interfaces();
        assert!(started.elapsed() < Duration::from_secs(2));
        let mut keys: Vec<String> = paths.iter().map(|path| interface_key(path)).collect();
        let count = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), count);
        assert!(count <= MAX_DISK_INTERFACES);
        assert!(paths.iter().all(|path| !path.is_empty()));
    }

    /// Registers notifications on real storage devices; run explicitly.
    #[test]
    #[ignore]
    fn real_storage_handle_notification_registration() {
        let dir = temp_dir("real");
        let watcher = DropoutWatcher::start(&dir).expect("watcher registration");
        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }
}
