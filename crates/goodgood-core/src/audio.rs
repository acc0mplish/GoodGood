//! Per-process audio sessions through WASAPI (`IAudioSessionManager2`). All
//! calls use the caller's own rights; a missing audio device or a failed
//! enumeration is reported as an ordinary state, never an error that blocks
//! process collection.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::Interface;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSession {
    pub pid: u32,
    pub active: bool,
    pub muted: bool,
    pub volume: f32,
}

/// One process's audio sessions folded together: active while any session is
/// playing, quiet while every session is muted, at the mean volume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioApp {
    pub pid: u32,
    pub active: bool,
    pub muted: bool,
    pub volume: f32,
    pub sessions: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSnapshot {
    pub available: bool,
    pub reason: Option<String>,
    pub processes: Vec<AudioApp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioError {
    Unavailable,
}

/// Folds sessions by PID, ordered by PID.
pub fn aggregate(sessions: &[AudioSession]) -> Vec<AudioApp> {
    let mut grouped: BTreeMap<u32, (bool, bool, f32, u32)> = BTreeMap::new();
    for session in sessions {
        let entry = grouped.entry(session.pid).or_insert((false, true, 0., 0));
        entry.0 |= session.active;
        entry.1 &= session.muted;
        entry.2 += session.volume;
        entry.3 += 1;
    }
    grouped
        .into_iter()
        .map(|(pid, (active, muted, volume, sessions))| AudioApp {
            pid,
            active,
            muted,
            volume: if sessions > 0 {
                (volume / sessions as f32).clamp(0., 1.)
            } else {
                0.
            },
            sessions,
        })
        .collect()
}

/// The sessions of every active render endpoint, grouped by process. An
/// unavailable audio system has `available` false with no processes.
pub fn snapshot() -> AudioSnapshot {
    let mut sessions = Vec::new();
    let result = for_each_session(|pid, control, _control2, volume| {
        let state = unsafe { control.GetState() }
            .unwrap_or(windows::Win32::Media::Audio::AudioSessionStateExpired);
        let active = state == AudioSessionStateActive;
        let muted = unsafe { volume.GetMute() }
            .map(|muted| muted.as_bool())
            .unwrap_or(false);
        let level = unsafe { volume.GetMasterVolume() }.unwrap_or(0.);
        sessions.push(AudioSession {
            pid,
            active,
            muted,
            volume: level.clamp(0., 1.),
        });
    });
    match result {
        Ok(()) => AudioSnapshot {
            available: true,
            reason: None,
            processes: aggregate(&sessions),
        },
        Err(error) => AudioSnapshot {
            available: false,
            reason: Some(match error {
                AudioError::Unavailable => "unavailable".into(),
            }),
            processes: Vec::new(),
        },
    }
}

/// Mutes or unmutes every audio session of the given processes. Returns how
/// many sessions were changed.
pub fn set_muted(pids: &[u32], muted: bool) -> Result<usize, AudioError> {
    if pids.is_empty() {
        return Ok(0);
    }
    let mut changed = 0usize;
    for_each_session(|pid, _control, _control2, volume| {
        if pids.contains(&pid) && unsafe { volume.SetMute(muted, std::ptr::null()) }.is_ok() {
            changed += 1;
        }
    })?;
    Ok(changed)
}

/// Sets the master volume (`0.0..=1.0`) of every audio session of the given
/// processes. Returns how many sessions were changed.
pub fn set_volume(pids: &[u32], volume_level: f32) -> Result<usize, AudioError> {
    if pids.is_empty() {
        return Ok(0);
    }
    let level = volume_level.clamp(0., 1.);
    let mut changed = 0usize;
    for_each_session(|pid, _control, _control2, volume| {
        if pids.contains(&pid) && unsafe { volume.SetMasterVolume(level, std::ptr::null()) }.is_ok()
        {
            changed += 1;
        }
    })?;
    Ok(changed)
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

fn com_init() -> ComGuard {
    let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    ComGuard {
        uninitialize: result.is_ok(),
    }
}

/// Visits every audio session on every active render endpoint.
fn for_each_session(
    mut visit: impl FnMut(u32, &IAudioSessionControl, &IAudioSessionControl2, &ISimpleAudioVolume),
) -> Result<(), AudioError> {
    let _com = com_init();
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|_| AudioError::Unavailable)?;
    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|_| AudioError::Unavailable)?;
    let device_count = unsafe { devices.GetCount() }.map_err(|_| AudioError::Unavailable)?;
    for device_index in 0..device_count {
        let Ok(device) = (unsafe { devices.Item(device_index) }) else {
            continue;
        };
        let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) })
        else {
            continue;
        };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
            continue;
        };
        let Ok(count) = (unsafe { sessions.GetCount() }) else {
            continue;
        };
        for session_index in 0..count {
            let Ok(control) = (unsafe { sessions.GetSession(session_index) }) else {
                continue;
            };
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = (unsafe { control2.GetProcessId() }) else {
                continue;
            };
            if pid == 0 {
                continue;
            }
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            visit(pid, &control, &control2, &volume);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AudioError, AudioSession, aggregate, set_muted, set_volume, snapshot};
    use serde_json::json;

    #[test]
    fn sessions_fold_by_process_and_mute_only_when_all_are_muted() {
        let rows = [
            AudioSession {
                pid: 10,
                active: true,
                muted: false,
                volume: 0.5,
            },
            AudioSession {
                pid: 10,
                active: false,
                muted: true,
                volume: 0.25,
            },
            AudioSession {
                pid: 20,
                active: false,
                muted: true,
                volume: 1.,
            },
        ];
        let apps = aggregate(&rows);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].pid, 10);
        assert!(apps[0].active);
        assert!(!apps[0].muted);
        assert_eq!(apps[0].sessions, 2);
        assert!((apps[0].volume - 0.375).abs() < 1e-6);
        assert_eq!(apps[1].pid, 20);
        assert!(!apps[1].active);
        assert!(apps[1].muted);
        let json = serde_json::to_value(&apps[0]).unwrap();
        assert_eq!(
            json,
            json!({"pid": 10, "active": true, "muted": false, "volume": 0.375, "sessions": 2})
        );
        assert_eq!(
            serde_json::to_value(AudioError::Unavailable).unwrap(),
            "unavailable"
        );
    }

    #[test]
    fn an_audio_system_with_or_without_devices_answers_without_panicking() {
        let snapshot = snapshot();
        assert!(snapshot.available || snapshot.reason.is_some());
        assert!(snapshot.processes.iter().all(|app| app.sessions > 0));
        // Empty and unknown processes are ordinary no-ops when audio is unavailable.
        let _ = set_muted(&[], true).unwrap();
        let _ = set_volume(&[], 0.5).unwrap();
        let _ = set_muted(&[u32::MAX], false);
    }
}
