//! Font resolution shared by the PDF writer and the printer page list: picks
//! the bundled face first (or a system Japanese font for kana), falls back to
//! the system candidates for other characters, and draws characters no font
//! has as an empty box.

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::font::{self, CANDIDATES, Candidate, Family, FontInfo};
use crate::layout::{Glyphs, Resolved};
use crate::{Document, Error};

const MISSING_BOX_ADVANCE: f32 = 0.6;

/// Which family or system file a slot draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotFace {
    Bundled { family: Family, bold: bool },
    Fallback { file: &'static str, bold: bool },
}

pub(crate) struct FontSlot {
    pub name: String,
    pub data: Cow<'static, [u8]>,
    pub info: FontInfo,
    /// Original glyph number to the character that asked for it and its
    /// advance in em fractions.
    pub used: BTreeMap<u16, (char, f32)>,
    pub face: SlotFace,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CandidateState {
    Untried,
    Skipped,
    Ready(usize),
}

struct CandidateEntry {
    candidate: Candidate,
    state: CandidateState,
}

pub(crate) struct Registry {
    pub slots: Vec<FontSlot>,
    candidates: Vec<CandidateEntry>,
    cache: BTreeMap<(char, bool), Resolved>,
}

fn is_kana(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F
    )
}

/// CJK unified ideographs, which the Japanese fallback fonts also cover.
fn is_han(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2EBEF
            | 0x30000..=0x3134F
    )
}

/// The Japanese system fallback fonts, named by file so the order is fixed.
fn is_japanese_candidate(file: &str) -> bool {
    matches!(file, "YuGothR.ttc" | "YuGothB.ttc" | "meiryo.ttc")
}

impl Registry {
    pub(crate) fn new(document: &Document) -> Result<Self, Error> {
        let family = document.font.family();
        let faces = family.load()?;
        let regular_info = font::inspect(faces.face(false)).map_err(Error::Font)?;
        let bold_info = font::inspect(faces.face(true)).map_err(Error::Font)?;
        let slots = vec![
            FontSlot {
                name: faces.name.to_string(),
                data: Cow::Borrowed(faces.face(false)),
                info: regular_info,
                used: BTreeMap::new(),
                face: SlotFace::Bundled {
                    family,
                    bold: false,
                },
            },
            FontSlot {
                name: format!("{}-Bold", faces.name),
                data: Cow::Borrowed(faces.face(true)),
                info: bold_info,
                used: BTreeMap::new(),
                face: SlotFace::Bundled { family, bold: true },
            },
        ];
        let candidates = CANDIDATES
            .iter()
            .map(|candidate| CandidateEntry {
                candidate: *candidate,
                state: CandidateState::Untried,
            })
            .collect();
        Ok(Self {
            slots,
            candidates,
            cache: BTreeMap::new(),
        })
    }

    fn query_slot(&mut self, slot_idx: usize, ch: char) -> Option<Resolved> {
        let info = self.slots.get(slot_idx)?.info;
        let found = {
            let slot = &self.slots[slot_idx];
            font::lookup_glyph(slot.data.as_ref(), &info, ch)
        };
        let (gid, advance) = found?;
        let advance_em = (advance / info.units_per_em).max(0.0);
        let slot = &mut self.slots[slot_idx];
        slot.used.entry(gid).or_insert((ch, advance_em));
        Some(Resolved {
            font: Some(slot_idx),
            gid,
            advance: advance_em,
        })
    }

    fn ensure_candidate(&mut self, index: usize) -> Option<usize> {
        match self.candidates[index].state {
            CandidateState::Ready(slot) => Some(slot),
            CandidateState::Skipped => None,
            CandidateState::Untried => {
                let candidate = self.candidates[index].candidate;
                let Some(data) = font::read_candidate(&candidate) else {
                    self.candidates[index].state = CandidateState::Skipped;
                    return None;
                };
                let info = match font::inspect(&data) {
                    Ok(info) => info,
                    Err(_) => {
                        self.candidates[index].state = CandidateState::Skipped;
                        return None;
                    }
                };
                let slot_idx = self.slots.len();
                self.slots.push(FontSlot {
                    name: candidate.name.to_string(),
                    data: Cow::Owned(data),
                    info,
                    used: BTreeMap::new(),
                    face: SlotFace::Fallback {
                        file: candidate.file,
                        bold: candidate.bold,
                    },
                });
                self.candidates[index].state = CandidateState::Ready(slot_idx);
                Some(slot_idx)
            }
        }
    }

    fn resolve_candidates(
        &mut self,
        ch: char,
        bold: bool,
        japanese_only: bool,
    ) -> Option<Resolved> {
        let count = self.candidates.len();
        for preferred_match in [true, false] {
            for index in 0..count {
                let candidate = self.candidates[index].candidate;
                if japanese_only && !is_japanese_candidate(candidate.file) {
                    continue;
                }
                if (candidate.bold == bold) != preferred_match {
                    continue;
                }
                if let Some(slot) = self.ensure_candidate(index)
                    && let Some(resolved) = self.query_slot(slot, ch)
                {
                    return Some(resolved);
                }
            }
        }
        None
    }

    fn resolve_uncached(&mut self, ch: char, bold: bool) -> Resolved {
        let bundled = usize::from(bold);
        // The bundled families cover Hangul and Latin completely; kana and
        // Han characters are drawn by a system Japanese font when one is
        // installed. Kana falls back to the bundled face when it is not.
        if is_kana(ch) {
            if let Some(resolved) = self.resolve_candidates(ch, bold, true) {
                return resolved;
            }
            if let Some(resolved) = self.query_slot(bundled, ch) {
                return resolved;
            }
        } else if is_han(ch) {
            if let Some(resolved) = self.resolve_candidates(ch, bold, true) {
                return resolved;
            }
            if let Some(resolved) = self.query_slot(bundled, ch) {
                return resolved;
            }
            if let Some(resolved) = self.resolve_candidates(ch, bold, false) {
                return resolved;
            }
        } else {
            if let Some(resolved) = self.query_slot(bundled, ch) {
                return resolved;
            }
            if let Some(resolved) = self.resolve_candidates(ch, bold, false) {
                return resolved;
            }
        }
        Resolved {
            font: None,
            gid: 0,
            advance: MISSING_BOX_ADVANCE,
        }
    }
}

impl Glyphs for Registry {
    fn resolve(&mut self, ch: char, bold: bool) -> Resolved {
        if let Some(resolved) = self.cache.get(&(ch, bold)) {
            return *resolved;
        }
        let resolved = self.resolve_uncached(ch, bold);
        self.cache.insert((ch, bold), resolved);
        resolved
    }
}
