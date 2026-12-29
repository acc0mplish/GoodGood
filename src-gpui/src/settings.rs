pub use goodgood_app::settings::*;
pub type SettingsView = goodgood_app::settings::SettingsView<crate::hotkey::HotkeyError>;

/// Checks an imported hotkey the way loading saved settings does and stores
/// its canonical form.
pub fn check_imported_hotkey(settings: &mut Settings) -> Result<(), &'static str> {
    let accelerator = crate::hotkey::parse(&settings.hotkey).map_err(|_| "hotkeyInvalid")?;
    settings.hotkey = accelerator.canonical();
    let kill = crate::hotkey::parse(&settings.kill_hotkey).map_err(|_| "hotkeyInvalid")?;
    settings.kill_hotkey = kill.canonical();
    Ok(())
}
