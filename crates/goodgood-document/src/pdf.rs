//! The PDF encoder.
//!
//! Writes PDF 1.7 directly: A4 pages laid out by [`crate::layout`], Type0
//! Identity-H fonts subset to the glyphs actually drawn, compressed streams
//! and a ToUnicode map for every font. The same document always gives the
//! same bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::font;
use crate::layout::{self, Op, Page};
use crate::resolve::{FontSlot, Registry};
use crate::text::instant;
use crate::{Document, Error, Notes};

const PAGE_WIDTH: f32 = layout::PAGE_WIDTH;
const PAGE_HEIGHT: f32 = layout::PAGE_HEIGHT;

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

fn rounded_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> String {
    let r = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        return format!("{} {} {} {} re", num(x), num(y), num(w), num(h));
    }
    let k = r * 0.552_284_8;
    let mut path = String::new();
    let _ = write!(
        path,
        "{} {} m {} {} l ",
        num(x + r),
        num(y + h),
        num(x + w - r),
        num(y + h)
    );
    let _ = write!(
        path,
        "{} {} {} {} {} {} c ",
        num(x + w - r + k),
        num(y + h),
        num(x + w),
        num(y + h - r + k),
        num(x + w),
        num(y + h - r)
    );
    let _ = write!(
        path,
        "{} {} l {} {} {} {} {} {} c ",
        num(x + w),
        num(y + r),
        num(x + w),
        num(y + r - k),
        num(x + w - r + k),
        num(y),
        num(x + w - r),
        num(y)
    );
    let _ = write!(
        path,
        "{} {} l {} {} {} {} {} {} c ",
        num(x + r),
        num(y),
        num(x + r - k),
        num(y),
        num(x),
        num(y + r - k),
        num(x),
        num(y + r)
    );
    let _ = write!(
        path,
        "{} {} l {} {} {} {} {} {} c h",
        num(x),
        num(y + h - r),
        num(x),
        num(y + h - r + k),
        num(x + r - k),
        num(y + h),
        num(x + r),
        num(y + h)
    );
    path
}

fn page_content(page: &Page, fonts: &[PreparedFont], images: &[(String, usize)]) -> Vec<u8> {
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
    let mut image_at = 0usize;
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
                radius,
            } => {
                if in_text {
                    out.push_str("ET\n");
                    in_text = false;
                }
                let pdf_y = PAGE_HEIGHT - (y + h);
                let path = rounded_path(*x, pdf_y, *w, *h, *radius);
                if let Some(color) = fill {
                    let _ = writeln!(out, "{} rg {} f", color_string(*color), path);
                }
                if let Some(color) = stroke {
                    let _ = writeln!(
                        out,
                        "{} RG {} w {} S",
                        color_string(*color),
                        format_number(*line_width, 2),
                        path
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
            Op::Image { x, y, w, h, .. } => {
                if in_text {
                    out.push_str("ET\n");
                    in_text = false;
                }
                if let Some((name, _)) = images.get(image_at) {
                    let pdf_y = PAGE_HEIGHT - (y + h);
                    let _ = writeln!(
                        out,
                        "q {} 0 0 {} {} {} cm /{name} Do Q",
                        num(*w),
                        num(*h),
                        num(*x),
                        num(pdf_y)
                    );
                }
                image_at += 1;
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

    let mut page_image_refs: Vec<Vec<(String, usize)>> = Vec::new();
    let mut next_image = 0usize;
    for page in &pages.pages {
        let mut refs = Vec::new();
        for op in &page.ops {
            if let Op::Image { png, .. } = op {
                let decoded = crate::picture::decode(png)
                    .ok_or_else(|| Error::Pdf("picture is not a PNG".into()))?;
                next_image += 1;
                let name = format!("Im{next_image}");
                let id = objects.len() + 1;
                objects.push(stream_object(
                    &format!(
                        "/Type /XObject /Subtype /Image /Width {} /Height {} \
                         /ColorSpace /DeviceRGB /BitsPerComponent 8",
                        decoded.width, decoded.height
                    ),
                    &decoded.rgb,
                ));
                refs.push((name, id));
            }
        }
        page_image_refs.push(refs);
    }

    let mut page_ids = Vec::new();
    for (page_index, page) in pages.pages.iter().enumerate() {
        let images = &page_image_refs[page_index];
        let content = page_content(page, &prepared, images);
        let content_id = objects.len() + 1;
        objects.push(stream_object("", &content));
        let page_id = objects.len() + 1;
        let mut resources = font_dict.clone();
        if !images.is_empty() {
            if !resources.is_empty() {
                resources.push(' ');
            }
            let entries: Vec<String> = images
                .iter()
                .map(|(name, id)| format!("/{name} {id} 0 R"))
                .collect();
            let _ = write!(resources, "/XObject << {} >>", entries.join(" "));
        }
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] \
                 /Resources << {resources} >> /Contents {} 0 R >>",
                num(PAGE_WIDTH),
                num(PAGE_HEIGHT),
                content_id
            )
            .into_bytes(),
        );
        page_ids.push(page_id);
    }

    let outline_part = if pages.outlines.is_empty() {
        String::new()
    } else {
        let root_id = objects.len() + 1;
        let first_item = root_id + 1;
        let last_item = root_id + pages.outlines.len();
        objects.push(
            format!(
                "<< /Type /Outlines /First {first_item} 0 R /Last {last_item} 0 R /Count {} >>",
                pages.outlines.len()
            )
            .into_bytes(),
        );
        for (index, outline) in pages.outlines.iter().enumerate() {
            let item_id = root_id + 1 + index;
            let page_index = outline.page.min(page_ids.len().saturating_sub(1));
            let page_id = page_ids[page_index];
            let mut body = format!(
                "<< /Title <{}> /Parent {root_id} 0 R",
                utf16_hex(&outline.title)
            );
            if index > 0 {
                let _ = write!(body, " /Prev {} 0 R", item_id - 1);
            }
            if index + 1 < pages.outlines.len() {
                let _ = write!(body, " /Next {} 0 R", item_id + 1);
            }
            let _ = write!(body, " /Dest [{page_id} 0 R /Fit] >>");
            objects.push(body.into_bytes());
        }
        format!(" /Outlines {root_id} 0 R")
    };
    objects[0] = format!(
        "<< /Type /Catalog /Pages 2 0 R /Lang {}{outline_part} >>",
        pdf_literal(&document.language)
    )
    .into_bytes();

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
