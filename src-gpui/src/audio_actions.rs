//! Global audio actions: mute or restore every recording endpoint and cycle
//! the default playback or recording device. Results are shown with a short
//! tray balloon; device names are shown on screen only and never logged.

use std::sync::Mutex;

use goodgood_core::audio_endpoints::{
    self, AudioEndpoint, AudioEndpointError, AudioEndpointFlow, MicMuteMemory, MicToggleMode,
};
use goodgood_core::tr;

use crate::native_runtime::Host;

/// The remembered original mute states of recording endpoints, kept for the
/// lifetime of the process so toggling restores what each device had before.
pub struct AudioActionState(pub Mutex<MicMuteMemory>);

impl Default for AudioActionState {
    fn default() -> Self {
        Self(Mutex::new(MicMuteMemory::default()))
    }
}

fn clean_name(name: &str) -> String {
    let filtered: String = name
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    if filtered.is_empty() {
        return tr!("shell.audioAction.unknownDevice");
    }
    let mut clipped: String = filtered.chars().take(80).collect();
    if filtered.chars().count() > 80 {
        clipped.push('…');
    }
    clipped
}

fn device_line(device: &AudioEndpoint) -> String {
    let state = if device.muted {
        tr!("shell.audioAction.stateMuted")
    } else {
        tr!("shell.audioAction.stateUnmuted")
    };
    tr!(
        "shell.audioAction.deviceLine",
        name = clean_name(&device.name),
        state = state
    )
}

fn device_list(devices: &[AudioEndpoint]) -> String {
    let mut parts: Vec<String> = devices.iter().take(4).map(device_line).collect();
    if devices.len() > 4 {
        parts.push(tr!(
            "shell.audioAction.moreDevices",
            count = devices.len() - 4
        ));
    }
    parts.join(", ")
}

fn error_text(error: AudioEndpointError) -> String {
    let code = error
        .code()
        .map_or_else(|| "0".to_owned(), |code| format!("{:#010x}", code as u32));
    match error {
        AudioEndpointError::Com { .. } => tr!("shell.audioAction.error.com", code = code),
        AudioEndpointError::Unavailable { .. } => {
            tr!("shell.audioAction.error.unavailable", code = code)
        }
        AudioEndpointError::Enumeration { .. } => {
            tr!("shell.audioAction.error.enumeration", code = code)
        }
        AudioEndpointError::Mute { .. } => tr!("shell.audioAction.error.mute", code = code),
        AudioEndpointError::SetDefault { .. } => {
            tr!("shell.audioAction.error.setDefault", code = code)
        }
        AudioEndpointError::NoDevices => tr!("shell.audioAction.error.noDevices"),
    }
}

/// Toggles the mute state of every active recording endpoint.
pub fn toggle_microphones(app: &Host) {
    let state = app.state::<AudioActionState>();
    let mut memory = state.0.lock().unwrap_or_else(|error| error.into_inner());
    match audio_endpoints::toggle_all_microphones(&mut memory) {
        Ok(outcome) => {
            let title = match outcome.mode {
                MicToggleMode::Muted => tr!("shell.audioAction.micMutedTitle"),
                MicToggleMode::Restored => tr!("shell.audioAction.micRestoredTitle"),
            };
            crate::shell::notify_audio_action(&title, &device_list(&outcome.devices));
        }
        Err(AudioEndpointError::NoDevices) => {
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.micTitle"),
                &tr!("shell.audioAction.noMicrophones"),
            );
        }
        Err(error) => {
            log::warn!("microphone mute action failed: {error:?}");
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.failedTitle"),
                &error_text(error),
            );
        }
    }
}

/// Advances the default playback device to the next active endpoint.
pub fn next_playback_device() {
    match audio_endpoints::cycle_default_endpoint(AudioEndpointFlow::Playback) {
        Ok(outcome) => {
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.playbackTitle"),
                &clean_name(&outcome.device.name),
            );
        }
        Err(AudioEndpointError::NoDevices) => {
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.playbackTitle"),
                &tr!("shell.audioAction.noPlayback"),
            );
        }
        Err(error) => {
            log::warn!("default playback device cycle failed: {error:?}");
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.failedTitle"),
                &error_text(error),
            );
        }
    }
}

/// Advances the default recording device to the next active endpoint.
pub fn next_recording_device() {
    match audio_endpoints::cycle_default_endpoint(AudioEndpointFlow::Recording) {
        Ok(outcome) => {
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.recordingTitle"),
                &clean_name(&outcome.device.name),
            );
        }
        Err(AudioEndpointError::NoDevices) => {
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.recordingTitle"),
                &tr!("shell.audioAction.noRecording"),
            );
        }
        Err(error) => {
            log::warn!("default recording device cycle failed: {error:?}");
            crate::shell::notify_audio_action(
                &tr!("shell.audioAction.failedTitle"),
                &error_text(error),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{clean_name, device_list, error_text};
    use goodgood_core::audio_endpoints::{AudioEndpoint, AudioEndpointError};

    fn endpoint(name: &str, muted: bool) -> AudioEndpoint {
        AudioEndpoint {
            id: format!("id-{name}"),
            name: name.into(),
            muted,
            is_default: false,
        }
    }

    #[test]
    fn device_list_names_the_devices_and_caps_the_overflow() {
        crate::catalog::register();
        let list = device_list(&[endpoint("Mic A", true), endpoint("Mic B", false)]);
        assert!(list.contains("Mic A"));
        assert!(list.contains("Mic B"));
        let many: Vec<_> = (0..6)
            .map(|index| endpoint(&format!("Mic {index}"), true))
            .collect();
        let list = device_list(&many);
        assert!(list.contains("Mic 3"));
        assert!(!list.contains("Mic 4"));
        assert!(list.contains('2'));
        assert!(!clean_name(" \t").is_empty());
        assert_eq!(clean_name("A\u{0007}B"), "AB");
    }

    #[test]
    fn audio_errors_show_their_code_and_no_device_has_its_own_message() {
        crate::catalog::register();
        let com = error_text(AudioEndpointError::Com {
            code: 0x8004_01f0_u32 as i32,
        });
        assert!(com.contains("0x800401f0"), "{com}");
        for error in [
            AudioEndpointError::Unavailable { code: 1 },
            AudioEndpointError::Enumeration { code: 2 },
            AudioEndpointError::Mute { code: 3 },
            AudioEndpointError::SetDefault { code: 4 },
            AudioEndpointError::NoDevices,
        ] {
            assert!(!error_text(error).is_empty());
        }
    }
}
