//! Write-only encoders for the report files: XLSX, HWPX and PDF.
//!
//! The encoders read nothing back and depend on no operating system, so their
//! tests run on any platform. The same document always gives the same bytes:
//! nothing here reads the clock, the account or the machine.

pub mod font;
pub mod hwpx;
pub mod layout;
pub mod pdf;
mod picture;
pub mod print;
mod resolve;
pub mod text;
pub mod xlsx;

pub use text::{Span, Text};

use std::fmt;

/// A report file format this crate writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xlsx,
    Hwpx,
    Pdf,
}

impl Format {
    /// The file name extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Xlsx => "xlsx",
            Self::Hwpx => "hwpx",
            Self::Pdf => "pdf",
        }
    }

    /// The format of a file name extension, in any case.
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "xlsx" => Some(Self::Xlsx),
            "hwpx" => Some(Self::Hwpx),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

/// The typeface of the document.
///
/// The two bundled families are complete for Hangul and are drawn the same on
/// every machine. `System` names no family, so the program that opens the file
/// uses its default one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Font {
    #[default]
    System,
    Pretendard,
    Freesentation,
}

impl Font {
    /// The bundled family to draw with, also for `System`: a PDF has to carry
    /// its glyphs and the system families are not always present.
    pub fn family(self) -> font::Family {
        match self {
            Self::Freesentation => font::Family::Freesentation,
            Self::System | Self::Pretendard => font::Family::Pretendard,
        }
    }
}

/// A document to encode: sheets of blocks.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub title: String,
    /// The language tag of the report, such as `ko-KR`.
    pub language: String,
    /// When the report was checked, as `YYYY-MM-DDTHH:MM:SSZ`. Formats that
    /// keep a creation time take it from here instead of the current time.
    pub checked_at: String,
    pub font: Font,
    /// A line drawn at the top of every page after the first.
    pub header: Option<Text>,
    /// A line drawn at the bottom of every page, before the page number.
    pub footer: Option<Text>,
    pub sheets: Vec<Sheet>,
}

impl Document {
    pub fn new(
        title: impl Into<String>,
        language: impl Into<String>,
        checked_at: impl Into<String>,
        font: Font,
    ) -> Self {
        Self {
            title: title.into(),
            language: language.into(),
            checked_at: checked_at.into(),
            font,
            header: None,
            footer: None,
            sheets: Vec::new(),
        }
    }

    /// Adds a sheet at the end and returns it.
    pub fn sheet(&mut self, name: impl Into<String>) -> &mut Sheet {
        self.sheets.push(Sheet::new(name));
        self.sheets.last_mut().expect("just pushed")
    }

    /// The blocks of every sheet, in order.
    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.sheets.iter().flat_map(|sheet| sheet.blocks.iter())
    }
}

/// One sheet. The name becomes a sheet tab, a bookmark or a section title.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub blocks: Vec<Block>,
}

impl Sheet {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            blocks: Vec::new(),
        }
    }

    /// Adds a heading. The level is 2 or 3; the document title is level 1.
    pub fn heading(&mut self, level: u8, text: impl Into<Text>) -> &mut Self {
        self.blocks.push(Block::Heading(level, text.into()));
        self
    }

    /// Adds labeled values.
    pub fn fields(&mut self, fields: Vec<Field>) -> &mut Self {
        self.blocks.push(Block::Fields(fields));
        self
    }

    /// Adds a paragraph.
    pub fn paragraph(&mut self, text: impl Into<Text>) -> &mut Self {
        self.blocks.push(Block::Paragraph(Paragraph::new(text)));
        self
    }

    /// Adds a notice: a paragraph set apart from the text around it.
    pub fn notice(&mut self, text: impl Into<Text>) -> &mut Self {
        self.blocks.push(Block::Paragraph(Paragraph::notice(text)));
        self
    }

    /// Adds bulleted lines.
    pub fn list(&mut self, items: Vec<Text>) -> &mut Self {
        self.blocks.push(Block::List(items));
        self
    }

    /// Adds a table with a header row.
    pub fn table(&mut self, table: Table) -> &mut Self {
        self.blocks.push(Block::Table(table));
        self
    }

    /// Adds items that each have a title and labeled values. `title` heads
    /// the title column in a spreadsheet.
    pub fn records(&mut self, title: impl Into<String>, items: Vec<Record>) -> &mut Self {
        self.blocks.push(Block::Records(Records {
            title: title.into(),
            items,
        }));
        self
    }

    /// Starts the next block on a new page.
    pub fn page_break(&mut self) -> &mut Self {
        self.blocks.push(Block::PageBreak);
        self
    }
}

/// Something a sheet is made of.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// A section heading.
    Heading(u8, Text),
    /// Labeled values, a label and its value to a row.
    Fields(Vec<Field>),
    Paragraph(Paragraph),
    /// Bulleted lines.
    List(Vec<Text>),
    /// A table with a header row.
    Table(Table),
    /// Items that each have a title and labeled values. A document format
    /// draws each item under its title; a spreadsheet puts every item on one
    /// row, a column to a label.
    Records(Records),
    PageBreak,
}

/// A label and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub label: String,
    pub value: Text,
}

impl Field {
    pub fn new(label: impl Into<String>, value: impl Into<Text>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub kind: ParagraphKind,
    pub text: Text,
}

impl Paragraph {
    pub fn new(text: impl Into<Text>) -> Self {
        Self {
            kind: ParagraphKind::Text,
            text: text.into(),
        }
    }

    pub fn notice(text: impl Into<Text>) -> Self {
        Self {
            kind: ParagraphKind::Notice,
            text: text.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParagraphKind {
    #[default]
    Text,
    /// A notice, set apart from the text around it.
    Notice,
}

/// A table. The header row repeats on every printed page.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub header: Vec<Cell>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub text: Text,
    pub align: Align,
}

impl Cell {
    pub fn new(text: impl Into<Text>) -> Self {
        Self {
            text: text.into(),
            align: Align::Start,
        }
    }

    pub fn aligned(text: impl Into<Text>, align: Align) -> Self {
        Self {
            text: text.into(),
            align,
        }
    }
}

/// Horizontal placement in a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// A list of items that a spreadsheet shows as one table row each.
#[derive(Clone, Debug, PartialEq)]
pub struct Records {
    /// The heading of the column that holds the item titles in a spreadsheet.
    pub title: String,
    pub items: Vec<Record>,
}

/// The status colour of an item card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Good,
    Vulnerable,
    Manual,
    NotApplicable,
    Unreadable,
}

/// One item of [`Block::Records`].
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// The item's heading, such as its number and title.
    pub title: Text,
    /// The item's parts in reading order.
    pub items: Vec<RecordItem>,
    /// The status colour of the item card, when it has one.
    pub accent: Option<Accent>,
}

/// A labeled part of a [`Record`].
#[derive(Clone, Debug, PartialEq)]
pub enum RecordItem {
    /// A label and its value.
    Field(Field),
    /// Labeled lines that go together, such as the evidence.
    List { label: String, items: Vec<Text> },
    /// The label of empty ruled lines left for the reader to write on.
    Blank(String),
    /// A PNG picture and the caption under it.
    Picture { png: Vec<u8>, caption: Option<Text> },
}

impl Record {
    pub fn new(title: impl Into<Text>) -> Self {
        Self {
            title: title.into(),
            items: Vec::new(),
            accent: None,
        }
    }

    pub fn accent(mut self, accent: Accent) -> Self {
        self.accent = Some(accent);
        self
    }

    pub fn field(mut self, label: impl Into<String>, value: impl Into<Text>) -> Self {
        self.items.push(RecordItem::Field(Field::new(label, value)));
        self
    }

    pub fn list(mut self, label: impl Into<String>, items: Vec<Text>) -> Self {
        self.items.push(RecordItem::List {
            label: label.into(),
            items,
        });
        self
    }

    pub fn blank(mut self, label: impl Into<String>) -> Self {
        self.items.push(RecordItem::Blank(label.into()));
        self
    }

    pub fn picture(mut self, png: Vec<u8>, caption: Option<Text>) -> Self {
        self.items.push(RecordItem::Picture { png, caption });
        self
    }

    /// The label of every column of the item, in reading order.
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.items.iter().filter_map(|item| match item {
            RecordItem::Field(field) => Some(field.label.as_str()),
            RecordItem::List { label, .. } => Some(label.as_str()),
            RecordItem::Blank(label) => Some(label.as_str()),
            RecordItem::Picture { .. } => None,
        })
    }
}

/// Why a document could not be encoded.
#[derive(Debug)]
pub enum Error {
    /// The spreadsheet library refused the document, or the document breaks
    /// one of the spreadsheet format's limits.
    Xlsx(String),
    /// A file part could not be written.
    Io(std::io::Error),
    /// A bundled font could not be unpacked.
    Font(String),
    /// The document could not be laid out or written as PDF.
    Pdf(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Xlsx(message) => write!(f, "spreadsheet: {message}"),
            Self::Io(error) => write!(f, "file part: {error}"),
            Self::Font(message) => write!(f, "font: {message}"),
            Self::Pdf(message) => write!(f, "pdf: {message}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// What an encoder could not draw exactly as asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notes {
    /// Characters drawn as an empty box because no font had a glyph for them.
    pub missing_glyphs: usize,
}

/// Writes the document in the format.
pub fn encode(format: Format, document: &Document) -> Result<Vec<u8>, Error> {
    encode_with_notes(format, document).map(|(bytes, _)| bytes)
}

/// Writes the document in the format and returns what was approximated.
pub fn encode_with_notes(format: Format, document: &Document) -> Result<(Vec<u8>, Notes), Error> {
    match format {
        Format::Xlsx => xlsx::encode(document).map(|bytes| (bytes, Notes::default())),
        Format::Hwpx => hwpx::encode(document).map(|bytes| (bytes, Notes::default())),
        Format::Pdf => pdf::encode(document),
    }
}
