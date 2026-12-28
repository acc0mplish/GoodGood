//! The bundled font files unpack to the recorded files.

use goodgood_document::font::{Family, gdi_family_name};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn be_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

fn be_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap())
}

/// The raw bytes of one table in a TrueType font.
fn table<'a>(data: &'a [u8], tag: &[u8; 4]) -> &'a [u8] {
    let count = usize::from(be_u16(data, 4));
    for index in 0..count {
        let at = 12 + index * 16;
        if &data[at..at + 4] == tag {
            let offset = be_u32(data, at + 8) as usize;
            let length = be_u32(data, at + 12) as usize;
            return &data[offset..offset + length];
        }
    }
    panic!("missing table {}", String::from_utf8_lossy(tag));
}

/// The Windows English string of `name_id` in a font's name table.
fn name_value(data: &[u8], name_id: u16) -> Option<String> {
    let names = table(data, b"name");
    let count = usize::from(be_u16(names, 2));
    let storage = usize::from(be_u16(names, 4));
    for index in 0..count {
        let record = 6 + index * 12;
        if be_u16(names, record) != 3
            || be_u16(names, record + 2) != 1
            || be_u16(names, record + 4) != 0x0409
            || be_u16(names, record + 6) != name_id
        {
            continue;
        }
        let length = usize::from(be_u16(names, record + 8));
        let offset = storage + usize::from(be_u16(names, record + 10));
        let bytes = &names[offset..offset + length];
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        return String::from_utf16(&units).ok();
    }
    None
}

fn table_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    sum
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
                "656d764a55114dac9f147cbfc022c7de72cc8695362f22faaf7eae2bbfc99f0d",
                "1192c0b9e72dafbc670689707a5b2d04a4ff1388bc063fde76013d8d18ae137c",
                "f7785062271da803e59cff7f92b6080a6d0c8a4fe85868c0c7730580497a7140",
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
            Some(family.name()),
            "{family:?} regular"
        );
        assert_eq!(
            gdi_family_name(faces.bold).as_deref(),
            Some(family.name()),
            "{family:?} bold"
        );
    }
    // The normal form of the FreeSentation name table names one family for all
    // three faces.
    let freesentation = Family::Freesentation.load().expect("unpack");
    assert_eq!(
        gdi_family_name(freesentation.medium).as_deref(),
        Some("Freesentation")
    );
}

#[test]
fn freesentation_faces_share_one_normalized_family_name() {
    let freesentation = Family::Freesentation.load().expect("unpack");
    let faces = [
        (freesentation.regular, "Regular", "Freesentation-Regular"),
        (freesentation.medium, "Medium", "Freesentation-Medium"),
        (freesentation.bold, "Bold", "Freesentation-Bold"),
    ];
    for (face, subfamily, postscript) in faces {
        assert_eq!(name_value(face, 1).as_deref(), Some("Freesentation"));
        assert_eq!(name_value(face, 2).as_deref(), Some(subfamily));
        let full = format!("Freesentation {subfamily}");
        assert_eq!(name_value(face, 4).as_deref(), Some(full.as_str()));
        assert_eq!(name_value(face, 6).as_deref(), Some(postscript));
        assert_eq!(name_value(face, 16).as_deref(), Some("Freesentation"));
        assert_eq!(name_value(face, 17).as_deref(), Some(subfamily));
        assert_eq!(
            name_value(face, 7).as_deref(),
            Some("Freesentation is a trademark of Lee Juim.")
        );
    }
}

#[test]
fn freesentation_outlines_match_the_original_faces() {
    let freesentation = Family::Freesentation.load().expect("unpack");
    let originals = [
        (
            freesentation.regular,
            "5a104c19d8b12874af8be72faa7fc04722be1623da82b2a923eb09d98c6cd1fd",
        ),
        (
            freesentation.medium,
            "4cc341fca6fe2497e543638d8e4551a47ae5d17abca9d4b3b03144516f288a18",
        ),
        (
            freesentation.bold,
            "32990b7eb901ae2653388e44ef8eeeab6913852c76307e542d0b4dc9a3c6979f",
        ),
    ];
    for (face, expected) in originals {
        assert_eq!(digest(table(face, b"glyf")), expected);
    }
}

#[test]
fn rewritten_font_tables_have_valid_checksums() {
    for family in Family::ALL {
        let faces = family.load().expect("unpack the bundled family");
        for face in faces.all() {
            assert_eq!(table_checksum(face), 0xb1b0_afba, "{family:?}");
            let count = usize::from(be_u16(face, 4));
            for index in 0..count {
                let at = 12 + index * 16;
                let tag = &face[at..at + 4];
                let stored = be_u32(face, at + 4);
                let bytes = table(face, tag.try_into().unwrap());
                let expected = if tag == b"head" {
                    let mut zeroed = bytes.to_vec();
                    zeroed[8..12].fill(0);
                    table_checksum(&zeroed)
                } else {
                    table_checksum(bytes)
                };
                assert_eq!(
                    stored,
                    expected,
                    "{family:?} {}",
                    String::from_utf8_lossy(tag)
                );
            }
        }
    }
}
