//! The A4 page list laid out for a printer.
//!
//! The pages come from the same layout pass as PDF, with the same wrapping,
//! font fallback and line positions, in points (1/72 inch) from the top left.
//! The operations carry characters and font identities rather than glyph
//! numbers, so an operating system's print path can draw them directly. The
//! bundled font bytes are obtained through [`crate::font::Family::load`].

use crate::Document;
use crate::font::Family;
use crate::layout::{self, Op as LayoutOp};
use crate::resolve::{Registry, SlotFace};

pub const PAGE_WIDTH: f32 = layout::PAGE_WIDTH;
pub const PAGE_HEIGHT: f32 = layout::PAGE_HEIGHT;

/// The full page list of a document, in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Pages {
    pub pages: Vec<Page>,
    /// Characters drawn as an empty box because no font had a glyph for them.
    pub missing_glyphs: usize,
}

impl Pages {
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }
}

/// One page, with drawing operations in reading order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub ops: Vec<Op>,
}

/// A drawing operation in page coordinates: points from the top left.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// A filled or stroked rectangle.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<[f32; 3]>,
        stroke: Option<[f32; 3]>,
        line_width: f32,
        /// Corner radius in points; zero draws square corners.
        radius: f32,
    },
    /// An empty box drawn for a character no font has.
    Missing {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// A picture as RGB bytes, top row first.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        width: u32,
        height: u32,
        rgb: Vec<u8>,
    },
    Text(Text),
}

/// A run of characters of one font at one baseline.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// Left edge of the run.
    pub x: f32,
    pub baseline: f32,
    /// Font size in points.
    pub size: f32,
    pub color: [f32; 3],
    pub font: FontFace,
    /// Every character with the position and advance the layout gave it.
    pub glyphs: Vec<Glyph>,
}

/// One character to draw, in points from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub ch: char,
    /// Left edge of the character, in points.
    pub x: f32,
    /// Advance to the next character, in points.
    pub advance: f32,
}

/// The font a run is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontFace {
    /// One of the bundled families, whose bytes come from
    /// [`crate::font::Family::load`].
    Bundled { family: Family, bold: bool },
    /// A system fallback font file from `%WINDIR%\Fonts`, named by its file
    /// name.
    Fallback { file: &'static str, bold: bool },
}

fn face(slot: SlotFace) -> FontFace {
    match slot {
        SlotFace::Bundled { family, bold } => FontFace::Bundled { family, bold },
        SlotFace::Fallback { file, bold } => FontFace::Fallback { file, bold },
    }
}

/// Lays out the document and returns the printer page list.
pub fn pages(document: &Document) -> Result<Pages, crate::Error> {
    let mut registry = Registry::new(document)?;
    let laid = layout::paginate(document, &mut registry);
    let mut missing_glyphs = 0;
    let mut pages = Vec::with_capacity(laid.pages.len());
    for page in laid.pages {
        let mut ops = Vec::with_capacity(page.ops.len());
        for op in page.ops {
            match op {
                LayoutOp::Rect {
                    x,
                    y,
                    w,
                    h,
                    fill,
                    stroke,
                    line_width,
                    radius,
                } => ops.push(Op::Rect {
                    x,
                    y,
                    w,
                    h,
                    fill,
                    stroke,
                    line_width,
                    radius,
                }),
                LayoutOp::Missing { x, y, w, h } => {
                    missing_glyphs += 1;
                    ops.push(Op::Missing { x, y, w, h });
                }
                LayoutOp::Image { x, y, w, h, png } => {
                    if let Some(decoded) = crate::picture::decode(&png) {
                        ops.push(Op::Image {
                            x,
                            y,
                            w,
                            h,
                            width: decoded.width,
                            height: decoded.height,
                            rgb: decoded.rgb,
                        });
                    }
                }
                LayoutOp::Text(text) => {
                    let slot = registry
                        .slots
                        .get(text.font)
                        .ok_or_else(|| crate::Error::Font("missing font slot".into()))?;
                    let font = face(slot.face);
                    let mut x = text.x;
                    let mut glyphs = Vec::with_capacity(text.chars.len());
                    for (ch, advance) in text.chars.iter().zip(text.advances.iter()) {
                        glyphs.push(Glyph {
                            ch: *ch,
                            x,
                            advance: *advance,
                        });
                        x += *advance;
                    }
                    ops.push(Op::Text(Text {
                        x: text.x,
                        baseline: text.baseline,
                        size: text.size,
                        color: text.color,
                        font,
                        glyphs,
                    }));
                }
            }
        }
        pages.push(Page { ops });
    }
    Ok(Pages {
        pages,
        missing_glyphs,
    })
}
