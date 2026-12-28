//! The font families shipped with the program.
//!
//! The files are unmodified TrueType fonts under the SIL Open Font License,
//! stored brotli-compressed by `scripts/fonts.mjs`. A family is unpacked once
//! and stays in memory for the life of the process.

use std::io::Read;
use std::sync::OnceLock;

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
