//! The font families shipped with the program.
//!
//! The files are TrueType fonts under the SIL Open Font License, stored
//! brotli-compressed by `scripts/fonts.mjs`. Pretendard's files are
//! unmodified; FreeSentation's have only their name table normalized so the
//! three weights form one family. A family is unpacked once and stays in
//! memory for the life of the process.

use std::io::Read;
use std::path::PathBuf;
use std::sync::OnceLock;

use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, MetadataProvider, Tag};

use crate::Error;

/// A family that is part of the program. Both are complete for Hangul;
/// characters they lack are drawn with a system font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Pretendard,
    Freesentation,
}

/// The three weights of a family, as TrueType files.
///
/// The interface emphasizes labels at weight 500; without a Medium file those
/// would be drawn with the regular one and lose their emphasis.
pub struct Faces {
    pub family: Family,
    /// The family name in the font, for programs that pick a font by name.
    pub name: &'static str,
    pub regular: &'static [u8],
    pub medium: &'static [u8],
    pub bold: &'static [u8],
}

impl Faces {
    /// The file to draw text of `bold` with. Weight 600 and above uses Bold.
    pub fn face(&self, bold: bool) -> &'static [u8] {
        if bold { self.bold } else { self.regular }
    }

    /// Every file, for a text system that picks the weight itself.
    pub fn all(&self) -> [&'static [u8]; 3] {
        [self.regular, self.medium, self.bold]
    }
}

impl Family {
    pub const ALL: [Self; 2] = [Self::Pretendard, Self::Freesentation];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pretendard => "Pretendard",
            Self::Freesentation => "Freesentation",
        }
    }

    /// The name of the family in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Pretendard => "pretendard",
            Self::Freesentation => "freesentation",
        }
    }

    /// The family name GDI knows each face by (name ID 1 of the font). Both
    /// bundled families name all their weights under one family; the weight
    /// argument is kept for callers that pick the face by weight.
    pub fn gdi_name(self, _bold: bool) -> &'static str {
        match self {
            Self::Pretendard => "Pretendard",
            Self::Freesentation => "Freesentation",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.id() == id)
    }

    /// The text of the family's license, to ship with the program.
    pub fn license(self) -> &'static str {
        match self {
            Self::Pretendard => include_str!("../fonts/OFL-Pretendard.txt"),
            Self::Freesentation => include_str!("../fonts/OFL-Freesentation.txt"),
        }
    }

    /// Unpacks the family on the first call and returns it.
    pub fn load(self) -> Result<&'static Faces, Error> {
        let (cell, packed): (&OnceLock<Result<Faces, String>>, [&[u8]; 3]) = match self {
            Self::Pretendard => (
                &PRETENDARD,
                [
                    include_bytes!("../fonts/Pretendard-Regular.ttf.br"),
                    include_bytes!("../fonts/Pretendard-Medium.ttf.br"),
                    include_bytes!("../fonts/Pretendard-Bold.ttf.br"),
                ],
            ),
            Self::Freesentation => (
                &FREESENTATION,
                [
                    include_bytes!("../fonts/Freesentation-4Regular.ttf.br"),
                    include_bytes!("../fonts/Freesentation-5Medium.ttf.br"),
                    include_bytes!("../fonts/Freesentation-7Bold.ttf.br"),
                ],
            ),
        };
        cell.get_or_init(|| unpack(self, packed))
            .as_ref()
            .map_err(|message| Error::Font(message.clone()))
    }
}

static PRETENDARD: OnceLock<Result<Faces, String>> = OnceLock::new();
static FREESENTATION: OnceLock<Result<Faces, String>> = OnceLock::new();

/// The largest font file the PDF encoder reads from the system.
pub(crate) const MAX_FONT_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// One system fallback font candidate, named by file so the order is fixed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Candidate {
    pub file: &'static str,
    /// The PostScript-safe name written to the PDF.
    pub name: &'static str,
    pub bold: bool,
}

/// The system fallback fonts, in the fixed order the design names them.
pub(crate) const CANDIDATES: [Candidate; 6] = [
    Candidate {
        file: "malgun.ttf",
        name: "MalgunGothic",
        bold: false,
    },
    Candidate {
        file: "malgunbd.ttf",
        name: "MalgunGothic-Bold",
        bold: true,
    },
    Candidate {
        file: "YuGothR.ttc",
        name: "YuGothic-Regular",
        bold: false,
    },
    Candidate {
        file: "YuGothB.ttc",
        name: "YuGothic-Bold",
        bold: true,
    },
    Candidate {
        file: "meiryo.ttc",
        name: "Meiryo",
        bold: false,
    },
    Candidate {
        file: "seguisym.ttf",
        name: "SegoeUISymbol",
        bold: false,
    },
];

/// What the PDF encoder reads from a font file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FontInfo {
    pub units_per_em: f32,
    pub glyph_count: u16,
    pub ascent: f32,
    pub descent: f32,
    pub bbox: [f32; 4],
    pub fs_type: u16,
}

fn be_i16(bytes: &[u8], offset: usize) -> Option<i16> {
    Some(i16::from_be_bytes([
        *bytes.get(offset)?,
        *bytes.get(offset + 1)?,
    ]))
}

fn be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes([
        *bytes.get(offset)?,
        *bytes.get(offset + 1)?,
    ]))
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

/// The GDI family name of a font file: name ID 1, preferring the Windows
/// English record.
pub fn gdi_family_name(data: &[u8]) -> Option<String> {
    let tables = usize::from(be_u16(data, 4)?);
    let mut name_table = None;
    for index in 0..tables {
        let record = 12 + index * 16;
        let tag = data.get(record..record + 4)?;
        if tag == b"name" {
            let offset = be_u32(data, record + 8)? as usize;
            let length = be_u32(data, record + 12)? as usize;
            name_table = Some(data.get(offset..offset.checked_add(length)?)?);
            break;
        }
    }
    let table = name_table?;
    let count = usize::from(be_u16(table, 2)?);
    let strings = usize::from(be_u16(table, 4)?);
    let mut best: Option<(u8, String)> = None;
    for index in 0..count {
        let record = 6 + index * 12;
        let platform = be_u16(table, record)?;
        let encoding = be_u16(table, record + 2)?;
        let language = be_u16(table, record + 4)?;
        let name_id = be_u16(table, record + 6)?;
        let length = usize::from(be_u16(table, record + 8)?);
        let offset = strings + usize::from(be_u16(table, record + 10)?);
        if name_id != 1 {
            continue;
        }
        let bytes = table.get(offset..offset.checked_add(length)?)?;
        let text = match platform {
            0 | 3 if bytes.len() % 2 == 0 => {
                let units: Vec<u16> = (0..bytes.len() / 2)
                    .map(|index| u16::from_be_bytes([bytes[index * 2], bytes[index * 2 + 1]]))
                    .collect();
                String::from_utf16(&units).ok()?
            }
            1 | 3 => String::from_utf8(bytes.to_vec()).ok()?,
            _ => continue,
        };
        let score = match (platform, encoding, language) {
            (3, 1, 0x0409) => 3,
            (3, _, 0x0409) => 2,
            (3, 1, _) | (0, _, _) => 1,
            _ => 0,
        };
        if best.as_ref().is_none_or(|(kept, _)| score > *kept) {
            best = Some((score, text));
        }
    }
    best.map(|(_, text)| text)
}

/// Reads the metrics, bounding box and embedding permissions with skrifa.
pub(crate) fn inspect(data: &[u8]) -> Result<FontInfo, String> {
    let font = FontRef::from_index(data, 0).map_err(|error| error.to_string())?;
    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
    let units_per_em = metrics.units_per_em as f32;
    if units_per_em <= 0.0 {
        return Err("units per em is zero".into());
    }
    let glyph_count = metrics.glyph_count;
    let head = font
        .table_data(Tag::new(b"head"))
        .ok_or_else(|| "no head table".to_string())?;
    let head = head.as_bytes();
    let bbox = [
        f32::from(be_i16(head, 36).ok_or_else(|| "short head table".to_string())?),
        f32::from(be_i16(head, 40).ok_or_else(|| "short head table".to_string())?),
        f32::from(be_i16(head, 44).ok_or_else(|| "short head table".to_string())?),
        f32::from(be_i16(head, 48).ok_or_else(|| "short head table".to_string())?),
    ];
    let fs_type = font
        .table_data(Tag::new(b"OS/2"))
        .and_then(|table| be_u16(table.as_bytes(), 8))
        .unwrap_or(0);
    if font.table_data(Tag::new(b"glyf")).is_none() || font.table_data(Tag::new(b"loca")).is_none()
    {
        return Err("not a TrueType outline font".into());
    }
    Ok(FontInfo {
        units_per_em,
        glyph_count,
        ascent: metrics.ascent,
        descent: metrics.descent,
        bbox,
        fs_type,
    })
}

/// The glyph of `ch` and its advance in font units, when the font has one.
pub(crate) fn lookup_glyph(data: &[u8], info: &FontInfo, ch: char) -> Option<(u16, f32)> {
    let font = FontRef::from_index(data, 0).ok()?;
    let gid = font.charmap().map(ch)?;
    let id = gid.to_u32();
    if id == 0 || id >= u32::from(info.glyph_count) {
        return None;
    }
    let advance = font
        .glyph_metrics(Size::unscaled(), LocationRef::default())
        .advance_width(gid)
        .unwrap_or(0.0);
    Some((u16::try_from(id).ok()?, advance))
}

/// The glyph numbers of the components a composite glyph draws.
pub(crate) fn components(data: &[u8], info: &FontInfo, gid: u16) -> Vec<u16> {
    let Ok(font) = FontRef::from_index(data, 0) else {
        return Vec::new();
    };
    let Some(head) = font.table_data(Tag::new(b"head")) else {
        return Vec::new();
    };
    let long_loca = matches!(be_i16(head.as_bytes(), 50), Some(value) if value != 0);
    let (Some(loca), Some(glyf)) = (
        font.table_data(Tag::new(b"loca")),
        font.table_data(Tag::new(b"glyf")),
    ) else {
        return Vec::new();
    };
    let (loca, glyf) = (loca.as_bytes(), glyf.as_bytes());
    let count = usize::from(info.glyph_count);
    let index = usize::from(gid);
    if index >= count {
        return Vec::new();
    }
    let offset = |at: usize| -> Option<(usize, usize)> {
        let next = at + 1;
        if long_loca {
            Some((
                usize::try_from(u32::from_be_bytes(
                    loca.get(at * 4..at * 4 + 4)?.try_into().ok()?,
                ))
                .ok()?,
                usize::try_from(u32::from_be_bytes(
                    loca.get(next * 4..next * 4 + 4)?.try_into().ok()?,
                ))
                .ok()?,
            ))
        } else {
            Some((
                usize::from(be_u16(loca, at * 2)?) * 2,
                usize::from(be_u16(loca, next * 2)?) * 2,
            ))
        }
    };
    let Some((start, end)) = offset(index) else {
        return Vec::new();
    };
    let Some(body) = glyf.get(start..end) else {
        return Vec::new();
    };
    if body.len() < 10 || be_i16(body, 0).unwrap_or(0) >= 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut at = 10usize;
    while let Some(flags) = be_u16(body, at) {
        let Some(component) = be_u16(body, at + 2) else {
            break;
        };
        out.push(component);
        at += 4;
        at += if flags & 0x0001 != 0 { 4 } else { 2 };
        if flags & 0x0008 != 0 {
            at += 2;
        } else if flags & 0x0040 != 0 {
            at += 4;
        } else if flags & 0x0080 != 0 {
            at += 8;
        }
        if flags & 0x0020 == 0 {
            break;
        }
    }
    out
}

/// Whether `value` is an absolute path on a drive letter, not a UNC, device
/// or relative path.
fn local_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
        && !value.chars().any(char::is_control)
        && !value[3..].contains([':', '"', '<', '>', '|', '?', '*'])
        && !value[3..].split(['\\', '/']).any(|part| part == "..")
}

/// Whether `value` names a local fixed drive: the drive type is asked of
/// Windows rather than inferred from the letter.
#[cfg(windows)]
fn fixed_drive_path(value: &str) -> bool {
    if !local_drive_path(value) {
        return false;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_FIXED: u32 = 3;
    let root: Vec<u16> = value
        .chars()
        .take(3)
        .collect::<String>()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    (unsafe { GetDriveTypeW(root.as_ptr()) }) == DRIVE_FIXED
}

#[cfg(not(windows))]
fn fixed_drive_path(value: &str) -> bool {
    local_drive_path(value)
}

/// The Windows directory from the system, not from the inherited `WINDIR`
/// variable that a process started by another account can carry.
#[cfg(windows)]
fn system_windows_dir() -> Option<PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = vec![0u16; 1024];
    let length = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return None;
    }
    let path = String::from_utf16_lossy(&buffer[..length]);
    local_drive_path(&path).then(|| PathBuf::from(path))
}

#[cfg(not(windows))]
fn system_windows_dir() -> Option<PathBuf> {
    None
}

fn choose_windows_dir(system: Option<PathBuf>, env: Option<&str>) -> PathBuf {
    if let Some(system) = system.filter(|path| path.to_str().is_some_and(local_drive_path)) {
        return system;
    }
    if let Some(env) = env.filter(|value| local_drive_path(value)) {
        return PathBuf::from(env);
    }
    PathBuf::from(r"C:\Windows")
}

/// The directory system fallback fonts are read from.
pub(crate) fn fonts_dir() -> PathBuf {
    // `WINDIR` may be set by whoever started an elevated process; only a
    // local fixed drive's absolute path is accepted as a fallback when the
    // system call itself fails.
    let env = std::env::var_os("WINDIR")
        .and_then(|value| value.into_string().ok())
        .filter(|value| fixed_drive_path(value));
    choose_windows_dir(system_windows_dir(), env.as_deref()).join("Fonts")
}

fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Reads a candidate system font, rejecting links, large files and restricted
/// embedding. Only the file name is logged, never the directory.
pub(crate) fn read_candidate(candidate: &Candidate) -> Option<Vec<u8>> {
    let path = fonts_dir().join(candidate.file);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(_) => {
            log::debug!("fallback font {}: missing", candidate.file);
            return None;
        }
    };
    if is_reparse(&metadata) {
        log::info!("fallback font {}: reparse point", candidate.file);
        return None;
    }
    if !metadata.is_file() {
        log::info!("fallback font {}: not a file", candidate.file);
        return None;
    }
    if metadata.len() > MAX_FONT_FILE_BYTES {
        log::info!("fallback font {}: too large", candidate.file);
        return None;
    }
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(_) => {
            log::info!("fallback font {}: unreadable", candidate.file);
            return None;
        }
    };
    let mut data = Vec::new();
    if file
        .take(MAX_FONT_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .is_err()
    {
        log::info!("fallback font {}: unreadable", candidate.file);
        return None;
    }
    if data.len() as u64 > MAX_FONT_FILE_BYTES {
        log::info!("fallback font {}: too large", candidate.file);
        return None;
    }
    let info = match inspect(&data) {
        Ok(info) => info,
        Err(reason) => {
            log::info!("fallback font {}: {reason}", candidate.file);
            return None;
        }
    };
    if info.fs_type & 0x0002 != 0 || info.fs_type & 0x0100 != 0 {
        log::info!("fallback font {}: embedding restricted", candidate.file);
        return None;
    }
    Some(data)
}

fn unpack(family: Family, packed: [&'static [u8]; 3]) -> Result<Faces, String> {
    let unpack = |bytes: &'static [u8]| -> Result<&'static [u8], String> {
        let mut plain = Vec::with_capacity(bytes.len() * 3);
        brotli::Decompressor::new(bytes, 64 * 1024)
            .read_to_end(&mut plain)
            .map_err(|error| format!("{}: {error}", family.name()))?;
        // The text system keeps the address of the font data.
        Ok(Box::leak(plain.into_boxed_slice()))
    };
    Ok(Faces {
        family,
        name: family.name(),
        regular: unpack(packed[0])?,
        medium: unpack(packed[1])?,
        bold: unpack(packed[2])?,
    })
}

#[cfg(test)]
mod tests {
    use super::{choose_windows_dir, fonts_dir, local_drive_path};
    use std::path::{Path, PathBuf};

    #[test]
    fn windows_directories_must_be_local_absolute_paths() {
        for bad in [
            r"\\attacker.example\share",
            r"\\?\C:\Windows",
            r"\\.\C:\Windows",
            r"\Windows",
            "Windows",
            r"C:Windows",
            r"C:\..\Windows",
            "C:\\Win:dows",
        ] {
            assert!(!local_drive_path(bad), "{bad}");
        }
        for good in [r"C:\Windows", r"D:\Win NT", "C:/Windows"] {
            assert!(local_drive_path(good), "{good}");
        }
        assert_eq!(
            choose_windows_dir(
                Some(PathBuf::from(r"D:\Win")),
                Some(r"\\attacker.example\share")
            ),
            PathBuf::from(r"D:\Win")
        );
        assert_eq!(
            choose_windows_dir(None, Some(r"\\attacker.example\share")),
            PathBuf::from(r"C:\Windows")
        );
        assert_eq!(
            choose_windows_dir(None, Some(r"relative\Windows")),
            PathBuf::from(r"C:\Windows")
        );
        assert_eq!(
            choose_windows_dir(None, Some(r"C:\Custom")),
            PathBuf::from(r"C:\Custom")
        );
    }

    #[cfg(windows)]
    #[test]
    fn fallback_fonts_follow_the_windows_directory() {
        let system = super::system_windows_dir().expect("GetWindowsDirectoryW");
        assert_eq!(fonts_dir(), system.join("Fonts"));
        assert!(super::fixed_drive_path(&system.to_string_lossy()));
        assert!(fonts_dir().ends_with(Path::new("Fonts")));
    }
}
