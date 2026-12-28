//! The PDF encoder.
//!
//! Writes PDF 1.7 directly: A4 pages laid out by [`crate::layout`], Type0
//! Identity-H fonts subset to the glyphs actually drawn, compressed streams
//! and a ToUnicode map for every font. The same document always gives the
//! same bytes.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::font::{self, CANDIDATES, FontInfo};
use crate::layout::{self, Glyphs, Op, Page, Resolved};
use crate::text::instant;
use crate::{Document, Error, Notes};

const PAGE_WIDTH: f32 = layout::PAGE_WIDTH;
const PAGE_HEIGHT: f32 = layout::PAGE_HEIGHT;
const MISSING_BOX_ADVANCE: f32 = 0.6;

fn is_kana(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F
    )
}

struct FontSlot {
    name: String,
    data: Cow<'static, [u8]>,
    info: FontInfo,
    /// Original glyph number to the character that asked for it and its
    /// advance in em fractions.
    used: BTreeMap<u16, (char, f32)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CandidateState {
    Untried,
    Skipped,
    Ready(usize),
}

struct CandidateEntry {
    candidate: font::Candidate,
    state: CandidateState,
}

struct Registry {
    slots: Vec<FontSlot>,
    candidates: Vec<CandidateEntry>,
    cache: BTreeMap<(char, bool), Resolved>,
}

impl Registry {
    fn new(document: &Document) -> Result<Self, Error> {
        let faces = document.font.family().load()?;
        let regular_info = font::inspect(faces.face(false)).map_err(Error::Font)?;
        let bold_info = font::inspect(faces.face(true)).map_err(Error::Font)?;
        let slots = vec![
            FontSlot {
                name: faces.name.to_string(),
                data: Cow::Borrowed(faces.face(false)),
                info: regular_info,
                used: BTreeMap::new(),
            },
            FontSlot {
                name: format!("{}-Bold", faces.name),
                data: Cow::Borrowed(faces.face(true)),
                info: bold_info,
                used: BTreeMap::new(),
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
                });
                self.candidates[index].state = CandidateState::Ready(slot_idx);
                Some(slot_idx)
            }
        }
    }

    fn resolve_candidates(&mut self, ch: char, bold: bool) -> Option<Resolved> {
        let count = self.candidates.len();
        for preferred_match in [true, false] {
            for index in 0..count {
                let candidate_bold = self.candidates[index].candidate.bold;
                if (candidate_bold == bold) != preferred_match {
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
        // The bundled families cover Hangul and Latin completely; kana is
        // drawn by the system Japanese font when one is installed, and falls
        // back to the bundled face when it is not.
        if is_kana(ch) {
            if let Some(resolved) = self.resolve_candidates(ch, bold) {
                return resolved;
            }
            if let Some(resolved) = self.query_slot(bundled, ch) {
                return resolved;
            }
        } else {
            if let Some(resolved) = self.query_slot(bundled, ch) {
                return resolved;
            }
            if let Some(resolved) = self.resolve_candidates(ch, bold) {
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

struct PreparedFont {
    slot: usize,
    resource: String,
    base_font: String,
    subset: Vec<u8>,
    widths: String,
    to_unicode: String,
    mapping: BTreeMap<u16, u16>,
    bbox: [f32; 4],
    ascent: f32,
    descent: f32,
}

fn subset_tag(ordinal: usize) -> String {
    let mut value = ordinal;
    let mut tag = String::with_capacity(6);
    for _ in 0..6 {
        tag.push((b'A' + (value % 26) as u8) as char);
        value /= 26;
    }
    tag
}

fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn format_number(value: f32, digits: usize) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let mut text = format!("{value:.digits$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        text = "0".into();
    }
    text
}

fn num(value: f32) -> String {
    format_number(value, 2)
}

fn color_string(color: [f32; 3]) -> String {
    format!(
        "{} {} {}",
        format_number(color[0], 4),
        format_number(color[1], 4),
        format_number(color[2], 4)
    )
}

fn utf16_hex(text: &str) -> String {
    let mut units = vec![0xFEFFu16];
    units.extend(text.encode_utf16());
    let mut out = String::with_capacity(units.len() * 4);
    for unit in units {
        let _ = write!(out, "{unit:04X}");
    }
    out
}

fn pdf_literal(text: &str) -> String {
    let mut out = String::from("(");
    for byte in text.bytes() {
        match byte {
            b'(' => out.push_str("\\("),
            b')' => out.push_str("\\)"),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7E => out.push(byte as char),
            _ => {
                let _ = write!(out, "\\{byte:03o}");
            }
        }
    }
    out.push(')');
    out
}

fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
    std::io::Write::write_all(&mut encoder, raw).expect("zlib encoder");
    encoder.finish().expect("finish zlib stream")
}

fn stream_object(extra: &str, raw: &[u8]) -> Vec<u8> {
    let compressed = zlib(raw);
    let mut out = format!(
        "<< {extra} /Length {} /Filter /FlateDecode >>\nstream\n",
        compressed.len()
    )
    .into_bytes();
    out.extend_from_slice(&compressed);
    out.extend_from_slice(b"\nendstream");
    out
}

fn build_font(slot_idx: usize, slot: &FontSlot, ordinal: usize) -> Result<PreparedFont, Error> {
    let mut all: BTreeSet<u16> = BTreeSet::new();
    all.insert(0);
    for gid in slot.used.keys() {
        all.insert(*gid);
    }
    let mut pending: Vec<u16> = all.iter().copied().collect();
    while let Some(gid) = pending.pop() {
        for component in font::components(slot.data.as_ref(), &slot.info, gid) {
            if component < slot.info.glyph_count && all.insert(component) {
                pending.push(component);
            }
        }
    }
    let mut remapper = subsetter::GlyphRemapper::new();
    remapper.remap(0);
    for gid in &all {
        if *gid != 0 {
            remapper.remap(*gid);
        }
    }
    let subset = subsetter::subset(slot.data.as_ref(), 0, &remapper)
        .map_err(|error| Error::Pdf(format!("subset {}: {error}", slot.name)))?;
    let mut mapping = BTreeMap::new();
    for gid in &all {
        if let Some(new) = remapper.get(*gid) {
            mapping.insert(*gid, new);
        }
    }
    let mut entries: Vec<(u16, char, f32)> = slot
        .used
        .iter()
        .map(|(old, (ch, advance))| (mapping.get(old).copied().unwrap_or(0), *ch, *advance))
        .collect();
    entries.sort_by_key(|(new, _, _)| *new);

    let mut widths = String::from("[");
    let mut pairs: Vec<String> = Vec::new();
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for (new, ch, advance) in entries {
        if new == 0 {
            continue;
        }
        widths.push_str(&format!(
            "{} [{}] ",
            new,
            format_number(advance * 1000.0, 3)
        ));
        let mut units = [0u16; 2];
        let hex: String = ch
            .encode_utf16(&mut units)
            .iter()
            .map(|unit| format!("{unit:04X}"))
            .collect();
        pairs.push(format!("<{new:04X}> <{hex}>"));
        if pairs.len() == 100 {
            let _ = writeln!(cmap, "100 beginbfchar\n{}\nendbfchar", pairs.join("\n"));
            pairs.clear();
        }
    }
    if !pairs.is_empty() {
        let _ = writeln!(
            cmap,
            "{} beginbfchar\n{}\nendbfchar",
            pairs.len(),
            pairs.join("\n")
        );
    }
    widths.push(']');
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");

    let prefix = subset_tag(ordinal);
    let base_font = format!("{prefix}+{}", sanitize_name(&slot.name));
    let scale = 1000.0 / slot.info.units_per_em;
    Ok(PreparedFont {
        slot: slot_idx,
        resource: format!("F{}", ordinal + 1),
        base_font,
        subset,
        widths,
        to_unicode: cmap,
        mapping,
        bbox: [
            slot.info.bbox[0] * scale,
            slot.info.bbox[1] * scale,
            slot.info.bbox[2] * scale,
            slot.info.bbox[3] * scale,
        ],
        ascent: slot.info.ascent * scale,
        descent: slot.info.descent * scale,
    })
}

fn page_content(page: &Page, fonts: &[PreparedFont]) -> Vec<u8> {
    let resources: BTreeMap<usize, &str> = fonts
        .iter()
        .map(|font| (font.slot, font.resource.as_str()))
        .collect();
    let maps: BTreeMap<usize, &BTreeMap<u16, u16>> = fonts
        .iter()
        .map(|font| (font.slot, &font.mapping))
        .collect();
    let mut out = String::new();
    let mut in_text = false;
    for op in &page.ops {
        match op {
            Op::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
                line_width,
            } => {
                if in_text {
                    out.push_str("ET\n");
                    in_text = false;
                }
                let pdf_y = PAGE_HEIGHT - (y + h);
                if let Some(color) = fill {
                    let _ = writeln!(
                        out,
                        "{} rg {} {} {} {} re f",
                        color_string(*color),
                        num(*x),
                        num(pdf_y),
                        num(*w),
                        num(*h)
                    );
                }
                if let Some(color) = stroke {
                    let _ = writeln!(
                        out,
                        "{} RG {} w {} {} {} {} re S",
                        color_string(*color),
                        format_number(*line_width, 2),
                        num(*x),
                        num(pdf_y),
                        num(*w),
                        num(*h)
                    );
                }
            }
            Op::Missing { x, y, w, h } => {
                if in_text {
                    out.push_str("ET\n");
                    in_text = false;
                }
                let pdf_y = PAGE_HEIGHT - (y + h);
                let _ = writeln!(
                    out,
                    "0 0 0 RG 0.6 w {} {} {} {} re S",
                    num(*x),
                    num(pdf_y),
                    num(*w),
                    num(*h)
                );
            }
            Op::Text(text) => {
                let (Some(resource), Some(map)) = (resources.get(&text.font), maps.get(&text.font))
                else {
                    continue;
                };
                let mut hex = String::with_capacity(text.glyphs.len() * 4);
                for old in &text.glyphs {
                    let new = map.get(old).copied().unwrap_or(0);
                    let _ = write!(hex, "{new:04X}");
                }
                if !in_text {
                    out.push_str("BT\n");
                    in_text = true;
                }
                let _ = writeln!(
                    out,
                    "{} rg /{} {} Tf 1 0 0 1 {} {} Tm <{}> Tj",
                    color_string(text.color),
                    resource,
                    format_number(text.size, 2),
                    num(text.x),
                    num(PAGE_HEIGHT - text.baseline),
                    hex
                );
            }
        }
    }
    if in_text {
        out.push_str("ET\n");
    }
    out.into_bytes()
}

fn finish(objects: &[Vec<u8>], root: usize, info: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    fn put(out: &mut Vec<u8>, args: std::fmt::Arguments<'_>) {
        std::io::Write::write_fmt(out, args).expect("write pdf");
    }
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        put(&mut out, format_args!("{} 0 obj\n", index + 1));
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let count = objects.len() + 1;
    put(
        &mut out,
        format_args!("xref\n0 {count}\n0000000000 65535 f \n"),
    );
    for offset in &offsets {
        put(&mut out, format_args!("{offset:010} 00000 n \n"));
    }
    put(
        &mut out,
        format_args!(
            "trailer\n<< /Size {count} /Root {root} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF"
        ),
    );
    out
}

pub fn encode(document: &Document) -> Result<(Vec<u8>, Notes), Error> {
    let at = instant(&document.checked_at)
        .ok_or_else(|| Error::Pdf(format!("checked_at: {}", document.checked_at)))?;
    let mut registry = Registry::new(document)?;
    let pages = layout::paginate(document, &mut registry);
    let missing_glyphs = pages
        .pages
        .iter()
        .flat_map(|page| page.ops.iter())
        .filter(|op| matches!(op, Op::Missing { .. }))
        .count();

    let mut prepared = Vec::new();
    for (slot_idx, slot) in registry.slots.iter().enumerate() {
        if slot.used.is_empty() {
            continue;
        }
        let ordinal = prepared.len();
        prepared.push(build_font(slot_idx, slot, ordinal)?);
    }

    let mut objects: Vec<Vec<u8>> = Vec::new();
    objects.push(
        format!(
            "<< /Type /Catalog /Pages 2 0 R /Lang {} >>",
            pdf_literal(&document.language)
        )
        .into_bytes(),
    );
    objects.push(Vec::new());

    let mut font_ids = Vec::new();
    for _ in &prepared {
        let base = objects.len() + 1;
        for _ in 0..5 {
            objects.push(Vec::new());
        }
        font_ids.push((base, base + 1, base + 2, base + 3, base + 4));
    }
    for (index, font) in prepared.iter().enumerate() {
        let (type0, cid, descriptor, file, to_unicode) = font_ids[index];
        objects[type0 - 1] = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{} /Encoding /Identity-H \
             /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
            font.base_font, cid, to_unicode
        )
        .into_bytes();
        objects[cid - 1] = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{} \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {} 0 R /DW 1000 /W {} /CIDToGIDMap /Identity >>",
            font.base_font, descriptor, font.widths
        )
        .into_bytes();
        objects[descriptor - 1] = format!(
            "<< /Type /FontDescriptor /FontName /{} /Flags 4 \
             /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} \
             /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>",
            font.base_font,
            num(font.bbox[0]),
            num(font.bbox[1]),
            num(font.bbox[2]),
            num(font.bbox[3]),
            num(font.ascent),
            num(font.descent),
            file
        )
        .into_bytes();
        objects[file - 1] = stream_object(&format!("/Length1 {}", font.subset.len()), &font.subset);
        objects[to_unicode - 1] = stream_object("", font.to_unicode.as_bytes());
    }

    let font_dict = if prepared.is_empty() {
        String::new()
    } else {
        let entries: Vec<String> = prepared
            .iter()
            .zip(font_ids.iter())
            .map(|(font, (type0, _, _, _, _))| format!("/{} {} 0 R", font.resource, type0))
            .collect();
        format!("/Font << {} >>", entries.join(" "))
    };

    let mut page_ids = Vec::new();
    for page in &pages.pages {
        let content = page_content(page, &prepared);
        let content_id = objects.len() + 1;
        objects.push(stream_object("", &content));
        let page_id = objects.len() + 1;
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] \
                 /Resources << {} >> /Contents {} 0 R >>",
                num(PAGE_WIDTH),
                num(PAGE_HEIGHT),
                font_dict,
                content_id
            )
            .into_bytes(),
        );
        page_ids.push(page_id);
    }

    let info_id = objects.len() + 1;
    let creation = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    );
    objects.push(
        format!(
            "<< /Title <{}> /CreationDate ({}) /Producer (GoodGood) >>",
            utf16_hex(&document.title),
            creation
        )
        .into_bytes(),
    );

    let kids: Vec<String> = page_ids.iter().map(|id| format!("{id} 0 R")).collect();
    objects[1] = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        page_ids.len()
    )
    .into_bytes();

    Ok((finish(&objects, 1, info_id), Notes { missing_glyphs }))
}
