//! Interface scale and base font size.
//!
//! Scaling grows the window's scale factor and shrinks its content viewport.
//! Layout, painting, pointer coordinates and caption hit testing stay aligned.
//! Font size scales text from a 13 px baseline; spacing and controls keep their pixels.
use super::{prefs::Prefs, theme};
use gpui_kit::{App, Window};
use serde_json::Value;
use std::ops::RangeInclusive;

/// `uiScale`: percent of the display scale.
pub static SCALE: Setting = Setting {
    key: "uiScale",
    range: 80..=150,
    default: 100,
};
/// `fontSize`: the base font size in pixels.
pub static FONT_SIZE: Setting = Setting {
    key: "fontSize",
    range: 11..=20,
    default: 13,
};

/// `fontFamily`: the interface family. Bundled families come from the
/// program's font data; `system` keeps the platform families.
pub const FONT_FAMILY_KEY: &str = "fontFamily";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontFamily {
    #[default]
    System,
    Pretendard,
    Freesentation,
}

impl FontFamily {
    pub const ALL: [Self; 3] = [Self::System, Self::Pretendard, Self::Freesentation];

    /// The stored value; anything unrecognized reads as the system font.
    pub fn parse(value: &str) -> Self {
        match value {
            "pretendard" => Self::Pretendard,
            "freesentation" => Self::Freesentation,
            _ => Self::System,
        }
    }

    /// The saved choice, with unknown or malformed values read as system.
    pub fn load(prefs: &Prefs) -> Self {
        let value = prefs.get::<String>(FONT_FAMILY_KEY, String::from("system"));
        Self::parse(&value)
    }

    /// The value stored in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Pretendard => "pretendard",
            Self::Freesentation => "freesentation",
        }
    }

    /// The bundled family this choice names, if any.
    pub fn bundle(self) -> Option<goodgood_document::font::Family> {
        match self {
            Self::System => None,
            Self::Pretendard => Some(goodgood_document::font::Family::Pretendard),
            Self::Freesentation => Some(goodgood_document::font::Family::Freesentation),
        }
    }

    /// The locale key naming this choice in the settings page.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::System => "settings.appearance.fontFamilySystem",
            Self::Pretendard => "settings.appearance.fontFamilyPretendard",
            Self::Freesentation => "settings.appearance.fontFamilyFreesentation",
        }
    }
}

pub struct Setting {
    pub key: &'static str,
    pub range: RangeInclusive<u32>,
    pub default: u32,
}

impl Setting {
    /// The stored value when it is an integer in range, else the default.
    pub fn load(&self, prefs: &Prefs) -> u32 {
        self.valid(&prefs.get(self.key, Value::Null))
            .unwrap_or(self.default)
    }

    fn valid(&self, value: &Value) -> Option<u32> {
        let value = value.as_f64()?;
        (value.fract() == 0.
            && value >= f64::from(*self.range.start())
            && value <= f64::from(*self.range.end()))
        .then_some(value as u32)
    }

    /// What typed text commits as: a number is rounded into the range,
    /// anything else gives the default (the interface's `onChange`).
    pub fn parse(&self, text: &str) -> u32 {
        match crate::regional::parse_decimal(text) {
            Some(value) => value
                .clamp(f64::from(*self.range.start()), f64::from(*self.range.end()))
                .round() as u32,
            _ => self.default,
        }
    }

    /// One step of the box's text up or down, as Chromium steps a number
    /// input (`step="1"`) from its spin button or arrow keys: text that is not
    /// a number starts at the minimum, a value past the end it moves away
    /// from comes back to that end, a fraction goes to the next whole number
    /// that way, and a value at (or past) the end it moves toward stays
    /// (`None`).
    pub fn spin(&self, text: &str, up: bool) -> Option<u32> {
        let (min, max) = (*self.range.start(), *self.range.end());
        let Some(value) = crate::regional::parse_decimal(text) else {
            return Some(min);
        };
        let (low, high) = (f64::from(min), f64::from(max));
        let next = if up {
            if value < low {
                return Some(min);
            }
            if value >= high {
                return None;
            }
            if value.fract() == 0. {
                value + 1.
            } else {
                value.ceil()
            }
        } else {
            if value > high {
                return Some(max);
            }
            if value <= low {
                return None;
            }
            if value.fract() == 0. {
                value - 1.
            } else {
                value.floor()
            }
        };
        Some(next.clamp(low, high) as u32)
    }
}

/// Zooms the window's content to `scale` percent of the display scale.
pub fn apply_scale(scale: u32, window: &mut Window, cx: &mut App) {
    window.set_content_zoom(scale as f32 / 100., cx);
}

/// Sets the base font size text sizes follow. The caller applies the theme
/// again and redraws the window.
pub fn apply_font_size(size: u32) {
    theme::set_font_size(size as f32);
}

/// Selects the interface family, clears the font caches and registers a
/// bundled family with the text system once. The caller applies the theme
/// again and redraws the window.
pub fn apply_font_family(family: FontFamily, cx: &App) {
    theme::set_font_family(family);
    theme::ensure_bundled_font(family, cx);
}

#[cfg(test)]
mod tests {
    use super::{FONT_FAMILY_KEY, FONT_SIZE, FontFamily, SCALE};
    use serde_json::json;

    #[test]
    fn font_family_values_map_to_known_families_and_unknown_to_system() {
        assert_eq!(FontFamily::parse("system"), FontFamily::System);
        assert_eq!(FontFamily::parse("pretendard"), FontFamily::Pretendard);
        assert_eq!(
            FontFamily::parse("freesentation"),
            FontFamily::Freesentation
        );
        for unknown in ["", "unknown", "Pretendard", "segoe", " system "] {
            assert_eq!(
                FontFamily::parse(unknown),
                FontFamily::System,
                "{unknown:?}"
            );
        }
        for family in FontFamily::ALL {
            assert_eq!(FontFamily::parse(family.id()), family);
        }
        assert_eq!(FontFamily::System.id(), "system");
        assert_eq!(FontFamily::Pretendard.id(), "pretendard");
        assert_eq!(FontFamily::Freesentation.id(), "freesentation");
        assert_eq!(FontFamily::System.bundle(), None);
        assert_eq!(
            FontFamily::Pretendard.bundle(),
            Some(goodgood_document::font::Family::Pretendard)
        );
        assert_eq!(
            FontFamily::Freesentation.bundle(),
            Some(goodgood_document::font::Family::Freesentation)
        );
        assert_eq!(FONT_FAMILY_KEY, "fontFamily");
    }

    #[test]
    fn stored_values_are_integers_in_range() {
        assert_eq!(SCALE.valid(&json!(125)), Some(125));
        assert_eq!(SCALE.valid(&json!(125.0)), Some(125));
        assert_eq!(SCALE.valid(&json!(125.5)), None);
        assert_eq!(SCALE.valid(&json!(999)), None);
        assert_eq!(SCALE.valid(&json!("125")), None);
        assert_eq!(FONT_SIZE.valid(&json!(11)), Some(11));
        assert_eq!(FONT_SIZE.valid(&json!(21)), None);
    }

    #[test]
    fn typed_values_round_into_range() {
        assert_eq!(SCALE.parse("125"), 125);
        assert_eq!(SCALE.parse(" 124.6 "), 125);
        assert_eq!(SCALE.parse("10"), 80);
        assert_eq!(SCALE.parse("1e3"), 150);
        assert_eq!(SCALE.parse(""), 100);
        assert_eq!(SCALE.parse("abc"), 100);
        assert_eq!(FONT_SIZE.parse("19.5"), 20);
        assert_eq!(FONT_SIZE.parse("-4"), 11);
    }

    /// The cases measured on the interface's font size box (11–20).
    #[test]
    fn spinning_steps_text_like_chromium() {
        let spin = |text, up| FONT_SIZE.spin(text, up);
        assert_eq!(spin("15", true), Some(16));
        assert_eq!(spin("15", false), Some(14));
        assert_eq!(spin("20", true), None);
        assert_eq!(spin("11", false), None);
        assert_eq!(spin("", true), Some(11));
        assert_eq!(spin("", false), Some(11));
        assert_eq!(spin("25", false), Some(20));
        assert_eq!(spin("25", true), None);
        assert_eq!(spin("5", true), Some(11));
        assert_eq!(spin("5", false), None);
        assert_eq!(spin("-3", true), Some(11));
        assert_eq!(spin("1e1", true), Some(11));
        assert_eq!(spin("12.5", true), Some(13));
        assert_eq!(spin("12.2", true), Some(13));
        assert_eq!(spin("12.5", false), Some(12));
        assert_eq!(spin("12.2", false), Some(12));
        assert_eq!(SCALE.spin("150", true), None);
        assert_eq!(SCALE.spin("abc", false), Some(80));
    }
}
