//! The bundled font files unpack to the recorded originals.

use goodgood_document::font::{Family, gdi_family_name};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

#[test]
fn every_face_matches_the_file_recorded_by_scripts_fonts_mjs() {
    let recorded: [(Family, [&str; 3]); 2] = [
        (
            Family::Pretendard,
            [
                "6d0af5258997aec7354a6e340fc2325ba321c410ca48b3af858c8c3d6e92a324",
                "3bae579377eb8e9ac412cb4809ebc3de1d956ed75995c1e346f0c1311053f4e2",
                "c16b88c670d23e83fa1170c954cbc4822d3b8dad3c3cde15d798a94b43d97985",
            ],
        ),
        (
            Family::Freesentation,
            [
                "0d5e767d3c40e449462fa5e6cbe40c03e1031e4a955acb45087ad341ecad1dc1",
                "760568d7466b59c9aa21db4c44b7c1aab7a2369080220d4142c4a5b0de0bf4fc",
                "5761148fd2b30ffd516fb78fea58b5b6ef73b3ad7245efd00ae4e5ca23a33509",
            ],
        ),
    ];
    for (family, hashes) in recorded {
        let faces = family.load().expect("unpack the bundled family");
        for (face, expected) in faces.all().into_iter().zip(hashes) {
            assert_eq!(digest(face), expected, "{:?}", family);
        }
        // The family name is the reserved name the license declares.
        assert_eq!(faces.name, family.name());
        assert!(faces.regular.len() > 2_000_000);
        assert!(faces.medium.len() > 2_000_000);
        assert!(faces.bold.len() > 2_000_000);
    }
}

#[test]
fn a_family_is_unpacked_once() {
    let first = Family::Pretendard.load().expect("unpack");
    let second = Family::Pretendard.load().expect("unpack");
    assert!(std::ptr::eq(first, second));
}

#[test]
fn the_settings_ids_round_trip() {
    for family in Family::ALL {
        assert_eq!(Family::from_id(family.id()), Some(family));
    }
    assert_eq!(Family::from_id("system"), None);
    assert!(
        Family::Pretendard
            .license()
            .contains("Reserved Font Name Pretendard")
    );
    assert!(
        Family::Freesentation
            .license()
            .contains("SIL OPEN FONT LICENSE")
    );
}

#[test]
fn the_gdi_family_names_come_from_the_font_name_tables() {
    for family in Family::ALL {
        let faces = family.load().expect("unpack the bundled family");
        assert_eq!(
            gdi_family_name(faces.regular).as_deref(),
            Some(family.gdi_name(false)),
            "{family:?} regular"
        );
        assert_eq!(
            gdi_family_name(faces.bold).as_deref(),
            Some(family.gdi_name(true)),
            "{family:?} bold"
        );
    }
    // The medium face names the weight in the family name too.
    let freesentation = Family::Freesentation.load().expect("unpack");
    assert_eq!(
        gdi_family_name(freesentation.medium).as_deref(),
        Some("Freesentation 5 Medium")
    );
}
