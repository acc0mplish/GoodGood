//! Page layout: wraps text, measures table rows and splits content into A4
//! pages. The layout is independent of the PDF writer and is driven by glyph
//! widths resolved through [`Glyphs`], so the same calculations serve the PDF
//! encoder and a printer.
//!
//! The visual tokens follow the HTML report stylesheet: the same text colour,
//! heading sizes and underline, two-column definition grids, table borders and
//! header shading, notices, item cards and blank ruled lines.

use crate::text::Text;
use crate::{
    Accent, Align, Block, Cell, Document, Field, ParagraphKind, Record, RecordItem, Sheet, Table,
};

pub(crate) const PAGE_WIDTH: f32 = 595.28;
pub(crate) const PAGE_HEIGHT: f32 = 841.84;

// HTML print pages use 14 mm margins.
const MARGIN: f32 = 14.0 * 72.0 / 25.4;
const MARGIN_LEFT: f32 = MARGIN;
const MARGIN_RIGHT: f32 = MARGIN;
const TEXT_WIDTH: f32 = PAGE_WIDTH - MARGIN_LEFT - MARGIN_RIGHT;
const MARGIN_TOP: f32 = MARGIN;
const MARGIN_BOTTOM: f32 = MARGIN;
const CONTENT_BOTTOM: f32 = PAGE_HEIGHT - MARGIN_BOTTOM;
const FOOTER_BASELINE: f32 = PAGE_HEIGHT - 28.0;
const HEADER_TOP: f32 = 18.0;

// Sizes are HTML pixels converted to points at 0.75 pt per pixel.
const BODY_SIZE: f32 = 10.5; // 14px
const LINE_HEIGHT: f32 = 15.75; // 1.5 line height
const H1_SIZE: f32 = 16.5; // 22px
const H1_LEADING: f32 = 24.75;
const H2_SIZE: f32 = 13.5; // 18px
const H2_LEADING: f32 = 20.25;
const H3_SIZE: f32 = 11.25; // 15px
const H3_LEADING: f32 = 16.875;
const H2_MARGIN_TOP: f32 = 21.0; // 28px
const H2_PADDING_BOTTOM: f32 = 3.0; // 4px
const H2_BORDER: f32 = 1.5; // 2px
const H3_MARGIN_BOTTOM: f32 = 4.5; // 6px
const BULLET_INDENT: f32 = 13.5; // 18px

const FIELD_GAP: f32 = 9.0; // 12px
const ROW_GAP: f32 = 1.5; // 2px

const CELL_SIZE: f32 = 10.5;
const CELL_LINE_HEIGHT: f32 = 15.75;
const CELL_PAD_X: f32 = 6.0; // 8px
const CELL_PAD_Y: f32 = 3.0; // 4px
const CELL_BORDER: f32 = 0.75; // 1px
const COLUMN_MIN_WIDTH: f32 = 24.0;

const NOTICE_BAR: f32 = 3.0; // 4px
const NOTICE_PAD_X: f32 = 9.0; // 12px
const NOTICE_PAD_Y: f32 = 4.5; // 6px
const NOTICE_MARGIN_Y: f32 = 6.0; // 8px

const CARD_BORDER: f32 = 0.75; // 1px
const CARD_ACCENT_WIDTH: f32 = 4.5; // 6px
const CARD_PADDING_X: f32 = 9.0; // 12px
const CARD_PADDING_Y: f32 = 7.5; // 10px
const CARD_RADIUS: f32 = 3.0; // 4px
const CARD_MARGIN_Y: f32 = 7.5; // 10px
const CARD_TITLE_GAP: f32 = 4.5; // 6px
const CARD_VERTICAL_CHROME: f32 = 2.0 * (CARD_BORDER + CARD_PADDING_Y);

const BLANK_MIN_HEIGHT: f32 = 2.4 * BODY_SIZE;
const BLANK_LINE_HEIGHT: f32 = 0.75; // 1px
/// The tallest a picture is drawn on a page, in points.
const MAX_PICTURE_HEIGHT: f32 = 300.0;
const PICTURE_CAPTION_GAP: f32 = 3.0;

const HEADER_SIZE: f32 = 8.5;
const HEADER_LEADING: f32 = 11.0;
const FOOTER_SIZE: f32 = 9.0;
const FOOTER_LEADING: f32 = 11.0;

const fn rgb(r: u8, g: u8, b: u8) -> [f32; 3] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}

const COLOR_TEXT: [f32; 3] = rgb(0x1b, 0x1f, 0x24);
const COLOR_MUTED: [f32; 3] = rgb(0x57, 0x60, 0x6a);
const COLOR_NOTICE_BG: [f32; 3] = rgb(0xff, 0xf8, 0xe5);
const COLOR_NOTICE_BAR: [f32; 3] = rgb(0x9a, 0x67, 0x00);
const COLOR_TABLE_HEADER: [f32; 3] = rgb(0xf1, 0xf3, 0xf6);
const COLOR_TABLE_BORDER: [f32; 3] = rgb(0xc9, 0xce, 0xd6);
const COLOR_BLANK_LINE: [f32; 3] = rgb(0x8c, 0x95, 0x9f);
const COLOR_ACCENT_GOOD: [f32; 3] = rgb(0x1a, 0x7f, 0x37);
const COLOR_ACCENT_VULNERABLE: [f32; 3] = rgb(0xb4, 0x23, 0x18);
const COLOR_ACCENT_MANUAL: [f32; 3] = rgb(0x9a, 0x67, 0x00);
const COLOR_ACCENT_NOT_APPLICABLE: [f32; 3] = rgb(0x8c, 0x95, 0x9f);
const COLOR_ACCENT_UNREADABLE: [f32; 3] = rgb(0x57, 0x60, 0x6a);

fn accent_color(accent: Option<Accent>) -> [f32; 3] {
    match accent {
        Some(Accent::Good) => COLOR_ACCENT_GOOD,
        Some(Accent::Vulnerable) => COLOR_ACCENT_VULNERABLE,
        Some(Accent::Manual) => COLOR_ACCENT_MANUAL,
        Some(Accent::NotApplicable) => COLOR_ACCENT_NOT_APPLICABLE,
        Some(Accent::Unreadable) => COLOR_ACCENT_UNREADABLE,
        None => COLOR_TABLE_BORDER,
    }
}

/// What a character resolves to in the font registry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Resolved {
    /// The slot of the font that has the glyph, or `None` for an empty box.
    pub font: Option<usize>,
    pub gid: u16,
    /// Advance in font-size em fractions.
    pub advance: f32,
}

/// Finds the font and glyph for a character.
pub(crate) trait Glyphs {
    fn resolve(&mut self, ch: char, bold: bool) -> Resolved;
}

/// A decorated rectangle, in coordinates with the origin at the top left.
#[derive(Clone, Debug)]
pub(crate) enum Op {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<[f32; 3]>,
        stroke: Option<[f32; 3]>,
        line_width: f32,
        radius: f32,
    },
    /// An empty box drawn for a character no font has.
    Missing {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// A PNG picture at a rectangle in points from the top left.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        png: Vec<u8>,
    },
    Text(TextOp),
}

/// A run of glyphs of one font at one baseline.
#[derive(Clone, Debug)]
pub(crate) struct TextOp {
    pub x: f32,
    pub baseline: f32,
    pub size: f32,
    pub font: usize,
    pub glyphs: Vec<u16>,
    /// The character of each glyph, so a printer can draw the text again.
    pub chars: Vec<char>,
    /// The advance of each glyph in points, as the layout measured it.
    pub advances: Vec<f32>,
    pub color: [f32; 3],
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    pub ops: Vec<Op>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Pages {
    pub pages: Vec<Page>,
    /// Where each sheet starts, in page order.
    pub outlines: Vec<Outline>,
}

/// A sheet's bookmark: its name and the page it starts on.
#[derive(Clone, Debug)]
pub(crate) struct Outline {
    pub title: String,
    pub page: usize,
}

#[derive(Clone, Debug, Default)]
struct Wrapped {
    items: Vec<Placed>,
    width: f32,
}

#[derive(Clone, Copy, Debug)]
struct Placed {
    ch: char,
    font: Option<usize>,
    gid: u16,
    advance: f32,
}

struct Styled {
    ch: char,
    bold: bool,
}

fn is_closing_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '.' | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | ')'
            | ']'
            | '}'
            | '%'
            | '。'
            | '、'
            | '，'
            | '．'
            | '；'
            | '：'
            | '！'
            | '？'
            | '）'
            | '］'
            | '｝'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〕'
            | '”'
            | '’'
    )
}

fn baseline_offset(leading: f32, size: f32) -> f32 {
    (leading + size * 0.7) / 2.0
}

fn wrap_chars(
    glyphs: &mut dyn Glyphs,
    chars: &[Styled],
    max_width: f32,
    size: f32,
) -> Vec<Wrapped> {
    let mut lines = Vec::new();
    let mut current = Wrapped::default();
    for styled in chars {
        let resolved = glyphs.resolve(styled.ch, styled.bold);
        let advance = resolved.advance.max(0.0) * size;
        let has_break_point = current
            .items
            .iter()
            .any(|item| !is_closing_punctuation(item.ch));
        if !current.items.is_empty()
            && current.width + advance > max_width
            && max_width > 0.0
            && (!is_closing_punctuation(styled.ch) || current.width > max_width || !has_break_point)
        {
            lines.push(std::mem::take(&mut current));
        }
        current.items.push(Placed {
            ch: styled.ch,
            font: resolved.font,
            gid: resolved.gid,
            advance,
        });
        current.width += advance;
    }
    if !current.items.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn plain_chars(text: &str, bold: bool) -> Vec<Styled> {
    text.chars().map(|ch| Styled { ch, bold }).collect()
}

fn text_lines(text: &Text, force_bold: bool) -> Vec<Vec<Styled>> {
    text.lines()
        .into_iter()
        .map(|line| {
            let mut chars = Vec::new();
            for (part, bold) in line.0 {
                for ch in part.chars() {
                    chars.push(Styled {
                        ch,
                        bold: force_bold || bold,
                    });
                }
            }
            chars
        })
        .collect()
}

fn wrap_text(
    glyphs: &mut dyn Glyphs,
    text: &Text,
    max_width: f32,
    size: f32,
    force_bold: bool,
) -> Vec<Wrapped> {
    let mut out = Vec::new();
    for chars in text_lines(text, force_bold) {
        out.extend(wrap_chars(glyphs, &chars, max_width, size));
    }
    if out.is_empty() {
        out.push(Wrapped::default());
    }
    out
}

fn wrap_plain(
    glyphs: &mut dyn Glyphs,
    text: &str,
    max_width: f32,
    size: f32,
    bold: bool,
) -> Vec<Wrapped> {
    wrap_chars(glyphs, &plain_chars(text, bold), max_width, size)
}

fn measure_line(glyphs: &mut dyn Glyphs, chars: &[Styled], size: f32) -> f32 {
    chars
        .iter()
        .map(|styled| glyphs.resolve(styled.ch, styled.bold).advance.max(0.0) * size)
        .sum()
}

fn measure_text(glyphs: &mut dyn Glyphs, text: &Text, size: f32, force_bold: bool) -> f32 {
    text_lines(text, force_bold)
        .iter()
        .map(|chars| measure_line(glyphs, chars, size))
        .fold(0.0, f32::max)
}

fn measure_plain(glyphs: &mut dyn Glyphs, text: &str, size: f32, bold: bool) -> f32 {
    text.split('\n')
        .map(|line| measure_line(glyphs, &plain_chars(line, bold), size))
        .fold(0.0, f32::max)
}

#[derive(Clone, Copy)]
struct LineStyle {
    size: f32,
    leading: f32,
    align: Align,
    color: [f32; 3],
}

impl LineStyle {
    fn new(size: f32, leading: f32) -> Self {
        Self {
            size,
            leading,
            align: Align::Start,
            color: COLOR_TEXT,
        }
    }

    fn aligned(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    fn muted(mut self) -> Self {
        self.color = COLOR_MUTED;
        self
    }
}

fn emit_line(
    ops: &mut Vec<Op>,
    line: &Wrapped,
    x: f32,
    slot_width: f32,
    top: f32,
    style: LineStyle,
) {
    let LineStyle {
        size,
        leading,
        align,
        color,
    } = style;
    let offset = match align {
        Align::Start => 0.0,
        Align::Center => (slot_width - line.width).max(0.0) / 2.0,
        Align::End => (slot_width - line.width).max(0.0),
    };
    let baseline = top + baseline_offset(leading, size);
    let mut pen = x + offset;
    let mut index = 0;
    while index < line.items.len() {
        let item = line.items[index];
        match item.font {
            Some(font) => {
                let start = pen;
                let mut glyphs = Vec::new();
                let mut chars = Vec::new();
                let mut advances = Vec::new();
                while index < line.items.len() {
                    let next = line.items[index];
                    if next.font != Some(font) {
                        break;
                    }
                    glyphs.push(next.gid);
                    chars.push(next.ch);
                    advances.push(next.advance);
                    pen += next.advance;
                    index += 1;
                }
                ops.push(Op::Text(TextOp {
                    x: start,
                    baseline,
                    size,
                    font,
                    glyphs,
                    chars,
                    advances,
                    color,
                }));
            }
            None => {
                ops.push(Op::Missing {
                    x: pen,
                    y: baseline - size * 0.75,
                    w: item.advance.max(1.0),
                    h: size * 0.8,
                });
                pen += item.advance;
                index += 1;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_rect(
    ops: &mut Vec<Op>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: Option<[f32; 3]>,
    stroke: Option<[f32; 3]>,
    line_width: f32,
    radius: f32,
) {
    ops.push(Op::Rect {
        x,
        y,
        w,
        h,
        fill,
        stroke,
        line_width,
        radius,
    });
}

fn fill_rect(ops: &mut Vec<Op>, x: f32, y: f32, w: f32, h: f32, color: [f32; 3]) {
    push_rect(ops, x, y, w, h, Some(color), None, 0.0, 0.0);
}

fn fill_round_rect(
    ops: &mut Vec<Op>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 3],
    radius: f32,
) {
    push_rect(ops, x, y, w, h, Some(color), None, 0.0, radius);
}

fn stroke_rect(
    ops: &mut Vec<Op>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 3],
    line_width: f32,
) {
    push_rect(ops, x, y, w, h, None, Some(color), line_width, 0.0);
}

#[allow(clippy::too_many_arguments)]
fn stroke_round_rect(
    ops: &mut Vec<Op>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 3],
    line_width: f32,
    radius: f32,
) {
    push_rect(ops, x, y, w, h, None, Some(color), line_width, radius);
}

struct RowLayout {
    cells: Vec<CellLayout>,
    max_lines: usize,
}

struct CellLayout {
    lines: Vec<Wrapped>,
    align: Align,
}

#[derive(Clone)]
struct DlValue {
    line: Wrapped,
    indent: bool,
    bullet: bool,
}

struct DlSlot {
    label: Vec<Wrapped>,
    value: Option<DlValue>,
    height: f32,
    blank: bool,
    picture: Option<PictureSlot>,
    gap_before: f32,
}

struct PictureSlot {
    png: Vec<u8>,
    w: f32,
    h: f32,
    caption: Vec<Wrapped>,
}

struct Flow<'a> {
    glyphs: &'a mut dyn Glyphs,
    pages: Vec<Page>,
    y: f32,
    /// A card's bottom margin is already in `y`; the next card must not add
    /// another top margin on top of it.
    after_card: bool,
}

impl<'a> Flow<'a> {
    fn new(glyphs: &'a mut dyn Glyphs) -> Self {
        Self {
            glyphs,
            pages: vec![Page::default()],
            y: MARGIN_TOP,
            after_card: false,
        }
    }

    fn page_has_content(&self) -> bool {
        self.pages.last().is_some_and(|page| !page.ops.is_empty())
    }

    fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.y = MARGIN_TOP;
        self.after_card = false;
    }

    fn ensure(&mut self, height: f32) {
        if self.y + height > CONTENT_BOTTOM && self.page_has_content() {
            self.new_page();
        }
    }

    fn ops(&mut self) -> &mut Vec<Op> {
        &mut self.pages.last_mut().expect("always a page").ops
    }

    fn emit_flow_line(
        &mut self,
        line: &Wrapped,
        x: f32,
        slot_width: f32,
        size: f32,
        leading: f32,
        align: Align,
    ) {
        self.ensure(leading);
        let top = self.y;
        emit_line(
            self.ops(),
            line,
            x,
            slot_width,
            top,
            LineStyle::new(size, leading).aligned(align),
        );
        self.y = top + leading;
    }

    fn sheet(&mut self, sheet: &Sheet) {
        for block in &sheet.blocks {
            match block {
                Block::Heading(level, text) => self.heading(*level, text),
                Block::Fields(fields) => self.fields(fields),
                Block::Paragraph(paragraph) => {
                    self.paragraph(&paragraph.text, paragraph.kind);
                }
                Block::List(items) => self.list(items),
                Block::Table(table) => self.table(table),
                Block::Records(records) => {
                    for record in &records.items {
                        self.record(record);
                    }
                }
                Block::PageBreak => {
                    if self.page_has_content() {
                        self.new_page();
                    }
                    self.after_card = false;
                }
            }
        }
    }

    fn heading(&mut self, level: u8, text: &Text) {
        self.after_card = false;
        if level <= 1 {
            let lines = wrap_text(self.glyphs, text, TEXT_WIDTH, H1_SIZE, true);
            if self.page_has_content() {
                self.y += 6.0;
            }
            for line in &lines {
                self.emit_flow_line(
                    line,
                    MARGIN_LEFT,
                    TEXT_WIDTH,
                    H1_SIZE,
                    H1_LEADING,
                    Align::Start,
                );
            }
            self.y += 6.0;
        } else if level <= 2 {
            let lines = wrap_text(self.glyphs, text, TEXT_WIDTH, H2_SIZE, true);
            let total = lines.len() as f32 * H2_LEADING + H2_PADDING_BOTTOM + H2_BORDER;
            if self.page_has_content() {
                let top_margin = H2_MARGIN_TOP;
                if self.y + top_margin + total > CONTENT_BOTTOM {
                    self.new_page();
                } else {
                    self.y += top_margin;
                }
            }
            self.ensure(total);
            for line in &lines {
                let top = self.y;
                emit_line(
                    self.ops(),
                    line,
                    MARGIN_LEFT,
                    TEXT_WIDTH,
                    top,
                    LineStyle::new(H2_SIZE, H2_LEADING),
                );
                self.y = top + H2_LEADING;
            }
            self.y += H2_PADDING_BOTTOM;
            let underline_top = self.y;
            fill_rect(
                self.ops(),
                MARGIN_LEFT,
                underline_top,
                TEXT_WIDTH,
                H2_BORDER,
                COLOR_TEXT,
            );
            self.y += H2_BORDER + 6.0;
        } else {
            let lines = wrap_text(self.glyphs, text, TEXT_WIDTH, H3_SIZE, true);
            for line in &lines {
                self.emit_flow_line(
                    line,
                    MARGIN_LEFT,
                    TEXT_WIDTH,
                    H3_SIZE,
                    H3_LEADING,
                    Align::Start,
                );
            }
            self.y += H3_MARGIN_BOTTOM;
        }
    }

    fn paragraph(&mut self, text: &Text, kind: ParagraphKind) {
        self.after_card = false;
        match kind {
            ParagraphKind::Text => {
                let lines = wrap_text(self.glyphs, text, TEXT_WIDTH, BODY_SIZE, false);
                for line in &lines {
                    self.emit_flow_line(
                        line,
                        MARGIN_LEFT,
                        TEXT_WIDTH,
                        BODY_SIZE,
                        LINE_HEIGHT,
                        Align::Start,
                    );
                }
            }
            ParagraphKind::Notice => self.notice(text),
        }
    }

    fn notice(&mut self, text: &Text) {
        if self.page_has_content() {
            self.y += NOTICE_MARGIN_Y;
        }
        let inner_x = MARGIN_LEFT + NOTICE_BAR + NOTICE_PAD_X;
        let inner_width = TEXT_WIDTH - NOTICE_BAR - 2.0 * NOTICE_PAD_X;
        let lines = wrap_text(self.glyphs, text, inner_width, BODY_SIZE, false);
        let mut index = 0;
        while index < lines.len() {
            let chunk_pad = 2.0 * NOTICE_PAD_Y;
            if self.y + chunk_pad + LINE_HEIGHT > CONTENT_BOTTOM && self.page_has_content() {
                self.new_page();
            }
            let available = CONTENT_BOTTOM - self.y - chunk_pad;
            let fit = (available / LINE_HEIGHT).floor().max(1.0) as usize;
            let take = fit.min(lines.len() - index);
            let top = self.y;
            let height = take as f32 * LINE_HEIGHT + chunk_pad;
            fill_rect(
                self.ops(),
                MARGIN_LEFT,
                top,
                TEXT_WIDTH,
                height,
                COLOR_NOTICE_BG,
            );
            fill_rect(
                self.ops(),
                MARGIN_LEFT,
                top,
                NOTICE_BAR,
                height,
                COLOR_NOTICE_BAR,
            );
            for local in 0..take {
                let line = &lines[index + local];
                let line_top = top + NOTICE_PAD_Y + local as f32 * LINE_HEIGHT;
                emit_line(
                    self.ops(),
                    line,
                    inner_x,
                    inner_width,
                    line_top,
                    LineStyle::new(BODY_SIZE, LINE_HEIGHT),
                );
            }
            self.y = top + height;
            index += take;
            if index < lines.len() {
                self.new_page();
            }
        }
        self.y += NOTICE_MARGIN_Y;
    }

    fn fields(&mut self, fields: &[Field]) {
        self.after_card = false;
        if fields.is_empty() {
            return;
        }
        let labels: Vec<&str> = fields.iter().map(|field| field.label.as_str()).collect();
        let natural = labels
            .iter()
            .map(|label| measure_plain(self.glyphs, label, BODY_SIZE, true))
            .fold(0.0, f32::max);
        let label_width = natural.min((TEXT_WIDTH - FIELD_GAP - 1.0).max(0.0));
        let value_width = (TEXT_WIDTH - label_width - FIELD_GAP).max(1.0);
        let dd_x = MARGIN_LEFT + label_width + FIELD_GAP;
        let slots = self.build_field_slots(fields, label_width, value_width);
        for slot in &slots {
            self.ensure_slot(slot);
            if slot.gap_before > 0.0 {
                self.y += slot.gap_before;
            }
            let top = self.y;
            self.draw_dl_slot(top, slot, MARGIN_LEFT, label_width, dd_x, value_width);
            self.y = top + slot.height;
        }
    }

    fn ensure_slot(&mut self, slot: &DlSlot) {
        let needed = slot.gap_before + slot.height;
        self.ensure(needed);
    }

    fn build_field_slots(
        &mut self,
        fields: &[Field],
        label_width: f32,
        value_width: f32,
    ) -> Vec<DlSlot> {
        let mut slots = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            let label_lines = wrap_plain(self.glyphs, &field.label, label_width, BODY_SIZE, true);
            let value_lines = wrap_text(self.glyphs, &field.value, value_width, BODY_SIZE, false);
            append_labeled_slots(
                &mut slots,
                label_lines,
                value_lines
                    .into_iter()
                    .map(|line| DlValue {
                        line,
                        indent: false,
                        bullet: false,
                    })
                    .collect(),
                index > 0,
            );
        }
        slots
    }

    fn build_record_slots(
        &mut self,
        record: &Record,
        label_width: f32,
        value_width: f32,
    ) -> Vec<DlSlot> {
        let mut slots = Vec::new();
        let bullet_width = (value_width - BULLET_INDENT).max(1.0);
        let content_width = label_width + FIELD_GAP + value_width;
        for (index, item) in record.items.iter().enumerate() {
            let gap_before = index > 0;
            match item {
                RecordItem::Field(field) => {
                    let label_lines =
                        wrap_plain(self.glyphs, &field.label, label_width, BODY_SIZE, true);
                    let value_lines =
                        wrap_text(self.glyphs, &field.value, value_width, BODY_SIZE, false);
                    append_labeled_slots(
                        &mut slots,
                        label_lines,
                        value_lines
                            .into_iter()
                            .map(|line| DlValue {
                                line,
                                indent: false,
                                bullet: false,
                            })
                            .collect(),
                        gap_before,
                    );
                }
                RecordItem::List { label, items } => {
                    let label_lines = wrap_plain(self.glyphs, label, label_width, BODY_SIZE, true);
                    let mut value_lines = Vec::new();
                    for item in items {
                        let lines = wrap_text(self.glyphs, item, bullet_width, BODY_SIZE, false);
                        for (line_index, line) in lines.into_iter().enumerate() {
                            value_lines.push(DlValue {
                                line,
                                indent: true,
                                bullet: line_index == 0,
                            });
                        }
                    }
                    append_labeled_slots(&mut slots, label_lines, value_lines, gap_before);
                }
                RecordItem::Blank(label) => {
                    let label_lines = wrap_plain(self.glyphs, label, label_width, BODY_SIZE, true);
                    let height = (label_lines.len() as f32 * LINE_HEIGHT).max(BLANK_MIN_HEIGHT);
                    slots.push(DlSlot {
                        label: label_lines,
                        value: None,
                        height,
                        blank: true,
                        picture: None,
                        gap_before: if gap_before { ROW_GAP } else { 0.0 },
                    });
                }
                RecordItem::Picture { png, caption } => {
                    let Some((pixel_width, pixel_height)) = crate::picture::size(png) else {
                        continue;
                    };
                    let width = pixel_width as f32;
                    let height = pixel_height as f32;
                    let scale = (content_width / width).min(MAX_PICTURE_HEIGHT / height);
                    let w = width * scale;
                    let h = height * scale;
                    let caption = caption
                        .as_ref()
                        .filter(|caption| !caption.is_empty())
                        .map(|caption| {
                            wrap_text(self.glyphs, caption, content_width, CELL_SIZE, false)
                        })
                        .unwrap_or_default();
                    let caption_height = if caption.is_empty() {
                        0.0
                    } else {
                        PICTURE_CAPTION_GAP + caption.len() as f32 * CELL_LINE_HEIGHT
                    };
                    slots.push(DlSlot {
                        label: Vec::new(),
                        value: None,
                        height: h + caption_height,
                        blank: false,
                        picture: Some(PictureSlot {
                            png: png.clone(),
                            w,
                            h,
                            caption,
                        }),
                        gap_before: if gap_before { ROW_GAP } else { 0.0 },
                    });
                }
            }
        }
        slots
    }

    fn draw_dl_slot(
        &mut self,
        top: f32,
        slot: &DlSlot,
        label_x: f32,
        label_width: f32,
        dd_x: f32,
        value_width: f32,
    ) {
        if let Some(picture) = &slot.picture {
            self.ops().push(Op::Image {
                x: label_x,
                y: top,
                w: picture.w,
                h: picture.h,
                png: picture.png.clone(),
            });
            let content_width = label_width + FIELD_GAP + value_width;
            let mut caption_top = top + picture.h + PICTURE_CAPTION_GAP;
            for line in &picture.caption {
                emit_line(
                    self.ops(),
                    line,
                    label_x,
                    content_width,
                    caption_top,
                    LineStyle::new(CELL_SIZE, CELL_LINE_HEIGHT).muted(),
                );
                caption_top += CELL_LINE_HEIGHT;
            }
            return;
        }
        for (index, label_line) in slot.label.iter().enumerate() {
            let line_top = top + index as f32 * LINE_HEIGHT;
            emit_line(
                self.ops(),
                label_line,
                label_x,
                label_width,
                line_top,
                LineStyle::new(BODY_SIZE, LINE_HEIGHT),
            );
        }
        if let Some(value) = &slot.value {
            let indent = if value.indent { BULLET_INDENT } else { 0.0 };
            if value.bullet {
                let bullet = wrap_plain(self.glyphs, "•", BULLET_INDENT, BODY_SIZE, false);
                if let Some(line) = bullet.first() {
                    emit_line(
                        self.ops(),
                        line,
                        dd_x,
                        BULLET_INDENT,
                        top,
                        LineStyle::new(BODY_SIZE, LINE_HEIGHT),
                    );
                }
            }
            emit_line(
                self.ops(),
                &value.line,
                dd_x + indent,
                (value_width - indent).max(1.0),
                top,
                LineStyle::new(BODY_SIZE, LINE_HEIGHT),
            );
        }
        if slot.blank {
            fill_rect(
                self.ops(),
                dd_x,
                top + slot.height - BLANK_LINE_HEIGHT,
                value_width,
                BLANK_LINE_HEIGHT,
                COLOR_BLANK_LINE,
            );
        }
    }

    fn bullets(&mut self, items: &[Text]) {
        for item in items {
            let width = TEXT_WIDTH - BULLET_INDENT;
            let lines = wrap_text(self.glyphs, item, width, BODY_SIZE, false);
            for (line_index, line) in lines.iter().enumerate() {
                self.ensure(LINE_HEIGHT);
                if line_index == 0 {
                    let bullet = wrap_plain(self.glyphs, "•", BULLET_INDENT, BODY_SIZE, false);
                    let top = self.y;
                    if let Some(bullet_line) = bullet.first() {
                        emit_line(
                            self.ops(),
                            bullet_line,
                            MARGIN_LEFT,
                            BULLET_INDENT,
                            top,
                            LineStyle::new(BODY_SIZE, LINE_HEIGHT),
                        );
                    }
                }
                let top = self.y;
                emit_line(
                    self.ops(),
                    line,
                    MARGIN_LEFT + BULLET_INDENT,
                    width,
                    top,
                    LineStyle::new(BODY_SIZE, LINE_HEIGHT),
                );
                self.y = top + LINE_HEIGHT;
            }
        }
    }

    fn list(&mut self, items: &[Text]) {
        self.after_card = false;
        self.bullets(items);
    }

    fn record(&mut self, record: &Record) {
        let content_x = MARGIN_LEFT + CARD_ACCENT_WIDTH + CARD_PADDING_X;
        let content_width = TEXT_WIDTH - CARD_ACCENT_WIDTH - CARD_BORDER - 2.0 * CARD_PADDING_X;
        let accent = accent_color(record.accent);

        let natural = record
            .labels()
            .map(|label| measure_plain(self.glyphs, label, BODY_SIZE, true))
            .fold(0.0, f32::max);
        let label_width = natural.min((content_width - FIELD_GAP - 1.0).max(0.0));
        let value_width = (content_width - label_width - FIELD_GAP).max(1.0);
        let dd_x = content_x + label_width + FIELD_GAP;

        let title_lines = wrap_text(self.glyphs, &record.title, content_width, H3_SIZE, true);
        let slots = self.build_record_slots(record, label_width, value_width);

        let title_height = title_lines.len() as f32 * H3_LEADING;
        let title_gap = if slots.is_empty() {
            0.0
        } else {
            CARD_TITLE_GAP
        };
        let slots_height: f32 = slots.iter().map(|slot| slot.gap_before + slot.height).sum();
        let content_height = title_height + title_gap + slots_height;
        let card_height = content_height + CARD_VERTICAL_CHROME;
        let page_height = CONTENT_BOTTOM - MARGIN_TOP;

        if card_height <= page_height {
            if self.page_has_content() {
                let top_margin = if self.after_card { 0.0 } else { CARD_MARGIN_Y };
                if self.y + top_margin + card_height > CONTENT_BOTTOM {
                    self.new_page();
                } else {
                    self.y += top_margin;
                }
            }
            self.after_card = false;
            let top = self.y;
            self.draw_card_frame(top, card_height, accent);
            let mut cursor = top + CARD_BORDER + CARD_PADDING_Y;
            for line in &title_lines {
                emit_line(
                    self.ops(),
                    line,
                    content_x,
                    content_width,
                    cursor,
                    LineStyle::new(H3_SIZE, H3_LEADING),
                );
                cursor += H3_LEADING;
            }
            cursor += title_gap;
            for slot in &slots {
                cursor += slot.gap_before;
                self.draw_dl_slot(cursor, slot, content_x, label_width, dd_x, value_width);
                cursor += slot.height;
            }
            self.y = top + card_height + CARD_MARGIN_Y;
            self.after_card = true;
            return;
        }

        // A card taller than a page is split between pages.
        if self.page_has_content() {
            self.new_page();
        }
        let content_top = MARGIN_TOP + CARD_BORDER + CARD_PADDING_Y;
        let content_bottom = CONTENT_BOTTOM - CARD_BORDER - CARD_PADDING_Y;
        let mut chunks: Vec<(usize, usize, bool, f32)> = Vec::new();
        let mut index = 0usize;
        let mut first = true;
        loop {
            let mut y = content_top;
            if first {
                y += title_height + title_gap;
            }
            let start = index;
            let mut placed = false;
            while index < slots.len() {
                let slot = &slots[index];
                let gap = if placed {
                    slot.gap_before
                } else if start > 0 {
                    0.0
                } else {
                    slot.gap_before
                };
                if y + gap + slot.height > content_bottom + 0.001 && placed {
                    break;
                }
                y += gap + slot.height;
                index += 1;
                placed = true;
            }
            let end = index;
            chunks.push((start, end, first, y - content_top));
            if index >= slots.len() {
                break;
            }
            first = false;
        }
        let last_chunk = chunks.len().saturating_sub(1);
        for (chunk_index, (start, end, first_chunk, chunk_content_height)) in
            chunks.into_iter().enumerate()
        {
            if chunk_index > 0 {
                self.new_page();
            }
            let top = self.y;
            let card_height = chunk_content_height + CARD_VERTICAL_CHROME;
            self.draw_card_frame(top, card_height, accent);
            let mut cursor = top + CARD_BORDER + CARD_PADDING_Y;
            if first_chunk {
                for line in &title_lines {
                    emit_line(
                        self.ops(),
                        line,
                        content_x,
                        content_width,
                        cursor,
                        LineStyle::new(H3_SIZE, H3_LEADING),
                    );
                    cursor += H3_LEADING;
                }
                cursor += title_gap;
            }
            let mut placed = false;
            for slot in &slots[start..end] {
                let gap = if placed {
                    slot.gap_before
                } else if start > 0 {
                    0.0
                } else {
                    slot.gap_before
                };
                cursor += gap;
                self.draw_dl_slot(cursor, slot, content_x, label_width, dd_x, value_width);
                cursor += slot.height;
                placed = true;
            }
            self.y = top + card_height;
            if chunk_index == last_chunk {
                self.y += CARD_MARGIN_Y;
                self.after_card = true;
            }
        }
    }

    fn draw_card_frame(&mut self, top: f32, height: f32, accent: [f32; 3]) {
        stroke_round_rect(
            self.ops(),
            MARGIN_LEFT,
            top,
            TEXT_WIDTH,
            height,
            COLOR_TABLE_BORDER,
            CARD_BORDER,
            CARD_RADIUS,
        );
        fill_round_rect(
            self.ops(),
            MARGIN_LEFT,
            top,
            CARD_ACCENT_WIDTH,
            height,
            accent,
            CARD_RADIUS,
        );
    }

    fn column_widths(&mut self, header: &[Cell], rows: &[Vec<Cell>], columns: usize) -> Vec<f32> {
        let mut natural = vec![0.0f32; columns];
        for (column, cell) in header.iter().enumerate().take(columns) {
            let width = measure_text(self.glyphs, &cell.text, CELL_SIZE, true);
            natural[column] = natural[column].max(width);
        }
        for row in rows {
            for (column, cell) in row.iter().enumerate().take(columns) {
                let width = measure_text(self.glyphs, &cell.text, CELL_SIZE, false);
                natural[column] = natural[column].max(width);
            }
        }
        if columns == 1 {
            return vec![TEXT_WIDTH];
        }
        // The first column never wraps: it takes its content width and the
        // remaining columns share the rest.
        let others_min = COLUMN_MIN_WIDTH * (columns - 1) as f32;
        let max_first = (TEXT_WIDTH - others_min).max(COLUMN_MIN_WIDTH);
        let first = (natural[0] + 2.0 * CELL_PAD_X + 0.01).clamp(COLUMN_MIN_WIDTH, max_first);
        let remaining = (TEXT_WIDTH - first).max(0.0);
        let mut widths = vec![0.0f32; columns];
        widths[0] = first;
        if remaining <= others_min {
            let share = remaining / (columns - 1) as f32;
            for width in &mut widths[1..] {
                *width = share;
            }
            return widths;
        }
        let extra = remaining - others_min;
        let weights: Vec<f32> = (1..columns)
            .map(|column| (natural[column] + 2.0 * CELL_PAD_X).max(1.0))
            .collect();
        let total: f32 = weights.iter().sum::<f32>().max(1.0);
        let mut used = 0.0;
        let others = columns - 1;
        for (index, weight) in weights.iter().enumerate() {
            let width = if index + 1 == others {
                (remaining - used).max(1.0)
            } else {
                let width = COLUMN_MIN_WIDTH + extra * weight / total;
                used += width;
                width
            };
            widths[index + 1] = width;
        }
        widths
    }

    fn layout_row(&mut self, cells: &[Cell], widths: &[f32], force_bold: bool) -> RowLayout {
        let mut out = Vec::with_capacity(widths.len());
        let mut max_lines = 1usize;
        for (column, width) in widths.iter().enumerate() {
            let inner = (width - 2.0 * CELL_PAD_X).max(1.0);
            let (lines, align) = match cells.get(column) {
                Some(cell) => (
                    wrap_text(self.glyphs, &cell.text, inner, CELL_SIZE, force_bold),
                    cell.align,
                ),
                None => (vec![Wrapped::default()], Align::Start),
            };
            max_lines = max_lines.max(lines.len());
            out.push(CellLayout { lines, align });
        }
        RowLayout {
            cells: out,
            max_lines,
        }
    }

    fn row_height(lines: usize) -> f32 {
        lines.max(1) as f32 * CELL_LINE_HEIGHT + 2.0 * CELL_PAD_Y
    }

    fn draw_row_chunk(
        &mut self,
        row: &RowLayout,
        widths: &[f32],
        start_line: usize,
        take: usize,
        top: f32,
        header: bool,
    ) {
        let height = Self::row_height(take.max(1));
        let mut x = MARGIN_LEFT;
        for (column, cell) in row.cells.iter().enumerate() {
            let width = widths.get(column).copied().unwrap_or(0.0);
            if header {
                fill_rect(self.ops(), x, top, width, height, COLOR_TABLE_HEADER);
            }
            let inner_width = (width - 2.0 * CELL_PAD_X).max(1.0);
            for local in 0..take {
                let global = start_line + local;
                if let Some(line) = cell.lines.get(global) {
                    let line_top = top + CELL_PAD_Y + local as f32 * CELL_LINE_HEIGHT;
                    emit_line(
                        self.ops(),
                        line,
                        x + CELL_PAD_X,
                        inner_width,
                        line_top,
                        LineStyle::new(CELL_SIZE, CELL_LINE_HEIGHT).aligned(cell.align),
                    );
                }
            }
            stroke_rect(
                self.ops(),
                x,
                top,
                width,
                height,
                COLOR_TABLE_BORDER,
                CELL_BORDER,
            );
            x += width;
        }
    }

    /// The most lines of one table row that fit on a fresh page.
    fn page_row_lines() -> usize {
        let body = CONTENT_BOTTOM - MARGIN_TOP;
        (((body - 2.0 * CELL_PAD_Y) / CELL_LINE_HEIGHT).floor() as usize).max(1)
    }

    /// The lines of a row that still fit on the current page.
    fn available_row_lines(&self) -> usize {
        let available = CONTENT_BOTTOM - self.y;
        let lines = ((available - 2.0 * CELL_PAD_Y) / CELL_LINE_HEIGHT).floor();
        if lines.is_finite() && lines > 0.0 {
            lines as usize
        } else {
            0
        }
    }

    fn draw_table_header_chunk(
        &mut self,
        layout: &RowLayout,
        widths: &[f32],
        start_line: usize,
        take: usize,
    ) {
        let top = self.y;
        self.draw_row_chunk(layout, widths, start_line, take, top, true);
        self.y = top + Self::row_height(take);
    }

    fn draw_table_header(&mut self, header: &Option<RowLayout>, widths: &[f32]) {
        if let Some(layout) = header {
            self.draw_table_header_chunk(layout, widths, 0, layout.max_lines);
        }
    }

    fn table(&mut self, table: &Table) {
        self.after_card = false;
        let columns = table
            .header
            .len()
            .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
        if columns == 0 {
            return;
        }
        let widths = self.column_widths(&table.header, &table.rows, columns);
        let has_header = !table.header.is_empty();
        let header = if has_header {
            Some(self.layout_row(&table.header, &widths, true))
        } else {
            None
        };
        let header_height = header
            .as_ref()
            .map(|layout| Self::row_height(layout.max_lines))
            .unwrap_or(0.0);
        let rows: Vec<RowLayout> = table
            .rows
            .iter()
            .map(|row| self.layout_row(row, &widths, false))
            .collect();
        let first_min = rows
            .first()
            .map(|row| Self::row_height(row.max_lines.min(1)))
            .unwrap_or(0.0);
        let page_lines = Self::page_row_lines();
        // A header that leaves no room for even one line of a row cannot be
        // repeated on pages that carry rows; split it across pages instead and
        // draw it once.
        let tall_header =
            header.is_some() && header_height + Self::row_height(1) > CONTENT_BOTTOM - MARGIN_TOP;
        if tall_header {
            if self.page_has_content() && self.y + header_height + first_min > CONTENT_BOTTOM {
                self.new_page();
            }
            if let Some(layout) = &header {
                let mut offset = 0usize;
                while offset < layout.max_lines {
                    let fit = self.available_row_lines();
                    if fit == 0 {
                        self.new_page();
                        continue;
                    }
                    let take = fit.min(layout.max_lines - offset);
                    self.draw_table_header_chunk(layout, &widths, offset, take);
                    offset += take;
                    if offset < layout.max_lines {
                        self.new_page();
                    }
                }
            }
            for row in &rows {
                let total = row.max_lines.max(1);
                let mut offset = 0usize;
                while offset < total {
                    let fit = self.available_row_lines();
                    if fit == 0 {
                        self.new_page();
                        continue;
                    }
                    let remaining = total - offset;
                    let take = if total <= page_lines {
                        if remaining > fit {
                            self.new_page();
                            continue;
                        }
                        remaining
                    } else {
                        fit.min(remaining)
                    };
                    let top = self.y;
                    self.draw_row_chunk(row, &widths, offset, take, top, false);
                    self.y = top + Self::row_height(take);
                    offset += take;
                    if offset < total {
                        self.new_page();
                    }
                }
            }
            return;
        }
        if self.page_has_content() && self.y + header_height + first_min > CONTENT_BOTTOM {
            self.new_page();
        }
        self.draw_table_header(&header, &widths);
        let page_body = CONTENT_BOTTOM - MARGIN_TOP - header_height;
        let page_max_lines =
            (((page_body - 2.0 * CELL_PAD_Y) / CELL_LINE_HEIGHT).floor() as usize).max(1);
        for row in &rows {
            let total = row.max_lines.max(1);
            let mut offset = 0usize;
            while offset < total {
                let max_fit = self.available_row_lines();
                if max_fit == 0 {
                    self.new_page();
                    self.draw_table_header(&header, &widths);
                    continue;
                }
                let remaining = total - offset;
                let take = if total <= page_max_lines {
                    if remaining > max_fit {
                        self.new_page();
                        self.draw_table_header(&header, &widths);
                        continue;
                    }
                    remaining
                } else {
                    max_fit.min(remaining)
                };
                let top = self.y;
                self.draw_row_chunk(row, &widths, offset, take, top, false);
                self.y = top + Self::row_height(take);
                offset += take;
                if offset < total {
                    self.new_page();
                    self.draw_table_header(&header, &widths);
                }
            }
        }
    }
}

fn append_labeled_slots(
    slots: &mut Vec<DlSlot>,
    label_lines: Vec<Wrapped>,
    value_lines: Vec<DlValue>,
    gap_before: bool,
) {
    let count = label_lines.len().max(value_lines.len()).max(1);
    let mut labels = label_lines.into_iter();
    let mut values = value_lines.into_iter();
    for index in 0..count {
        let label = labels.next().into_iter().collect();
        let value = values.next();
        slots.push(DlSlot {
            label,
            value,
            height: LINE_HEIGHT,
            blank: false,
            picture: None,
            gap_before: if gap_before && index == 0 {
                ROW_GAP
            } else {
                0.0
            },
        });
    }
}

/// Lays out every sheet of the document and draws the header, footer and page
/// numbers on the finished pages.
pub(crate) fn paginate(document: &Document, glyphs: &mut dyn Glyphs) -> Pages {
    let mut flow = Flow::new(glyphs);
    let mut outlines = Vec::new();
    for (index, sheet) in document.sheets.iter().enumerate() {
        if index > 0 && flow.page_has_content() {
            flow.new_page();
        }
        outlines.push(Outline {
            title: sheet.name.clone(),
            page: flow.pages.len() - 1,
        });
        flow.sheet(sheet);
    }
    while flow.pages.len() > 1 && flow.pages.last().is_some_and(|page| page.ops.is_empty()) {
        flow.pages.pop();
    }
    let total = flow.pages.len();
    for outline in &mut outlines {
        if outline.page >= total {
            outline.page = total - 1;
        }
    }
    let Flow {
        glyphs,
        pages,
        y: _,
        after_card: _,
    } = &mut flow;
    let header_lines = document.header.as_ref().map(|header| {
        let mut lines = wrap_text(*glyphs, header, TEXT_WIDTH, HEADER_SIZE, false);
        lines.truncate(4);
        lines
    });
    let footer_lines = document.footer.as_ref().map(|footer| {
        let width = (TEXT_WIDTH - 80.0).max(40.0);
        let mut lines = wrap_text(*glyphs, footer, width, FOOTER_SIZE, false);
        lines.truncate(2);
        lines
    });

    for (index, page) in pages.iter_mut().enumerate() {
        let ops = &mut page.ops;
        if index > 0
            && let Some(lines) = &header_lines
        {
            for (line_index, line) in lines.iter().enumerate() {
                let top = HEADER_TOP + line_index as f32 * HEADER_LEADING;
                emit_line(
                    ops,
                    line,
                    MARGIN_LEFT,
                    TEXT_WIDTH,
                    top,
                    LineStyle::new(HEADER_SIZE, HEADER_LEADING).muted(),
                );
            }
        }
        if let Some(lines) = &footer_lines {
            let count = lines.len();
            for (line_index, line) in lines.iter().enumerate() {
                let top = FOOTER_BASELINE
                    - FOOTER_LEADING
                    - (count - 1 - line_index) as f32 * FOOTER_LEADING;
                emit_line(
                    ops,
                    line,
                    MARGIN_LEFT,
                    TEXT_WIDTH - 80.0,
                    top,
                    LineStyle::new(FOOTER_SIZE, FOOTER_LEADING).muted(),
                );
            }
        }
        let number = format!("{} / {}", index + 1, total);
        let chars = plain_chars(&number, false);
        let width = measure_line(*glyphs, &chars, FOOTER_SIZE);
        let line = wrap_chars(*glyphs, &chars, f32::MAX, FOOTER_SIZE)
            .into_iter()
            .next()
            .unwrap_or_default();
        let x = PAGE_WIDTH - MARGIN_RIGHT - width;
        let top = FOOTER_BASELINE - FOOTER_LEADING;
        emit_line(
            ops,
            &line,
            x,
            width,
            top,
            LineStyle::new(FOOTER_SIZE, FOOTER_LEADING).muted(),
        );
    }

    Pages {
        pages: std::mem::take(pages),
        outlines,
    }
}
