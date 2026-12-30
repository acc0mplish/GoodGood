//! Report helpers shared by the audit page's save, print and the command line:
//! the interface font from the preferences file.

use goodgood_document::Font;

/// The interface font from the preferences file, exactly as the command line
/// reads it.
pub(super) fn font_from_preferences(app: &crate::native_runtime::Host) -> Font {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("preferences.json"))
        .and_then(|path| goodgood_app::preferences::load(&path).ok())
        .map(|preferences| crate::cli::font_from_preferences(&preferences))
        .unwrap_or(Font::System)
}
