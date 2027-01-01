pub use goodgood_app::settings::*;
pub type SettingsView = goodgood_app::settings::SettingsView<crate::hotkey::HotkeyError>;

/// Checks an imported hotkey the way loading saved settings does and stores
/// its canonical form.
pub fn check_imported_hotkey(settings: &mut Settings) -> Result<(), &'static str> {
    for hotkey in [
        &mut settings.hotkey,
        &mut settings.kill_hotkey,
        &mut settings.mic_mute_hotkey,
        &mut settings.next_playback_hotkey,
        &mut settings.next_recording_hotkey,
    ] {
        let accelerator = crate::hotkey::parse(hotkey).map_err(|_| "hotkeyInvalid")?;
        *hotkey = accelerator.canonical();
    }
    Ok(())
}
