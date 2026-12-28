//! The XLSX encoder.
//!
//! A table is a spreadsheet table: header row in bold and shaded, filter,
//! frozen first row and column, repeating on every printed page. Everything
//! else is a form: a label in the first column and its value across the next
//! ones. Values are text cells, so nothing is evaluated as a formula.

use rust_xlsxwriter::{
    Color, DocProperties, ExcelDateTime, Format as CellFormat, FormatAlign, FormatBorder, Image,
    Workbook, Worksheet,
};

use crate::text::{columns, instant};
use crate::{
    Accent, Align, Block, Document, Error, Font, ParagraphKind, Record, RecordItem, Records, Sheet,
};

/// How many columns a paragraph or a value spans.
const TEXT_COLUMNS: u16 = 4;
/// Column widths in characters of the default font.
const COLUMN_MIN: f64 = 9.;
const COLUMN_MAX: f64 = 60.;
/// A line of 10 pt text and the padding around it, in points.
const LINE_HEIGHT: f64 = 13.5;
const CELL_PADDING: f64 = 3.;
const MAX_ROW_HEIGHT: f64 = 400.;
/// Report pictures are shown this wide in pixels, keeping their ratio.
const PICTURE_WIDTH: f64 = 240.;
/// The width of the evidence column in characters of the default font.
const PICTURE_COLUMN: f64 = 34.;

/// The cell formats of a workbook.
struct Styles {
    bold: CellFormat,
    headings: [CellFormat; 3],
    notice: CellFormat,
    text: CellFormat,
    table_header: CellFormat,
    table_header_center: CellFormat,
    table_header_end: CellFormat,
    table_cell: CellFormat,
    table_center: CellFormat,
    table_end: CellFormat,
    status: [CellFormat; 5],
}

impl Styles {
    fn new(font: Font) -> Self {
        let base = CellFormat::new()
            .set_font_size(10.0)
            .set_font_color(Color::RGB(0x1B1F24));
        let base = match font {
            Font::System => base.set_font_name("맑은 고딕"),
            Font::Pretendard => base.set_font_name("Pretendard"),
            Font::Freesentation => base.set_font_name("Freesentation"),
        };
        let wrapped = |align: FormatAlign| {
            base.clone()
                .set_text_wrap()
                .set_align(FormatAlign::Top)
                .set_align(align)
        };
        let heading = |size: f64| base.clone().set_bold().set_font_size(size);
        let table_border = |format: CellFormat| {
            format
                .set_border(FormatBorder::Thin)
                .set_border_color(Color::RGB(0xC9CED6))
        };
        let header = |align: FormatAlign| {
            table_border(
                wrapped(align)
                    .set_bold()
                    .set_background_color(Color::RGB(0xF1F3F6)),
            )
        };
        let cell = |align: FormatAlign| table_border(wrapped(align));
        let status = |text_color: u32, background: u32| {
            table_border(wrapped(FormatAlign::Left))
                .set_font_color(Color::RGB(text_color))
                .set_background_color(Color::RGB(background))
        };
        Self {
            bold: base.clone().set_bold(),
            headings: [heading(16.5), heading(13.5), heading(11.25)],
            notice: wrapped(FormatAlign::Left)
                .set_background_color(Color::RGB(0xFFF8E5))
                .set_border_left(FormatBorder::Thick)
                .set_border_left_color(Color::RGB(0x9A6700)),
            text: wrapped(FormatAlign::Left),
            table_header: header(FormatAlign::Left),
            table_header_center: header(FormatAlign::Center),
            table_header_end: header(FormatAlign::Right),
            table_cell: cell(FormatAlign::Left),
            table_center: cell(FormatAlign::Center),
            table_end: cell(FormatAlign::Right),
            status: [
                status(0x1A7F37, 0xE8F5EC),
                status(0xB42318, 0xFDECEA),
                status(0x9A6700, 0xFFF4DE),
                status(0x8C959F, 0xF1F3F5),
                status(0x57606A, 0xECEFF2),
            ],
        }
    }

    fn table_header(&self, align: Align) -> &CellFormat {
        match align {
            Align::Start => &self.table_header,
            Align::Center => &self.table_header_center,
            Align::End => &self.table_header_end,
        }
    }

    fn table_cell(&self, align: Align) -> &CellFormat {
        match align {
            Align::Start => &self.table_cell,
            Align::Center => &self.table_center,
            Align::End => &self.table_end,
        }
    }

    fn status_cell(&self, accent: Accent) -> &CellFormat {
        match accent {
            Accent::Good => &self.status[0],
            Accent::Vulnerable => &self.status[1],
            Accent::Manual => &self.status[2],
            Accent::NotApplicable => &self.status[3],
            Accent::Unreadable => &self.status[4],
        }
    }
}

pub fn encode(document: &Document) -> Result<Vec<u8>, Error> {
    let mut workbook = Workbook::new();
    workbook.set_properties(&properties(document)?);
    let styles = Styles::new(document.font);
    // A sheet is written only when it holds item records. Summary and history
    // sheets are for the other report formats.
    for sheet in &document.sheets {
        if !sheet
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Records(_)))
        {
            continue;
        }
        let worksheet = workbook.add_worksheet();
        write_sheet(worksheet, sheet, &styles)?;
    }
    workbook
        .save_to_buffer()
        .map_err(|error| Error::Xlsx(error.to_string()))
}

/// The title, the program and the time of the check, never the current time.
fn properties(document: &Document) -> Result<DocProperties, Error> {
    let at = instant(&document.checked_at)
        .ok_or_else(|| Error::Xlsx(format!("checked_at: {}", document.checked_at)))?;
    let created = ExcelDateTime::from_ymd(
        u16::try_from(at.year).map_err(|error| Error::Xlsx(error.to_string()))?,
        at.month,
        at.day,
    )
    .and_then(|date| date.and_hms(u16::from(at.hour), at.minute, f64::from(at.second)))
    .map_err(|error| Error::Xlsx(error.to_string()))?;
    Ok(DocProperties::new()
        .set_title(document.title.clone())
        .set_author("GoodGood")
        .set_creation_datetime(&created))
}

/// One sheet while it is written.
struct SheetWriter<'a> {
    worksheet: &'a mut Worksheet,
    styles: &'a Styles,
    /// The next free row.
    row: u32,
    /// The widest single-column text seen in each column, in characters.
    widths: Vec<f64>,
    /// Wrapped text and where it was written, to set the row heights once
    /// the column widths are known.
    wrapped: Vec<(u32, u16, u16, String)>,
    /// Rows that hold a picture and the height it needs, in points.
    picture_rows: Vec<(u32, f64)>,
    /// Minimum widths of columns that hold pictures, in characters.
    extra_widths: Vec<(u16, f64)>,
    /// The first table of the sheet, as `(first row, last row, last column)`.
    table: Option<(u32, u32, u16)>,
}

impl SheetWriter<'_> {
    fn note(&mut self, column: u16, text: &str) {
        let index = usize::from(column);
        if self.widths.len() <= index {
            self.widths.resize(index + 1, 0.);
        }
        let longest = text
            .lines()
            .map(|line| f64::from(u32::try_from(columns(line)).unwrap_or(u32::MAX)))
            .fold(0., f64::max);
        self.widths[index] = self.widths[index].max(longest);
    }

    /// Writes text from `first` column to `last`, wrapped. Text across more
    /// than one column is merged.
    fn write(
        &mut self,
        first: u16,
        last: u16,
        text: &str,
        format: &CellFormat,
        wrapped: bool,
    ) -> Result<(), Error> {
        let row = self.row;
        if last > first {
            self.worksheet
                .merge_range(row, first, row, last, text, format)
                .map_err(|error| Error::Xlsx(error.to_string()))?;
        } else {
            self.note(first, text);
            self.worksheet
                .write_string_with_format(row, first, text, format)
                .map_err(|error| Error::Xlsx(error.to_string()))?;
        }
        if wrapped {
            self.wrapped.push((row, first, last, text.to_owned()));
        }
        Ok(())
    }

    /// Writes a line of text across the paragraph columns and moves down.
    fn paragraph(&mut self, text: &str, format: &CellFormat) -> Result<(), Error> {
        self.write(0, TEXT_COLUMNS - 1, text, format, true)?;
        self.row += 1;
        Ok(())
    }

    /// Writes a header row and the rows under it; returns the last row.
    /// `status` names the column and per-row accents whose cells take the
    /// status colour.
    fn table(
        &mut self,
        header: &[(String, Align)],
        rows: &[Vec<(String, Align)>],
        status: Option<(usize, &[Option<Accent>])>,
    ) -> Result<u32, Error> {
        for (column, (text, align)) in header.iter().enumerate() {
            let column = u16::try_from(column).map_err(|error| Error::Xlsx(error.to_string()))?;
            self.write(column, column, text, self.styles.table_header(*align), true)?;
        }
        self.row += 1;
        let mut last = self.row - 1;
        for (row_index, row) in rows.iter().enumerate() {
            for (column, (text, align)) in row.iter().enumerate() {
                let column =
                    u16::try_from(column).map_err(|error| Error::Xlsx(error.to_string()))?;
                let accent = status.and_then(|(status_column, accents)| {
                    (column as usize == status_column)
                        .then(|| accents.get(row_index).copied().flatten())
                        .flatten()
                });
                let format = match accent {
                    Some(accent) => self.styles.status_cell(accent),
                    None => self.styles.table_cell(*align),
                };
                self.write(column, column, text, format, true)?;
            }
            last = self.row;
            self.row += 1;
        }
        Ok(last)
    }

    /// Writes the item rows with a label column each and, when an item has a
    /// picture, an evidence column to the right. Extra pictures of an item
    /// continue in the same column on rows below it.
    fn records(&mut self, records: &Records) -> Result<(u32, u16), Error> {
        let columns = record_columns(&records.items);
        let has_pictures = records
            .items
            .iter()
            .any(|record| !record_pictures(record).is_empty());
        let picture_label = records
            .items
            .iter()
            .flat_map(|record| record.items.iter())
            .find_map(|item| match item {
                RecordItem::Picture { png, caption } if crate::picture::size(png).is_some() => {
                    Some(
                        caption
                            .as_ref()
                            .map(|caption| caption.flat())
                            .unwrap_or_default(),
                    )
                }
                _ => None,
            })
            .unwrap_or_default();
        let mut header: Vec<(String, Align)> = vec![(records.title.clone(), Align::Start)];
        header.extend(columns.iter().map(|label| (label.clone(), Align::Start)));
        let picture_column =
            has_pictures.then(|| u16::try_from(columns.len() + 1).unwrap_or(u16::MAX));
        if let Some(column) = picture_column {
            header.push((picture_label, Align::Start));
            self.note(column, "");
            self.extra_widths.push((column, PICTURE_COLUMN));
        }
        for (column, (text, align)) in header.iter().enumerate() {
            let column = u16::try_from(column).map_err(|error| Error::Xlsx(error.to_string()))?;
            self.write(column, column, text, self.styles.table_header(*align), true)?;
        }
        self.row += 1;
        let mut last_row = self.row - 1;
        for record in &records.items {
            let cells = record_cells(record, &columns);
            for (column, (text, align)) in cells.iter().enumerate() {
                let column =
                    u16::try_from(column).map_err(|error| Error::Xlsx(error.to_string()))?;
                let accent = (column == 1).then_some(record.accent).flatten();
                let format = match accent {
                    Some(accent) => self.styles.status_cell(accent),
                    None => self.styles.table_cell(*align),
                };
                self.write(column, column, text, format, true)?;
            }
            let pictures = record_pictures(record);
            if let Some(column) = picture_column {
                for (index, png) in pictures.iter().enumerate() {
                    let row = self.row
                        + u32::try_from(index).map_err(|error| Error::Xlsx(error.to_string()))?;
                    self.insert_picture(row, column, png)?;
                    last_row = last_row.max(row);
                }
            }
            let span = u32::try_from(pictures.len().max(1))
                .map_err(|error| Error::Xlsx(error.to_string()))?;
            last_row = last_row.max(self.row + span - 1);
            self.row += span;
        }
        let last_column = u16::try_from(header.len().saturating_sub(1)).unwrap_or(u16::MAX);
        Ok((last_row, last_column))
    }

    fn insert_picture(&mut self, row: u32, column: u16, png: &[u8]) -> Result<(), Error> {
        let Some((pixel_width, pixel_height)) = crate::picture::size(png) else {
            return Ok(());
        };
        let scale = PICTURE_WIDTH / f64::from(pixel_width);
        let image = Image::new_from_buffer(png)
            .map_err(|error| Error::Xlsx(error.to_string()))?
            .set_scale_width(scale)
            .set_scale_height(scale);
        self.worksheet
            .insert_image(row, column, &image)
            .map_err(|error| Error::Xlsx(error.to_string()))?;
        let height =
            PICTURE_WIDTH * f64::from(pixel_height) / f64::from(pixel_width) * 0.75 + CELL_PADDING;
        self.picture_rows.push((row, height));
        Ok(())
    }
}

fn write_sheet(worksheet: &mut Worksheet, sheet: &Sheet, styles: &Styles) -> Result<(), Error> {
    worksheet
        .set_name(&sheet.name)
        .map_err(|error| Error::Xlsx(error.to_string()))?;
    let mut writer = SheetWriter {
        worksheet,
        styles,
        row: 0,
        widths: Vec::new(),
        wrapped: Vec::new(),
        picture_rows: Vec::new(),
        extra_widths: Vec::new(),
        table: None,
    };
    for block in &sheet.blocks {
        match block {
            Block::Heading(level, text) => {
                if writer.row > 0 {
                    writer.row += 1;
                }
                let size = if *level <= 1 {
                    0
                } else if *level == 2 {
                    1
                } else {
                    2
                };
                writer.paragraph(&text.flat(), &styles.headings[size])?;
            }
            Block::Fields(fields) => {
                for field in fields {
                    writer.write(0, 0, &field.label, &styles.bold, false)?;
                    writer.write(1, TEXT_COLUMNS - 1, &field.value.flat(), &styles.text, true)?;
                    writer.row += 1;
                }
            }
            Block::Paragraph(paragraph) => {
                let format = match paragraph.kind {
                    ParagraphKind::Text => &styles.text,
                    ParagraphKind::Notice => &styles.notice,
                };
                writer.paragraph(&paragraph.text.flat(), format)?;
            }
            Block::List(items) => {
                for item in items {
                    let line = format!("• {}", item.flat());
                    writer.write(1, TEXT_COLUMNS - 1, &line, &styles.text, true)?;
                    writer.row += 1;
                }
            }
            Block::Table(table) => {
                let header: Vec<(String, Align)> = table
                    .header
                    .iter()
                    .map(|cell| (cell.text.flat(), cell.align))
                    .collect();
                let rows: Vec<Vec<(String, Align)>> = table
                    .rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|cell| (cell.text.flat(), cell.align))
                            .collect()
                    })
                    .collect();
                let first = writer.row;
                let last = writer.table(&header, &rows, None)?;
                if writer.table.is_none() {
                    writer.table = Some((first, last, last_column(&header)));
                }
            }
            Block::Records(records) => {
                let first = writer.row;
                let (last, last_column) = writer.records(records)?;
                if writer.table.is_none() {
                    writer.table = Some((first, last, last_column));
                }
            }
            Block::PageBreak => {}
        }
    }
    finish(&mut writer)
}

fn last_column(header: &[(String, Align)]) -> u16 {
    u16::try_from(header.len().saturating_sub(1)).unwrap_or(u16::MAX)
}

/// The PNG pictures of a record, in reading order, that have a readable header.
fn record_pictures(record: &Record) -> Vec<&[u8]> {
    record
        .items
        .iter()
        .filter_map(|item| match item {
            RecordItem::Picture { png, .. } if crate::picture::size(png).is_some() => {
                Some(png.as_slice())
            }
            _ => None,
        })
        .collect()
}

/// The labels of a records block: every label of every item, in the order of
/// first appearance.
fn record_columns(records: &[Record]) -> Vec<String> {
    let mut columns: Vec<String> = Vec::new();
    for record in records {
        for label in record.labels() {
            if !columns.iter().any(|known| known == label) {
                columns.push(label.to_owned());
            }
        }
    }
    columns
}

/// A record on one row: the title, then a cell to every label.
fn record_cells(record: &Record, columns: &[String]) -> Vec<(String, Align)> {
    let mut cells = Vec::with_capacity(columns.len() + 1);
    cells.push((record.title.flat(), Align::Start));
    for column in columns {
        let text = record
            .items
            .iter()
            .find_map(|item| match item {
                RecordItem::Field(field) if field.label == *column => Some(field.value.flat()),
                RecordItem::List { label, items } if label == column => Some(
                    items
                        .iter()
                        .map(|item| item.flat())
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                _ => None,
            })
            .unwrap_or_default();
        cells.push((text, Align::Start));
    }
    cells
}

/// Sets the column widths and row heights, print settings and, when a table
/// heads the sheet, the frozen row and column and the filter.
fn finish(writer: &mut SheetWriter<'_>) -> Result<(), Error> {
    let max_extra = writer
        .extra_widths
        .iter()
        .map(|(column, _)| usize::from(*column) + 1)
        .max()
        .unwrap_or(0);
    let columns_count = writer
        .widths
        .len()
        .max(usize::from(TEXT_COLUMNS))
        .max(max_extra);
    let mut widths: Vec<f64> = (0..columns_count)
        .map(|column| {
            let seen = writer.widths.get(column).copied().unwrap_or(0.);
            let fallback = if column == 0 { 28. } else { 22. };
            seen.max(fallback).clamp(COLUMN_MIN, COLUMN_MAX)
        })
        .collect();
    for (column, minimum) in &writer.extra_widths {
        if let Some(width) = widths.get_mut(usize::from(*column)) {
            *width = width.max(*minimum).clamp(COLUMN_MIN, COLUMN_MAX);
        }
    }
    for (column, width) in widths.iter().enumerate() {
        let Ok(column) = u16::try_from(column) else {
            break;
        };
        writer
            .worksheet
            .set_column_width(column, *width)
            .map_err(|error| Error::Xlsx(error.to_string()))?;
    }
    // The height of a row is the height of its tallest wrapped text.
    let mut heights: std::collections::BTreeMap<u32, f64> = std::collections::BTreeMap::new();
    for (row, first, last, text) in &writer.wrapped {
        let room: f64 = widths
            .iter()
            .take(usize::from(*last) + 1)
            .skip(usize::from(*first))
            .map(|width| width - 1.)
            .sum::<f64>()
            .max(4.);
        let lines: f64 = text
            .lines()
            .map(|line| {
                let width = f64::from(u32::try_from(columns(line)).unwrap_or(u32::MAX));
                (width / room).ceil().max(1.)
            })
            .sum();
        let height = (LINE_HEIGHT * lines + CELL_PADDING).min(MAX_ROW_HEIGHT);
        let known = heights.entry(*row).or_insert(0.);
        *known = known.max(height);
    }
    for (row, height) in &writer.picture_rows {
        let height = height.min(MAX_ROW_HEIGHT);
        let known = heights.entry(*row).or_insert(0.);
        *known = known.max(height);
    }
    for (row, height) in heights {
        writer
            .worksheet
            .set_row_height(row, height)
            .map_err(|error| Error::Xlsx(error.to_string()))?;
    }
    writer.worksheet.set_landscape();
    writer.worksheet.set_print_fit_to_pages(1, 0);
    // The first table of the sheet: the rows above its header and the first
    // column stay in view, the header row carries the filter and repeats on
    // every printed page.
    if let Some((first, last, last_column)) = writer.table {
        writer
            .worksheet
            .set_freeze_panes(first + 1, 1)
            .map_err(|error| Error::Xlsx(error.to_string()))?;
        writer
            .worksheet
            .autofilter(first, 0, last, last_column)
            .map_err(|error| Error::Xlsx(error.to_string()))?;
        writer
            .worksheet
            .set_repeat_rows(first, first)
            .map_err(|error| Error::Xlsx(error.to_string()))?;
    }
    Ok(())
}
