//! Active audio endpoints, microphone mute toggling and default-device
//! cycling through the Windows Core Audio APIs.
//!
//! Everything runs with the caller's own rights. Device names are only read
//! for the interface and are never logged here; errors carry the original
//! HRESULT code. The microphone state machine is a pure type so restoring the
//! original per-device mute states can be tested without audio hardware.

use std::collections::BTreeMap;
use std::mem::size_of;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
    eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
    StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToStringAlloc},
};
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR};

const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
/// `CLSID_PolicyConfigClient`, the in-process client that changes the default
/// endpoint for every role.
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const E_FAIL_CODE: i32 = 0x8000_4005_u32 as i32;
const RPC_E_CHANGED_MODE_CODE: i32 = 0x8001_0106_u32 as i32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEndpointFlow {
    Playback,
    Recording,
}

impl AudioEndpointFlow {
    fn data_flow(self) -> windows::Win32::Media::Audio::EDataFlow {
        match self {
            Self::Playback => eRender,
            Self::Recording => eCapture,
        }
    }
}

/// One active endpoint. `id` is Windows' stable endpoint identifier, kept in
/// memory only so the microphone state can follow each device across changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub muted: bool,
    pub is_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioEndpointError {
    Com { code: i32 },
    Unavailable { code: i32 },
    Enumeration { code: i32 },
    NoDevices,
    Mute { code: i32 },
    SetDefault { code: i32 },
}

impl AudioEndpointError {
    pub fn code(self) -> Option<i32> {
        match self {
            Self::Com { code }
            | Self::Unavailable { code }
            | Self::Enumeration { code }
            | Self::Mute { code }
            | Self::SetDefault { code } => Some(code),
            Self::NoDevices => None,
        }
    }
}

/// One recording endpoint's state, used by the pure mute planner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicEndpointState {
    pub id: String,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicToggleMode {
    /// The active devices were muted; the original states stay remembered.
    Muted,
    /// The remembered original states were restored.
    Restored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicTogglePlan {
    pub mode: MicToggleMode,
    /// The state every current device should have after the action.
    pub states: Vec<MicEndpointState>,
}

/// Remembers what each device's mute state was before GoodGood muted it.
/// Adding, removing or changing the default device while muted is reflected
/// by the next [`MicMuteMemory::plan`] call:
///
/// - a new device that is unmuted is muted and its original state recorded;
/// - a new device that is already muted keeps its muted state when restoring;
/// - removing a device leaves its remembered state in place for when it comes
///   back; a missing device is not counted as active.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MicMuteMemory {
    saved: Option<BTreeMap<String, bool>>,
}

impl MicMuteMemory {
    pub fn is_muted(&self) -> bool {
        self.saved.is_some()
    }

    pub fn plan(
        &mut self,
        current: &[MicEndpointState],
    ) -> Result<MicTogglePlan, AudioEndpointError> {
        if current.is_empty() {
            return Err(AudioEndpointError::NoDevices);
        }
        if let Some(saved) = &mut self.saved {
            let all_muted = current.iter().all(|device| device.muted);
            if all_muted {
                let states = current
                    .iter()
                    .map(|device| MicEndpointState {
                        id: device.id.clone(),
                        muted: saved.get(&device.id).copied().unwrap_or(device.muted),
                    })
                    .collect();
                self.saved = None;
                return Ok(MicTogglePlan {
                    mode: MicToggleMode::Restored,
                    states,
                });
            }
            for device in current {
                saved.entry(device.id.clone()).or_insert(device.muted);
            }
            return Ok(MicTogglePlan {
                mode: MicToggleMode::Muted,
                states: current
                    .iter()
                    .map(|device| MicEndpointState {
                        id: device.id.clone(),
                        muted: true,
                    })
                    .collect(),
            });
        }
        self.saved = Some(
            current
                .iter()
                .map(|device| (device.id.clone(), device.muted))
                .collect(),
        );
        Ok(MicTogglePlan {
            mode: MicToggleMode::Muted,
            states: current
                .iter()
                .map(|device| MicEndpointState {
                    id: device.id.clone(),
                    muted: true,
                })
                .collect(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicToggleOutcome {
    pub mode: MicToggleMode,
    /// Every active recording endpoint after the action, in name order.
    pub devices: Vec<AudioEndpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultCycleOutcome {
    pub flow: AudioEndpointFlow,
    /// The endpoint selected as the new default for every role.
    pub device: AudioEndpoint,
    pub devices: Vec<AudioEndpoint>,
}

/// The next endpoint in name order after the current default. A default that
/// is not in the active list (or no default yet) selects the first; one
/// device cycles to itself.
pub fn next_endpoint_index(current_id: Option<&str>, ids: &[String]) -> Option<usize> {
    if ids.is_empty() {
        return None;
    }
    let current = current_id.and_then(|id| ids.iter().position(|candidate| candidate == id));
    Some(current.map_or(0, |index| (index + 1) % ids.len()))
}

struct ComGuard {
    uninitialize: bool,
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninitialize {
            unsafe { CoUninitialize() };
        }
    }
}

fn com_init() -> Result<ComGuard, AudioEndpointError> {
    let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if result.is_ok() {
        Ok(ComGuard { uninitialize: true })
    } else if result.0 == RPC_E_CHANGED_MODE_CODE {
        Ok(ComGuard {
            uninitialize: false,
        })
    } else {
        Err(AudioEndpointError::Com { code: result.0 })
    }
}

fn open_enumerator() -> Result<IMMDeviceEnumerator, AudioEndpointError> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|error| {
        AudioEndpointError::Unavailable {
            code: error.code().0,
        }
    })
}

fn device_id(device: &IMMDevice) -> Result<String, i32> {
    let raw = unsafe { device.GetId() }.map_err(|error| error.code().0)?;
    let text = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    text.map_err(|_| E_FAIL_CODE)
}

fn friendly_name(device: &IMMDevice) -> Option<String> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }.ok()?;
    let mut value = unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }.ok()?;
    let text = unsafe { PropVariantToStringAlloc(&value) }
        .ok()
        .and_then(|raw| {
            let text = unsafe { raw.to_string() }.ok();
            unsafe { CoTaskMemFree(Some(raw.0.cast())) };
            text
        });
    let _ = unsafe { PropVariantClear(&mut value) };
    text.map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

fn endpoint_volume(device: &IMMDevice) -> Result<IAudioEndpointVolume, AudioEndpointError> {
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.map_err(|error| {
        AudioEndpointError::Enumeration {
            code: error.code().0,
        }
    })
}

fn endpoint_muted(device: &IMMDevice) -> Result<bool, AudioEndpointError> {
    let volume = endpoint_volume(device)?;
    unsafe { volume.GetMute() }
        .map(|muted| muted.as_bool())
        .map_err(|error| AudioEndpointError::Mute {
            code: error.code().0,
        })
}

fn open_endpoints(
    enumerator: &IMMDeviceEnumerator,
    flow: AudioEndpointFlow,
    strict_mute: bool,
) -> Result<Vec<(AudioEndpoint, IMMDevice)>, AudioEndpointError> {
    let collection =
        unsafe { enumerator.EnumAudioEndpoints(flow.data_flow(), DEVICE_STATE_ACTIVE) }.map_err(
            |error| AudioEndpointError::Enumeration {
                code: error.code().0,
            },
        )?;
    let count =
        unsafe { collection.GetCount() }.map_err(|error| AudioEndpointError::Enumeration {
            code: error.code().0,
        })?;
    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow.data_flow(), eConsole) }
        .ok()
        .and_then(|device| device_id(&device).ok());
    let mut endpoints = Vec::with_capacity(count as usize);
    for index in 0..count {
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        let Ok(id) = device_id(&device) else {
            continue;
        };
        let muted = match endpoint_muted(&device) {
            Ok(muted) => muted,
            Err(_) if !strict_mute => false,
            Err(error) => return Err(error),
        };
        let name = friendly_name(&device).unwrap_or_default();
        let is_default = default_id.as_deref() == Some(id.as_str());
        endpoints.push((
            AudioEndpoint {
                id,
                name,
                muted,
                is_default,
            },
            device,
        ));
    }
    endpoints.sort_by(|left, right| {
        left.0
            .name
            .to_lowercase()
            .cmp(&right.0.name.to_lowercase())
            .then_with(|| left.0.id.cmp(&right.0.id))
    });
    Ok(endpoints)
}

/// Active endpoints of one direction in stable name order. A failed device
/// read leaves that device out rather than failing the whole list.
pub fn active_endpoints(flow: AudioEndpointFlow) -> Result<Vec<AudioEndpoint>, AudioEndpointError> {
    let _com = com_init()?;
    let enumerator = open_enumerator()?;
    let endpoints = open_endpoints(&enumerator, flow, false)?;
    Ok(endpoints
        .into_iter()
        .map(|(endpoint, _)| endpoint)
        .collect())
}

/// Mutes every active recording endpoint, or restores their original states
/// when already muted through this memory. When there is no active recording
/// endpoint the action is a no-op and `NoDevices` says why.
pub fn toggle_all_microphones(
    memory: &mut MicMuteMemory,
) -> Result<MicToggleOutcome, AudioEndpointError> {
    let _com = com_init()?;
    let enumerator = open_enumerator()?;
    let mut endpoints = open_endpoints(&enumerator, AudioEndpointFlow::Recording, true)?;
    let current: Vec<MicEndpointState> = endpoints
        .iter()
        .map(|(endpoint, _)| MicEndpointState {
            id: endpoint.id.clone(),
            muted: endpoint.muted,
        })
        .collect();
    let saved_before = memory.saved.clone();
    let plan = memory.plan(&current)?;
    let mut failure = None;
    for ((endpoint, device), target) in endpoints.iter_mut().zip(&plan.states) {
        if endpoint.muted == target.muted {
            continue;
        }
        let applied = endpoint_volume(device).and_then(|volume| {
            unsafe { volume.SetMute(target.muted, std::ptr::null()) }.map_err(|error| {
                AudioEndpointError::Mute {
                    code: error.code().0,
                }
            })
        });
        match applied {
            Ok(()) => endpoint.muted = target.muted,
            Err(error) => {
                if failure.is_none() {
                    failure = Some(error);
                }
            }
        }
    }
    if let Some(error) = failure {
        if plan.mode == MicToggleMode::Restored {
            memory.saved = saved_before;
        }
        return Err(error);
    }
    Ok(MicToggleOutcome {
        mode: plan.mode,
        devices: endpoints
            .into_iter()
            .map(|(endpoint, _)| endpoint)
            .collect(),
    })
}

#[repr(C)]
struct PolicyConfigVtbl {
    query_interface: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *const GUID,
        *mut *mut std::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
    get_mix_format: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        PCWSTR,
        *mut *mut std::ffi::c_void,
    ) -> HRESULT,
    get_device_format: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        PCWSTR,
        i32,
        *mut *mut std::ffi::c_void,
    ) -> HRESULT,
    reset_device_format: unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR) -> HRESULT,
    set_device_format: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        PCWSTR,
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
    ) -> HRESULT,
    get_processing_period: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        PCWSTR,
        i32,
        *mut i64,
        *mut i64,
    ) -> HRESULT,
    set_processing_period:
        unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, *mut i64) -> HRESULT,
    get_share_mode:
        unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, *mut std::ffi::c_void) -> HRESULT,
    set_share_mode:
        unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, *mut std::ffi::c_void) -> HRESULT,
    get_property_value: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        PCWSTR,
        *const PROPERTYKEY,
        *mut PROPVARIANT,
    ) -> HRESULT,
    set_property_value: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        PCWSTR,
        *const PROPERTYKEY,
        *const PROPVARIANT,
    ) -> HRESULT,
    set_default_endpoint: unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, i32) -> HRESULT,
    set_endpoint_visibility:
        unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, i32) -> HRESULT,
}

const _: () = {
    // Guard the vtable layout used to call the undocumented IPolicyConfig.
    assert!(
        size_of::<PolicyConfigVtbl>() == (3 + 12) * size_of::<usize>(),
        "PolicyConfigVtbl layout changed"
    );
    assert!(
        std::mem::offset_of!(PolicyConfigVtbl, set_default_endpoint)
            == (3 + 10) * size_of::<usize>(),
        "IPolicyConfig::SetDefaultEndpoint slot moved"
    );
};

fn set_default_endpoint(device_id: &str) -> Result<(), AudioEndpointError> {
    let config: IUnknown =
        unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }.map_err(
            |error| AudioEndpointError::SetDefault {
                code: error.code().0,
            },
        )?;
    let raw = config.as_raw().cast::<*const PolicyConfigVtbl>();
    let vtable = unsafe { *raw };
    let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
    let mut failure = None;
    for role in [0, 1, 2] {
        let result = unsafe {
            ((*vtable).set_default_endpoint)(config.as_raw(), PCWSTR(wide.as_ptr()), role)
        };
        if result.0 < 0 && failure.is_none() {
            failure = Some(result.0);
        }
    }
    match failure {
        Some(code) => Err(AudioEndpointError::SetDefault { code }),
        None => Ok(()),
    }
}

/// Advances the default endpoint of `flow` to the next active endpoint in
/// name order, setting Console, Multimedia and Communications to the same
/// device. With no active endpoint the action reports `NoDevices`.
pub fn cycle_default_endpoint(
    flow: AudioEndpointFlow,
) -> Result<DefaultCycleOutcome, AudioEndpointError> {
    let _com = com_init()?;
    let enumerator = open_enumerator()?;
    let mut endpoints = open_endpoints(&enumerator, flow, false)?;
    if endpoints.is_empty() {
        return Err(AudioEndpointError::NoDevices);
    }
    let current_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow.data_flow(), eConsole) }
        .ok()
        .and_then(|device| device_id(&device).ok());
    let ids: Vec<String> = endpoints
        .iter()
        .map(|(endpoint, _)| endpoint.id.clone())
        .collect();
    let next =
        next_endpoint_index(current_id.as_deref(), &ids).ok_or(AudioEndpointError::NoDevices)?;
    let selected_id = endpoints[next].0.id.clone();
    set_default_endpoint(&selected_id)?;
    for (endpoint, _) in &mut endpoints {
        endpoint.is_default = endpoint.id == selected_id;
    }
    let devices: Vec<AudioEndpoint> = endpoints
        .into_iter()
        .map(|(endpoint, _)| endpoint)
        .collect();
    let device = devices
        .iter()
        .find(|endpoint| endpoint.is_default)
        .cloned()
        .expect("selected endpoint is in the list");
    Ok(DefaultCycleOutcome {
        flow,
        device,
        devices,
    })
}

/// Settings helper used by the unit tests and the host: whether a value is one
/// of the three Windows default-device roles.
pub fn role_name(role: i32) -> Option<&'static str> {
    match role {
        0 => Some("console"),
        1 => Some("multimedia"),
        2 => Some("communications"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AudioEndpointError, MicEndpointState, MicMuteMemory, MicToggleMode, next_endpoint_index,
        role_name,
    };

    fn states(rows: &[(&str, bool)]) -> Vec<MicEndpointState> {
        rows.iter()
            .map(|(id, muted)| MicEndpointState {
                id: (*id).into(),
                muted: *muted,
            })
            .collect()
    }

    #[test]
    fn muting_remembers_original_states_and_restores_them() {
        let mut memory = MicMuteMemory::default();
        let first = states(&[("a", false), ("b", true)]);
        let plan = memory.plan(&first).unwrap();
        assert_eq!(plan.mode, MicToggleMode::Muted);
        assert_eq!(plan.states, states(&[("a", true), ("b", true)]));
        assert!(memory.is_muted());

        let restored = memory.plan(&states(&[("a", true), ("b", true)])).unwrap();
        assert_eq!(restored.mode, MicToggleMode::Restored);
        assert_eq!(restored.states, states(&[("a", false), ("b", true)]));
        assert!(!memory.is_muted());
    }

    #[test]
    fn devices_that_were_already_muted_are_not_unmuted() {
        let mut memory = MicMuteMemory::default();
        let all_muted = states(&[("a", true), ("b", true)]);
        let plan = memory.plan(&all_muted).unwrap();
        assert_eq!(plan.mode, MicToggleMode::Muted);
        assert_eq!(plan.states, all_muted);
        assert!(memory.is_muted());
        let restored = memory.plan(&all_muted).unwrap();
        assert_eq!(restored.mode, MicToggleMode::Restored);
        assert_eq!(restored.states, all_muted);
    }

    #[test]
    fn a_new_device_is_muted_and_restored_according_to_its_own_state() {
        let mut memory = MicMuteMemory::default();
        memory.plan(&states(&[("a", false)])).unwrap();
        // An unmuted device arrives while muted: toggle mutes it and remembers.
        let plan = memory.plan(&states(&[("a", true), ("b", false)])).unwrap();
        assert_eq!(plan.mode, MicToggleMode::Muted);
        assert_eq!(plan.states, states(&[("a", true), ("b", true)]));
        let restored = memory.plan(&states(&[("a", true), ("b", true)])).unwrap();
        assert_eq!(restored.mode, MicToggleMode::Restored);
        assert_eq!(restored.states, states(&[("a", false), ("b", false)]));

        // A device that arrives already muted is left muted on restore.
        memory.plan(&states(&[("a", false)])).unwrap();
        let restored = memory.plan(&states(&[("a", true), ("c", true)])).unwrap();
        assert_eq!(restored.mode, MicToggleMode::Restored);
        assert_eq!(restored.states, states(&[("a", false), ("c", true)]));
    }

    #[test]
    fn removed_devices_do_not_block_restoring_the_rest_and_no_devices_is_an_error() {
        let mut memory = MicMuteMemory::default();
        assert_eq!(memory.plan(&[]), Err(AudioEndpointError::NoDevices));
        memory.plan(&states(&[("a", false), ("b", false)])).unwrap();
        let restored = memory.plan(&states(&[("b", true)])).unwrap();
        assert_eq!(restored.mode, MicToggleMode::Restored);
        assert_eq!(restored.states, states(&[("b", false)]));
        // While muted, an empty list reports no devices and keeps the memory.
        memory.plan(&states(&[("a", false)])).unwrap();
        assert_eq!(memory.plan(&[]), Err(AudioEndpointError::NoDevices));
        assert!(memory.is_muted());
        let restored = memory.plan(&states(&[("a", true)])).unwrap();
        assert_eq!(restored.states, states(&[("a", false)]));
    }

    #[test]
    fn manual_unmute_while_muted_mutes_all_again_before_restoring() {
        let mut memory = MicMuteMemory::default();
        memory.plan(&states(&[("a", false), ("b", false)])).unwrap();
        // The user unmuted b in Windows; pressing toggle mutes all again.
        let plan = memory.plan(&states(&[("a", true), ("b", false)])).unwrap();
        assert_eq!(plan.mode, MicToggleMode::Muted);
        assert_eq!(plan.states, states(&[("a", true), ("b", true)]));
        let restored = memory.plan(&states(&[("a", true), ("b", true)])).unwrap();
        assert_eq!(restored.states, states(&[("a", false), ("b", false)]));
    }

    #[test]
    fn the_next_endpoint_wraps_and_unknown_defaults_start_at_the_first() {
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|id| (*id).to_string()).collect();
        assert_eq!(next_endpoint_index(Some("a"), &ids), Some(1));
        assert_eq!(next_endpoint_index(Some("b"), &ids), Some(2));
        assert_eq!(next_endpoint_index(Some("c"), &ids), Some(0));
        assert_eq!(next_endpoint_index(None, &ids), Some(0));
        assert_eq!(next_endpoint_index(Some("gone"), &ids), Some(0));
        assert_eq!(next_endpoint_index(None, &[]), None);
        let single = ["only".to_string()];
        assert_eq!(next_endpoint_index(Some("only"), &single), Some(0));
        assert_eq!(role_name(0), Some("console"));
        assert_eq!(role_name(1), Some("multimedia"));
        assert_eq!(role_name(2), Some("communications"));
        assert_eq!(role_name(3), None);
    }
}
