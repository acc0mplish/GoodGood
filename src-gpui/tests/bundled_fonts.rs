//! The bundled families are found by DirectWrite under their family names and
//! pick the right face for each weight.
#![cfg(target_os = "windows")]

use std::borrow::Cow;
use std::sync::Arc;

use goodgood_document::font::Family;
use gpui_test::{Font, FontWeight, Hsla, Platform, TextRun, TextSystem, WindowTextSystem, px};
use gpui_windows::WindowsPlatform;

fn run(font: &Font, text: &str) -> TextRun {
    TextRun {
        len: text.len(),
        font: font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn width(system: &WindowTextSystem, font: &Font, text: &str) -> f32 {
    system
        .layout_line(text, px(16.0), &[run(font, text)], None)
        .width
        .as_f32()
}

fn face(family: &str, weight: f32) -> Font {
    Font {
        family: family.to_string().into(),
        weight: FontWeight(weight),
        ..Default::default()
    }
}

#[test]
fn bundled_fonts_resolve_and_measure_through_directwrite() {
    let platform = WindowsPlatform::new(false).expect("create the Windows platform");
    let system = Arc::new(TextSystem::new(platform.text_system()));

    let mut fonts: Vec<Cow<'static, [u8]>> = Vec::new();
    for family in Family::ALL {
        let faces = family.load().expect("unpack the bundled family");
        fonts.extend(faces.all().into_iter().map(Cow::Borrowed));
    }
    system.add_fonts(fonts).expect("register the bundled fonts");

    let names = system.all_font_names();
    for family in ["Pretendard", "Freesentation"] {
        assert!(
            names.iter().any(|name| name == family),
            "{family} is not in the DirectWrite font set"
        );
    }
    // The original FreeSentation name table names each weight a separate family.
    for old in ["Freesentation 4", "Freesentation 5", "Freesentation 7"] {
        assert!(
            !names.iter().any(|name| name == old),
            "{old} still appears as a family"
        );
    }

    let sample = "GoodGood 한글 점검";
    let layout = WindowTextSystem::new(system.clone());
    let mut widths = std::collections::HashMap::new();
    let families: [(&str, &[f32]); 2] = [
        ("Pretendard", &[400.0, 500.0, 600.0, 700.0]),
        ("Freesentation", &[400.0, 500.0, 700.0]),
    ];
    for (family, weights) in families {
        for &weight in weights {
            let font = face(family, weight);
            let id = system.resolve_font(&font);
            let resolved = system
                .get_font_for_id(id)
                .unwrap_or_else(|| panic!("{family} {weight} fell back to a system font"));
            assert_eq!(resolved.family.as_ref(), family);
            assert_eq!(resolved.weight, FontWeight(weight));
            let measured = width(&layout, &font, sample);
            assert!(measured > 0.0, "{family} {weight} measured {measured}");
            widths.insert((family, weight.to_bits()), measured);
        }
    }

    let w = |family: &str, weight: f32| widths[&(family, weight.to_bits())];
    assert_ne!(
        w("Pretendard", 400.0),
        w("Freesentation", 400.0),
        "Pretendard and Freesentation draw the same width"
    );
    for family in ["Pretendard", "Freesentation"] {
        assert_ne!(w(family, 500.0), w(family, 400.0), "{family} 500 == 400");
        assert_ne!(w(family, 700.0), w(family, 400.0), "{family} 700 == 400");
        assert_ne!(w(family, 700.0), w(family, 500.0), "{family} 700 == 500");
    }
    // Weight 600 uses the Bold face, as the interface's 600 text expects.
    assert_eq!(w("Pretendard", 600.0), w("Pretendard", 700.0));
    let free_600 = face("Freesentation", 600.0);
    let free_600_id = system.resolve_font(&free_600);
    assert_eq!(
        system
            .get_font_for_id(free_600_id)
            .expect("Freesentation 600 resolves directly")
            .family
            .as_ref(),
        "Freesentation"
    );
    assert_eq!(
        width(&layout, &free_600, sample),
        w("Freesentation", 700.0),
        "Freesentation 600 does not use the Bold face"
    );
}
