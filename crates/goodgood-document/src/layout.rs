//! Page layout: wraps text, measures table rows and splits content into A4
//! pages. The layout is independent of the PDF writer and is driven by glyph
//! widths resolved through [`Glyphs`], so the same calculations serve the PDF
//! encoder and a printer.

use crate::text::Text;
use crate::{Align, Block, Cell, Document, Field, ParagraphKind, Record, RecordItem, Sheet, Table};

pub(crate) const PAGE_WIDTH: f32 = 595.28;
pub(crate) const PAGE_HEIGHT: f32 = 841.84;

const MARGIN_LEFT: f32 = 48.0;
const MARGIN_RIGHT: f32 = 48.0;
const TEXT_WIDTH: f32 = PAGE_WIDTH - MARGIN_LEFT - MARGIN_RIGHT;
const MARGIN_TOP: f32 = 58.0;
const MARGIN_BOTTOM: f32 = 58.0;
const CONTENT_BOTTOM: f32 = PAGE_HEIGHT - MARGIN_BOTTOM;
const FOOTER_BASELINE: f32 = PAGE_HEIGHT - 28.0;

const BODY_SIZE: f32 = 10.0;
const LINE_HEIGHT: f32 = 15.0;
const FIELD_LABEL_WIDTH: f32 = 120.0;
const FIELD_GAP: f32 = 8.0;
const BULLET_INDENT: f32 = 14.0;

const CELL_SIZE: f32 = 10.0;
const CELL_LINE_HEIGHT: f32 = 14.0;
const CELL_PAD_X: f32 = 4.0;
const CELL_PAD_Y: f32 = 3.0;
const COLUMN_MIN_WIDTH: f32 = 24.0;

const NOTICE_BAR: f32 = 3.0;
const NOTICE_PAD_X: f32 = 8.0;
const NOTICE_PAD_Y: f32 = 4.0;

const HEADER_SIZE: f32 = 8.5;
const HEADER_LEADING: f32 = 11.0;
const FOOTER_SIZE: f32 = 9.0;
const FOOTER_LEADING: f32 = 11.0;

const COLOR_TEXT: [f32; 3] = [0.0, 0.0, 0.0];
const COLOR_MUTED: [f32; 3] = [0.4, 0.4, 0.4];
const COLOR_NOTICE_BG: [f32; 3] = [1.0, 0.9686, 0.8784];
const COLOR_NOTICE_BAR: [f32; 3] = [0.85, 0.64, 0.0];
const COLOR_TABLE_HEADER: [f32; 3] = [0.9294, 0.9294, 0.9294];
const COLOR_TABLE_BORDER: [f32; 3] = [0.63, 0.63, 0.63];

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
    },
    /// An empty box drawn for a character no font has.
    Missing {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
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

fn fill_rect(ops: &mut Vec<Op>, x: f32, y: f32, w: f32, h: f32, color: [f32; 3]) {
    ops.push(Op::Rect {
        x,
        y,
        w,
        h,
        fill: Some(color),
        stroke: None,
        line_width: 0.0,
    });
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
    ops.push(Op::Rect {
        x,
        y,
        w,
        h,
        fill: None,
        stroke: Some(color),
        line_width,
    });
}

struct RowLayout {
    cells: Vec<CellLayout>,
    max_lines: usize,
}

struct CellLayout {
    lines: Vec<Wrapped>,
    align: Align,
}

struct Flow<'a> {
    glyphs: &'a mut dyn Glyphs,
    pages: Vec<Page>,
    y: f32,
}

impl<'a> Flow<'a> {
    fn new(glyphs: &'a mut dyn Glyphs) -> Self {
        Self {
            glyphs,
            pages: vec![Page::default()],
            y: MARGIN_TOP,
        }
    }

    fn page_has_content(&self) -> bool {
        self.pages.last().is_some_and(|page| !page.ops.is_empty())
    }

    fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.y = MARGIN_TOP;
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
                }
            }
        }
    }

    fn heading(&mut self, level: u8, text: &Text) {
        let (size, leading) = if level <= 1 {
            (20.0, 28.0)
        } else if level <= 2 {
            (16.0, 22.0)
        } else {
            (12.0, 18.0)
        };
        let lines = wrap_text(self.glyphs, text, TEXT_WIDTH, size, true);
        if self.page_has_content() {
            self.y += 6.0;
        }
        for line in &lines {
            self.emit_flow_line(line, MARGIN_LEFT, TEXT_WIDTH, size, leading, Align::Start);
        }
        self.y += 4.0;
    }

    fn paragraph(&mut self, text: &Text, kind: ParagraphKind) {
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
    }

    fn fields(&mut self, fields: &[Field]) {
        for field in fields {
            self.field_row(&field.label, &field.value);
        }
    }

    fn field_row(&mut self, label: &str, value: &Text) {
        let label_width = FIELD_LABEL_WIDTH;
        let value_width = TEXT_WIDTH - label_width - FIELD_GAP;
        let label_lines = wrap_plain(self.glyphs, label, label_width, BODY_SIZE, true);
        let value_lines = wrap_text(self.glyphs, value, value_width, BODY_SIZE, false);
        let rows = label_lines.len().max(value_lines.len());
        for row in 0..rows {
            self.ensure(LINE_HEIGHT);
            let top = self.y;
            if let Some(line) = label_lines.get(row) {
                emit_line(
                    self.ops(),
                    line,
                    MARGIN_LEFT,
                    label_width,
                    top,
                    LineStyle::new(BODY_SIZE, LINE_HEIGHT),
                );
            }
            if let Some(line) = value_lines.get(row) {
                emit_line(
                    self.ops(),
                    line,
                    MARGIN_LEFT + label_width + FIELD_GAP,
                    value_width,
                    top,
                    LineStyle::new(BODY_SIZE, LINE_HEIGHT),
                );
            }
            self.y = top + LINE_HEIGHT;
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
        self.bullets(items);
    }

    fn record(&mut self, record: &Record) {
        if self.page_has_content() {
            self.y += 4.0;
        }
        let title_lines = wrap_text(self.glyphs, &record.title, TEXT_WIDTH, 11.0, true);
        for line in &title_lines {
            self.emit_flow_line(line, MARGIN_LEFT, TEXT_WIDTH, 11.0, 17.0, Align::Start);
        }
        for item in &record.items {
            match item {
                RecordItem::Field(field) => self.field_row(&field.label, &field.value),
                RecordItem::List { label, items } => {
                    let label_lines = wrap_plain(self.glyphs, label, TEXT_WIDTH, BODY_SIZE, true);
                    for line in &label_lines {
                        self.emit_flow_line(
                            line,
                            MARGIN_LEFT,
                            TEXT_WIDTH,
                            BODY_SIZE,
                            LINE_HEIGHT,
                            Align::Start,
                        );
                    }
                    self.bullets(items);
                }
                RecordItem::Blank(label) => {
                    let label_lines = wrap_plain(self.glyphs, label, TEXT_WIDTH, BODY_SIZE, true);
                    for line in &label_lines {
                        self.emit_flow_line(
                            line,
                            MARGIN_LEFT,
                            TEXT_WIDTH,
                            BODY_SIZE,
                            LINE_HEIGHT,
                            Align::Start,
                        );
                    }
                    for _ in 0..2 {
                        self.ensure(LINE_HEIGHT);
                        let top = self.y;
                        fill_rect(
                            self.ops(),
                            MARGIN_LEFT,
                            top + LINE_HEIGHT - 2.0,
                            TEXT_WIDTH,
                            0.6,
                            COLOR_TABLE_BORDER,
                        );
                        self.y = top + LINE_HEIGHT;
                    }
                }
            }
        }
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
        let minimum = COLUMN_MIN_WIDTH;
        if minimum * columns as f32 >= TEXT_WIDTH {
            return vec![TEXT_WIDTH / columns as f32; columns];
        }
        let extra = TEXT_WIDTH - minimum * columns as f32;
        let weights: Vec<f32> = natural
            .iter()
            .map(|width| (width + 2.0 * CELL_PAD_X).max(1.0))
            .collect();
        let total: f32 = weights.iter().sum::<f32>().max(1.0);
        let mut widths: Vec<f32> = weights
            .iter()
            .map(|weight| minimum + extra * weight / total)
            .collect();
        let used: f32 = widths[..widths.len() - 1].iter().sum();
        if let Some(last) = widths.last_mut() {
            *last = (TEXT_WIDTH - used).max(1.0);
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
        let height = take.max(1) as f32 * CELL_LINE_HEIGHT + 2.0 * CELL_PAD_Y;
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
            stroke_rect(self.ops(), x, top, width, height, COLOR_TABLE_BORDER, 0.5);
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
                let top = 18.0 + line_index as f32 * HEADER_LEADING;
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
