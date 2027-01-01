//! The folder that is handed in as evidence: a page and a sheet comparing each
//! item before and after, one picture per item, the screenshots a person added,
//! the report in its formats and the SHA-256 of every file.
//!
//! Nothing is read from Windows here. The pictures are drawn from the values
//! the check read and say so. Screenshots are what somebody chose, written
//! anew without their metadata, or the windows `screens` photographed.
//!
//! The hashes show whether a file changed after it was written. They do not
//! prove who wrote it: whoever can change a file can change its hash.

mod image;
mod mark;
mod tables;

use std::borrow::Cow;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use serde_json::Value;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFileInformationByHandle,
};

use super::digest::sha256;
use super::report::{self, Format, HistoryEntry, Options, Text, escape};
use super::screens::Shot;
use super::{FactValue, Finding, Profile, Report, SCHEMA, STANDARD, Status, catalog};
use crate::event_log::Failure;
pub use mark::{Mark, Style as MarkStyle};
pub use tables::{DAYS, Table, all};

/// More than any report this program writes.
const REPORT_LIMIT: u64 = 16 * 1024 * 1024;
const SCREENSHOT_LIMIT: u64 = 20 * 1024 * 1024;
/// Pixels: an 8K screen has 33 million.
const PIXEL_LIMIT: u64 = 40_000_000;
/// They are all held in memory and written into one page.
pub const MAX_ATTACHMENTS: usize = 100;
const TOTAL_LIMIT: usize = 200 * 1024 * 1024;
/// Characters of a name an earlier report gives its computer.
const ORIGIN_TEXT: usize = 200;
/// Facts of one item in an earlier report; the checks give a few.
const MAX_FACTS: usize = 100;
/// Characters of one value in a picture; the page and the sheet have it whole.
const PICTURE_VALUE: usize = 600;

/// Why an earlier report or a screenshot is not taken, worded as
/// `audit.evidence.error.<code>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Unreadable,
    TooLarge,
    /// Not a JSON report of this program and standard.
    NotAReport,
    OtherProfile,
    OtherAsset,
    /// Checked after the present report.
    NotEarlier,
    UnknownItem,
    NotPng,
    TooMany,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::TooLarge => "tooLarge",
            Self::NotAReport => "notAReport",
            Self::OtherProfile => "otherProfile",
            Self::OtherAsset => "otherAsset",
            Self::NotEarlier => "notEarlier",
            Self::UnknownItem => "unknownItem",
            Self::NotPng => "notPng",
            Self::TooMany => "tooMany",
        }
    }

    pub fn text(self, text: Text) -> String {
        text(&format!("audit.evidence.error.{}", self.code()))
    }
}

/// At most `limit` bytes, whatever the file says of its size.
fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, Refusal> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| Refusal::Unreadable)?;
    if bytes.len() as u64 > limit {
        return Err(Refusal::TooLarge);
    }
    Ok(bytes)
}

// ---- the earlier check -------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct EarlierFact {
    key: String,
    sensitive: bool,
    /// None when the earlier report hid it, with the length of a list.
    value: Result<FactValue, Option<u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EarlierFinding {
    id: &'static str,
    status: Status,
    partial: bool,
    facts: Vec<EarlierFact>,
}

/// The saved file an earlier check comes from. Nothing in it proves which
/// computer it is of, so the evidence says what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    asset_id: Option<String>,
    os: String,
    sha256: String,
    /// Both checks name the same asset.
    matched: bool,
}

/// What an earlier check found, from this run or from its saved JSON report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    /// Unix ms.
    pub checked_at: i64,
    /// None for a check of this run, which is of this computer.
    origin: Option<Origin>,
    elevated: bool,
    findings: Vec<EarlierFinding>,
}

impl Earlier {
    pub fn of(report: &Report) -> Self {
        let findings = report.findings.iter().map(|finding| EarlierFinding {
            id: finding.id,
            status: finding.status,
            partial: finding.partial,
            facts: finding
                .facts
                .iter()
                .map(|fact| EarlierFact {
                    key: fact.key.to_owned(),
                    sensitive: fact.sensitive,
                    value: Ok(fact.value.clone()),
                })
                .collect(),
        });
        Self {
            checked_at: report.checked_at,
            origin: None,
            elevated: report.elevated,
            findings: findings.collect(),
        }
    }

    /// Reads a JSON report saved before. That it is of the same computer cannot
    /// be told, only that nothing in it says otherwise.
    pub fn read(path: &Path, now: &Report, asset_id: Option<&str>) -> Result<Self, Refusal> {
        Self::parse(&read_file(path, REPORT_LIMIT)?, now, asset_id)
    }

    fn parse(bytes: &[u8], now: &Report, asset_id: Option<&str>) -> Result<Self, Refusal> {
        let sha256 = sha256(bytes).ok_or(Refusal::Unreadable)?;
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let value: Value = serde_json::from_slice(bytes).map_err(|_| Refusal::NotAReport)?;
        if value["schema"] != SCHEMA || value["standard"] != STANDARD {
            return Err(Refusal::NotAReport);
        }
        if value["profile"] != serde_json::json!(now.profile) {
            return Err(Refusal::OtherProfile);
        }
        if let (Some(theirs), Some(ours)) = (value["assetId"].as_str(), asset_id)
            && theirs != ours
        {
            return Err(Refusal::OtherAsset);
        }
        let checked_at = value["checkedAt"].as_i64().ok_or(Refusal::NotAReport)?;
        if checked_at > now.checked_at {
            return Err(Refusal::NotEarlier);
        }
        let findings = value["findings"].as_array().ok_or(Refusal::NotAReport)?;
        let findings = findings
            .iter()
            .map(earlier_finding)
            .collect::<Option<Vec<_>>>()
            .ok_or(Refusal::NotAReport)?;
        let twice = |(index, finding): (usize, &EarlierFinding)| {
            findings[..index].iter().any(|other| other.id == finding.id)
        };
        if findings.iter().enumerate().any(twice) {
            return Err(Refusal::NotAReport);
        }
        let short = |value: &Value| {
            let value = value.as_str()?;
            Some(value.chars().take(ORIGIN_TEXT).collect::<String>())
        };
        let origin = Origin {
            asset_id: short(&value["assetId"]),
            os: format!(
                "{} ({}.{})",
                short(&value["os"]["name"]).unwrap_or_default(),
                value["os"]["build"].as_u64().unwrap_or_default(),
                value["os"]["revision"].as_u64().unwrap_or_default(),
            ),
            sha256,
            matched: asset_id.is_some() && value["assetId"].as_str() == asset_id,
        };
        Ok(Self {
            checked_at,
            origin: Some(origin),
            elevated: value["elevated"] == true,
            findings,
        })
    }

    fn finding(&self, id: &str) -> Option<&EarlierFinding> {
        self.findings.iter().find(|finding| finding.id == id)
    }
}

fn earlier_finding(value: &Value) -> Option<EarlierFinding> {
    let id = catalog::find(value["id"].as_str()?)?.id;
    let status = [
        Status::Good,
        Status::Vulnerable,
        Status::Manual,
        Status::NotApplicable,
        Status::Unreadable,
    ]
    .into_iter()
    .find(|status| value["status"] == report::status_code(*status))?;
    let facts = value["facts"].as_array()?;
    if facts.len() > MAX_FACTS {
        return None;
    }
    let facts = facts.iter().map(|fact| {
        // The name of a label, not a text of its own.
        let key = fact["key"].as_str().filter(|key| {
            (1..=64).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })?;
        let value = if fact["hidden"] == true {
            Err(fact["count"].as_u64())
        } else {
            Ok(earlier_value(&fact["value"])?)
        };
        Some(EarlierFact {
            key: key.to_owned(),
            // Hidden unless it says it need not be.
            sensitive: fact["sensitive"] != false,
            value,
        })
    });
    Some(EarlierFinding {
        id,
        status,
        partial: value["partial"] == true,
        facts: facts.collect::<Option<_>>()?,
    })
}

fn earlier_value(value: &Value) -> Option<FactValue> {
    Some(match value {
        Value::Null => FactValue::Missing,
        Value::Bool(flag) => FactValue::Flag(*flag),
        Value::Number(number) => FactValue::Number(number.as_i64()?),
        Value::String(text) => FactValue::Text(text.clone()),
        Value::Array(items) => FactValue::List(
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
        ),
        Value::Object(_) => return None,
    })
}

/// `sensitive`: the present check hides this fact, whatever the file says of it.
fn earlier_text(fact: &EarlierFact, sensitive: bool, text: Text, options: &Options) -> String {
    match &fact.value {
        Ok(FactValue::Missing) => report::plain_text(&FactValue::Missing, text),
        Ok(value) if (fact.sensitive || sensitive) && !options.include_sensitive => {
            report::hidden_text(value, text)
        }
        Ok(value) => report::plain_text(value, text),
        Err(count) => {
            let mask = text("audit.report.hidden");
            count.map_or_else(|| mask.clone(), |count| format!("{mask} ({count})"))
        }
    }
}

// ---- screenshots -------------------------------------------------------------

/// A screenshot a person took of an item, decoded and encoded again: what a
/// program wrote beside the pixels (names, places, times) stays behind. What
/// the pixels themselves show is not looked at.
#[derive(Debug, Clone)]
pub struct Attachment {
    item: &'static str,
    png: Vec<u8>,
    /// Which window GoodGood photographed and when; None for a chosen file.
    window: Option<Window>,
}

#[derive(Debug, Clone)]
struct Window {
    /// `audit.screen.place.<label>`
    label: &'static str,
    taken_at: String,
    /// Shows a part of a longer list.
    partial: bool,
}

impl Attachment {
    pub fn read(item: &str, path: &Path) -> Result<Self, Refusal> {
        let item = catalog::find(item).ok_or(Refusal::UnknownItem)?.id;
        let png = clean_png(&read_file(path, SCREENSHOT_LIMIT)?)?;
        Ok(Self {
            item,
            png,
            window: None,
        })
    }

    /// `taken_at`: local time; UTC is written when absent.
    pub fn of(shot: Shot, taken_at: Option<String>) -> Self {
        let taken_at = taken_at.unwrap_or_else(|| report::utc(shot.taken_at));
        Self {
            item: shot.item,
            png: shot.png,
            window: Some(Window {
                label: shot.label,
                taken_at,
                partial: shot.partial,
            }),
        }
    }

    fn caption(&self, text: Text) -> String {
        match &self.window {
            Some(window) => {
                let place = text(&format!("audit.screen.place.{}", window.label));
                let mut caption = format!(
                    "{} · {place} · {}",
                    text("audit.evidence.windowsScreen"),
                    window.taken_at
                );
                if window.partial {
                    caption.push_str(" · ");
                    caption.push_str(&text("audit.evidence.screenPartial"));
                }
                caption
            }
            None => text("audit.evidence.screenshots"),
        }
    }

    pub fn item(&self) -> &'static str {
        self.item
    }

    /// With the computer, the item and the time on it, when GoodGood
    /// photographed it: of a chosen file nobody can tell where it is from.
    pub fn marked(&self, mark: &Mark, asset: Option<&str>, text: Text) -> Option<Self> {
        let Some(window) = &self.window else {
            return Some(self.clone());
        };
        let png = marked(&self.png, mark, asset, self.item, &window.taken_at, text)?;
        Some(Self {
            png,
            ..self.clone()
        })
    }

    pub fn png(&self) -> &[u8] {
        &self.png
    }
}

fn marked(
    png: &[u8],
    mark: &Mark,
    asset: Option<&str>,
    item: &str,
    at: &str,
    text: Text,
) -> Option<Vec<u8>> {
    let mut parts = vec![mark.host.as_str()];
    parts.extend(asset);
    parts.extend([item, at]);
    mark::draw(png, mark.style, &parts, &text("audit.report.lang"))
}

fn clean_png(bytes: &[u8]) -> Result<Vec<u8>, Refusal> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| Refusal::NotPng)?;
    let (width, height) = reader.info().size();
    if u64::from(width) * u64::from(height) > PIXEL_LIMIT {
        return Err(Refusal::TooLarge);
    }
    let size = reader.output_buffer_size().ok_or(Refusal::TooLarge)?;
    let mut pixels = vec![0; size];
    let frame = reader
        .next_frame(&mut pixels)
        .map_err(|_| Refusal::NotPng)?;
    let pixels = &pixels[..frame.buffer_size()];
    let (color, flat) = match frame.color_type {
        png::ColorType::Rgba => (png::ColorType::Rgb, flatten::<4>(pixels)),
        png::ColorType::GrayscaleAlpha => (png::ColorType::Grayscale, flatten::<2>(pixels)),
        color => (color, pixels.to_vec()),
    };
    encode(frame.width, frame.height, color, &flat).ok_or(Refusal::NotPng)
}

/// Puts the picture on white. Some editors erase by making pixels transparent
/// and leave their colors: what looks removed must not be kept.
fn flatten<const CHANNELS: usize>(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len());
    for pixel in pixels.as_chunks::<CHANNELS>().0 {
        let (alpha, colors) = pixel.split_last().expect("a color and its alpha");
        let alpha = u32::from(*alpha);
        for color in colors {
            let mixed = u32::from(*color) * alpha + 255 * (255 - alpha);
            out.push((mixed / 255) as u8);
        }
    }
    out
}

/// Eight bits a channel.
pub(super) fn encode(
    width: u32,
    height: u32,
    color: png::ColorType,
    pixels: &[u8],
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(pixels).ok()?;
    writer.finish().ok()?;
    Some(out)
}

// ---- the folder --------------------------------------------------------------

pub struct Request<'a> {
    pub report: &'a Report,
    pub before: Option<&'a Earlier>,
    /// Local time of the earlier check; UTC is written when absent.
    pub before_checked_at: Option<String>,
    pub attachments: &'a [Attachment],
    pub history: &'a [HistoryEntry],
    pub options: &'a Options,
    /// Which computer the pictures GoodGood made are of, written on them.
    pub mark: Option<&'a Mark>,
    pub tables: &'a [Table],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub files: usize,
    /// Of `SHA256SUMS.txt`: noted elsewhere, it vouches for all the files.
    pub sha256: String,
}

/// Whether the attachments go with the report, before anything is written.
pub fn check(report: &Report, attachments: &[Attachment]) -> Result<(), Refusal> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(Refusal::TooMany);
    }
    if attachments.iter().map(|one| one.png.len()).sum::<usize>() > TOTAL_LIMIT {
        return Err(Refusal::TooLarge);
    }
    let listed = |one: &Attachment| report.findings.iter().any(|found| found.id == one.item);
    if !attachments.iter().all(listed) {
        return Err(Refusal::UnknownItem);
    }
    Ok(())
}

/// Whether the folder can be written: it is empty, or is not there yet but the
/// one it goes into is. Evidence is never mixed with, or written over, what is
/// there.
pub fn check_folder(folder: &Path) -> io::Result<()> {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = folder
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty());
            match parent {
                Some(parent) if !fs::metadata(parent)?.is_dir() => {
                    Err(io::ErrorKind::NotADirectory.into())
                }
                _ => Ok(()),
            }
        }
        Err(error) => Err(error),
        Ok(found) if found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => {
            Err(io::ErrorKind::InvalidInput.into())
        }
        Ok(found) if !found.is_dir() => Err(io::ErrorKind::AlreadyExists.into()),
        Ok(_) if fs::read_dir(folder)?.next().is_some() => Err(io::ErrorKind::AlreadyExists.into()),
        Ok(_) => Ok(()),
    }
}

fn windows_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    let code = if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    };
    io::Error::from_raw_os_error(code as i32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FolderIdentity {
    volume: u32,
    index: u64,
}

fn folder_identity(file: &File) -> io::Result<FolderIdentity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(windows_error)?;
    Ok(FolderIdentity {
        volume: info.dwVolumeSerialNumber,
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    })
}

/// Opens a directory without following a reparse point at its final component
/// and refuses anything that is not a plain directory. The share mode leaves
/// out delete, so the directory cannot be renamed or replaced while the handle
/// is kept open.
fn open_plain_folder(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(windows_error)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(file)
}

/// A directory the evidence is written into, held open without delete sharing
/// so that a junction or another directory cannot take its place meanwhile.
struct PinnedFolder {
    path: PathBuf,
    _file: File,
    identity: FolderIdentity,
}

impl PinnedFolder {
    fn open(path: &Path) -> io::Result<Self> {
        let file = open_plain_folder(path)?;
        let identity = folder_identity(&file)?;
        Ok(Self {
            path: path.to_owned(),
            _file: file,
            identity,
        })
    }

    /// Confirms that the path still names the same plain directory.
    fn verify(&self) -> io::Result<()> {
        let file = open_plain_folder(&self.path)?;
        if folder_identity(&file)? != self.identity {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        Ok(())
    }
}

/// A report file the caller encoded from the pictures the folder holds, with
/// the name it gets in the folder.
pub struct ReportFile {
    pub name: String,
    pub contents: Vec<u8>,
}

/// Writes the folder. When that fails, what was written is removed again: part
/// of the evidence must not pass for all of it. The three core formats are
/// written, with the pictures in the HTML.
pub fn save(folder: &Path, request: &Request, text: Text) -> io::Result<Saved> {
    save_reports(folder, request, text, |_| Ok(Vec::new()))
}

/// Like `save`, with report files made by `reports` from the pictures the
/// folder holds: the drawn picture of each item and its attachments, in report
/// order, with the marks and name rules applied. An empty answer writes the
/// three core formats instead.
pub fn save_reports<F>(
    folder: &Path,
    request: &Request,
    text: Text,
    reports: F,
) -> io::Result<Saved>
where
    F: FnOnce(&[(String, Vec<u8>)]) -> io::Result<Vec<ReportFile>>,
{
    check(request.report, request.attachments)
        .map_err(|refusal| io::Error::new(io::ErrorKind::InvalidInput, refusal.code()))?;
    check_folder(folder)?;
    check_font(text)?;
    let mut writing = Writing::default();
    writing.folder(folder)?;
    let saved = write_all(folder, request, text, &mut writing, reports);
    if saved.is_err() {
        writing.undo(0);
    }
    saved
}

/// `Unsupported` when no font has the letters of the language, as on a Server
/// Core: pictures of empty boxes would be no evidence.
pub fn check_font(text: Text) -> io::Result<()> {
    if image::has_font(&text("audit.report.lang"), &text("audit.evidence.drawn")) {
        Ok(())
    } else {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// A folder that already holds the check from before the settings are changed,
/// as `before.json`: it cannot be made again afterwards.
pub struct Prepared {
    folder: PathBuf,
    writing: Writing,
}

/// The name of the earlier check in a prepared folder.
pub const BEFORE: &str = "before.json";

pub fn prepare(
    folder: &Path,
    before: &Report,
    text: Text,
    options: &Options,
) -> io::Result<Prepared> {
    check_folder(folder)?;
    check_font(text)?;
    let mut writing = Writing::default();
    writing.folder(folder)?;
    let contents = report::render(Format::Json, before, text, options);
    if let Err(error) = writing.file(folder, BEFORE, contents.as_bytes()) {
        writing.undo(0);
        return Err(error);
    }
    Ok(Prepared {
        folder: folder.to_owned(),
        writing,
    })
}

impl Prepared {
    /// Like `save`, but `before.json` stays when it fails.
    pub fn save(self, request: &Request, text: Text) -> io::Result<Saved> {
        self.save_reports(request, text, |_| Ok(Vec::new()))
    }

    /// Like `save_reports`, but `before.json` stays when it fails.
    pub fn save_reports<F>(mut self, request: &Request, text: Text, reports: F) -> io::Result<Saved>
    where
        F: FnOnce(&[(String, Vec<u8>)]) -> io::Result<Vec<ReportFile>>,
    {
        let saved = write_all(&self.folder, request, text, &mut self.writing, reports);
        if saved.is_err() {
            self.writing.undo(1);
        }
        saved
    }
}

#[derive(Default)]
struct Writing {
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
    /// The lines of `SHA256SUMS.txt`.
    sums: String,
    /// The top folder and child folders, pinned while they are written into.
    pinned: Vec<PinnedFolder>,
}

impl Writing {
    fn verify(&self) -> io::Result<()> {
        for folder in &self.pinned {
            folder.verify()?;
        }
        Ok(())
    }

    fn folder(&mut self, path: &Path) -> io::Result<()> {
        self.verify()?;
        let top = self.pinned.is_empty();
        match fs::create_dir(path) {
            Ok(()) => {
                if top {
                    match PinnedFolder::open(path) {
                        Ok(pinned) => self.pinned.push(pinned),
                        Err(error) => {
                            let _ = fs::remove_dir(path);
                            return Err(error);
                        }
                    }
                }
                self.folders.push(path.to_owned());
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                check_folder(path)?;
                if top {
                    self.pinned.push(PinnedFolder::open(path)?);
                }
            }
            Err(error) => return Err(error),
        }
        if !top {
            self.pinned.push(PinnedFolder::open(path)?);
            // The path still has to resolve to the pinned top folder's tree.
            self.verify()?;
        }
        Ok(())
    }

    /// `name` is relative, with forward slashes.
    fn file(&mut self, folder: &Path, name: &str, contents: &[u8]) -> io::Result<String> {
        self.verify()?;
        let path = folder.join(name);
        report::write_new(&path, contents)?;
        self.files.push(path);
        let hash = sha256(contents).ok_or_else(|| io::Error::other("SHA-256"))?;
        let _ = writeln!(self.sums, "{hash} *{name}");
        Ok(hash)
    }

    /// Removes all but the first `kept` files.
    fn undo(&mut self, kept: usize) {
        // The pinned handles hold the folders against deletion.
        self.pinned.clear();
        for file in self.files.iter().skip(kept) {
            let _ = fs::remove_file(file);
        }
        for folder in self.folders.iter().rev() {
            let _ = fs::remove_dir(folder);
        }
    }
}

fn picture_name(id: &str) -> String {
    format!("images/{id}.png")
}

fn logs_name(id: &str) -> String {
    format!("logs/{id}.csv")
}

fn logs_title() -> String {
    crate::i18n::format("audit.evidence.logs.title", &[("days", &DAYS)])
}

/// The drawn picture of every item, in report order, as the evidence folder
/// writes it: from the values that were read, without the computer mark or an
/// earlier check. None when Windows gives no drawing surface.
pub fn pictures(
    report: &Report,
    text: Text,
    options: &Options,
    history: &[HistoryEntry],
) -> Vec<(String, Vec<u8>)> {
    let request = Request {
        report,
        before: None,
        before_checked_at: None,
        attachments: &[],
        history,
        options,
        mark: None,
        tables: &[],
    };
    report
        .findings
        .iter()
        .filter_map(|finding| {
            let picture = image::draw(&sheet(finding, &request, text))?;
            Some((finding.id.to_owned(), picture))
        })
        .collect()
}

/// The names the attachments get: their own could name a person or a place.
fn attachment_names(attachments: &[Attachment]) -> Vec<String> {
    attachments
        .iter()
        .enumerate()
        .map(|(index, one)| {
            let nth = attachments[..=index]
                .iter()
                .filter(|other| other.item == one.item)
                .count();
            format!("attachments/{}-{nth:02}.png", one.item)
        })
        .collect()
}

struct Drawn<'a> {
    attachments: Cow<'a, [Attachment]>,
    pictures: Vec<(String, Vec<u8>)>,
}

/// The marked attachments and the drawn picture of every item, in report
/// order. None when Windows gives no drawing surface or the mark cannot be
/// drawn.
fn drawn<'a>(request: &'a Request, text: Text) -> io::Result<Drawn<'a>> {
    let undrawn = || io::Error::other("GDI");
    let asset = request.options.asset_id.as_deref();
    let (_, checked_at) = times(request);
    let attachments = match request.mark {
        Some(mark) => Cow::Owned(
            request
                .attachments
                .iter()
                .map(|one| one.marked(mark, asset, text))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(undrawn)?,
        ),
        None => Cow::Borrowed(request.attachments),
    };
    let mut pictures = Vec::with_capacity(request.report.findings.len());
    for finding in &request.report.findings {
        let sheet = sheet(finding, request, text);
        let mut picture = image::draw(&sheet).ok_or_else(undrawn)?;
        if let Some(mark) = request.mark {
            picture =
                marked(&picture, mark, asset, finding.id, &checked_at, text).ok_or_else(undrawn)?;
        }
        pictures.push((finding.id.to_owned(), picture));
    }
    Ok(Drawn {
        attachments,
        pictures,
    })
}

/// The pictures every report format embeds: each item's drawn picture and
/// its attachments, in report order.
fn embedded_pictures(
    report: &Report,
    drawings: &[(String, Vec<u8>)],
    attachments: &[Attachment],
) -> Vec<(String, Vec<u8>)> {
    let mut pictures = Vec::new();
    for finding in &report.findings {
        if let Some((_, picture)) = drawings.iter().find(|(item, _)| item == finding.id) {
            pictures.push((finding.id.to_owned(), picture.clone()));
        }
        for one in attachments.iter().filter(|one| one.item == finding.id) {
            pictures.push((finding.id.to_owned(), one.png.clone()));
        }
    }
    pictures
}

fn report_name_ok(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

fn write_all<F>(
    folder: &Path,
    request: &Request,
    text: Text,
    writing: &mut Writing,
    reports: F,
) -> io::Result<Saved>
where
    F: FnOnce(&[(String, Vec<u8>)]) -> io::Result<Vec<ReportFile>>,
{
    let Drawn {
        attachments,
        pictures: drawings,
    } = drawn(request, text)?;
    // Drawing can take a while; the folders must still be the ones that were
    // checked and pinned before anything is written into them.
    writing.verify()?;
    let request = &Request {
        attachments: attachments.as_ref(),
        before_checked_at: request.before_checked_at.clone(),
        ..*request
    };
    let Request {
        report,
        options,
        history,
        tables,
        attachments,
        ..
    } = *request;
    if tables.iter().any(|table| table.contents.is_ok()) {
        writing.folder(&folder.join("logs"))?;
    }
    for table in tables {
        if let Ok(contents) = &table.contents {
            writing.file(folder, &logs_name(table.item), contents.as_bytes())?;
        }
    }
    writing.folder(&folder.join("images"))?;
    for (finding, (_, picture)) in report.findings.iter().zip(&drawings) {
        writing.file(folder, &picture_name(finding.id), picture)?;
    }
    let names = attachment_names(attachments);
    if !attachments.is_empty() {
        writing.folder(&folder.join("attachments"))?;
    }
    for (one, name) in attachments.iter().zip(&names) {
        writing.file(folder, name, &one.png)?;
    }
    let pictures = embedded_pictures(report, &drawings, attachments);
    let made = reports(&pictures)?;
    if made.is_empty() {
        for (name, format) in [
            ("report.html", Format::Html),
            ("report.csv", Format::Csv),
            ("report.json", Format::Json),
        ] {
            let contents = report::render_with_history_and_pictures(
                format, report, text, options, history, &pictures,
            );
            writing.file(folder, name, contents.as_bytes())?;
        }
    } else {
        for file in &made {
            if !report_name_ok(&file.name) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "report name"));
            }
            writing.file(folder, &file.name, &file.contents)?;
        }
    }
    writing.file(
        folder,
        "evidence.csv",
        sheet_csv(request, &names, text).as_bytes(),
    )?;
    writing.file(
        folder,
        "evidence.html",
        page(request, &names, text).as_bytes(),
    )?;
    let sums = std::mem::take(&mut writing.sums);
    let sha256 = writing.file(folder, "SHA256SUMS.txt", sums.as_bytes())?;
    Ok(Saved {
        files: writing.files.len(),
        sha256,
    })
}

// ---- comparing ---------------------------------------------------------------

/// `audit.evidence.change.<code>`: what became of the item since the earlier
/// check. Says what was read, not what caused it.
fn change(before: Status, now: Status) -> &'static str {
    match (before, now) {
        (Status::Vulnerable, Status::Good) => "fixed",
        (Status::Good, Status::Good) => "kept",
        (_, Status::Good) => "nowGood",
        (Status::Good, Status::Vulnerable) => "worse",
        (_, Status::Vulnerable) => "open",
        (_, Status::NotApplicable) => "notApplicable",
        (_, Status::Manual | Status::Unreadable) => "check",
    }
}

fn change_text(finding: &Finding, request: &Request, text: Text) -> String {
    request
        .before
        .and_then(|before| before.finding(finding.id))
        .map_or_else(String::new, |before| {
            text(&format!(
                "audit.evidence.change.{}",
                change(before.status, finding.status)
            ))
        })
}

fn earlier_status(finding: &EarlierFinding, text: Text) -> String {
    let status = text(&format!(
        "audit.status.{}",
        report::status_code(finding.status)
    ));
    if finding.partial {
        format!("{status} ({})", text("audit.report.partial"))
    } else {
        status
    }
}

fn times(request: &Request) -> (Option<String>, String) {
    let before = request.before.map(|before| {
        request
            .before_checked_at
            .clone()
            .unwrap_or_else(|| report::utc(before.checked_at))
    });
    let now = request
        .options
        .checked_at
        .clone()
        .unwrap_or_else(|| report::utc(request.report.checked_at));
    (before, now)
}

/// The compared values of an item: a label, the earlier value when there is an
/// earlier check, and the present one. A value only one side has leaves the
/// other empty.
fn compared(finding: &Finding, request: &Request, text: Text) -> (Vec<String>, Vec<Vec<String>>) {
    let label = |key: &str| text(&format!("audit.evidence.{key}"));
    let column = |key: &str| text(&format!("audit.report.column.{key}"));
    let (before_at, now_at) = times(request);
    let now = report::evidence(finding, text, request.options);
    let Some((earlier, before_at)) = request.before.zip(before_at) else {
        let mut rows = vec![
            vec![column("checkedAt"), now_at],
            vec![column("status"), report::status_text(finding, text)],
        ];
        rows.extend(now.into_iter().map(|(label, value)| vec![label, value]));
        return (vec![label("value"), label("now")], rows);
    };
    let privilege = |elevated| {
        text(if elevated {
            "audit.report.privilege.administrator"
        } else {
            "audit.report.privilege.standard"
        })
    };
    let found = earlier.finding(finding.id);
    let mut rows = vec![
        vec![column("checkedAt"), before_at, now_at],
        vec![
            column("privilege"),
            privilege(earlier.elevated),
            privilege(request.report.elevated),
        ],
        vec![
            column("status"),
            found.map_or_else(String::new, |found| earlier_status(found, text)),
            report::status_text(finding, text),
        ],
    ];
    let facts = found.map_or(&[][..], |found| &found.facts);
    let mut taken = vec![false; facts.len()];
    for (fact, (label, value)) in finding.facts.iter().zip(now) {
        // An item may have several facts of one name; they pair up in order.
        let earlier = facts
            .iter()
            .enumerate()
            .find(|(index, earlier)| !taken[*index] && earlier.key == fact.key);
        let earlier = earlier.map_or_else(String::new, |(index, earlier)| {
            taken[index] = true;
            earlier_text(earlier, fact.sensitive, text, request.options)
        });
        rows.push(vec![label, earlier, value]);
    }
    for (earlier, _) in facts.iter().zip(taken).filter(|(_, taken)| !taken) {
        rows.push(vec![
            text(&format!("audit.fact.{}", earlier.key)),
            earlier_text(earlier, false, text, request.options),
            String::new(),
        ]);
    }
    (vec![label("value"), label("before"), label("now")], rows)
}

fn history_of<'a>(id: &'a str, request: &'a Request) -> impl Iterator<Item = &'a HistoryEntry> {
    request.history.iter().filter(move |entry| entry.item == id)
}

/// One change this program made, in a line. A change that did not last must not
/// read like one that did.
fn history_line(entry: &HistoryEntry, text: Text) -> String {
    let setting = text(&report::target_key(&entry.target));
    let outcome = report::outcome_text(entry, text);
    if entry.result != "applied" {
        let planned = text("audit.evidence.planned");
        return format!(
            "{setting}: {outcome} ({}: {}, {planned}: {})",
            text("audit.report.column.previousValue"),
            entry.before,
            entry.after
        );
    }
    let mut line = format!("{setting}: {} → {} ({outcome}", entry.before, entry.after);
    if entry.effect.is_some() {
        let _ = write!(line, ", {}", report::effect_text(entry.effect, text));
    }
    line.push(')');
    line
}

// ---- a picture ---------------------------------------------------------------

/// Control and direction-override characters could disguise a name.
fn plain(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '\u{fffd}',
            other if other.is_control() => ' ',
            other => other,
        })
        .collect()
}

fn accent(status: Status) -> u32 {
    match status {
        Status::Good => 0x1a7f37,
        Status::Vulnerable => 0xb42318,
        Status::Manual => 0x9a6700,
        Status::NotApplicable => 0x8c959f,
        Status::Unreadable => 0x57606a,
    }
}

/// What the earlier report says of where it is from.
fn origin_text(origin: &Origin, text: Text) -> String {
    let asset = origin
        .asset_id
        .clone()
        .unwrap_or_else(|| text("audit.unset"));
    format!(
        "{}: {asset}, {}, SHA-256 {}",
        text("audit.report.column.assetId"),
        origin.os,
        origin.sha256
    )
}

fn origin<'a>(request: &'a Request) -> Option<&'a Origin> {
    request.before.and_then(|before| before.origin.as_ref())
}

fn sheet(finding: &Finding, request: &Request, text: Text) -> image::Sheet {
    let report = request.report;
    let label = |key: &str| text(&format!("audit.report.{key}"));
    let short = |value: String| {
        let value = plain(&value);
        match value.char_indices().nth(PICTURE_VALUE) {
            Some((end, _)) => format!("{}… ({})", &value[..end], text("audit.evidence.cut")),
            None => value,
        }
    };
    let mut rows = vec![(label("column.standard"), label("standardName"))];
    if let Some(asset) = &request.options.asset_id {
        rows.push((label("column.assetId"), asset.clone()));
    }
    rows.push((label("os"), report::os_text(report)));
    rows.push((
        label("column.privilege"),
        report::privilege_text(report, text),
    ));
    rows.push((
        label("column.severity"),
        report::severity_text(finding.id, text),
    ));
    rows.push((
        label("column.criterion"),
        text(&report::title_key(finding.id, "criterion")),
    ));
    if finding.reason.is_some() {
        rows.push((label("column.reason"), report::reason_text(finding, text)));
    }
    if let Some(origin) = origin(request) {
        rows.push((
            text("audit.evidence.beforeReport"),
            origin_text(origin, text),
        ));
    }
    if request.before.is_some() {
        rows.push((
            text("audit.evidence.result"),
            change_text(finding, request, text),
        ));
    }
    for entry in history_of(finding.id, request) {
        rows.push((label("history"), history_line(entry, text)));
    }
    let (headers, table) = compared(finding, request, text);
    image::Sheet {
        title: format!(
            "{} {}",
            finding.id,
            text(&report::title_key(finding.id, "title"))
        ),
        notice: text("audit.evidence.drawn"),
        accent: accent(finding.status),
        rows: rows
            .into_iter()
            .map(|(label, value)| (label, short(value)))
            .collect(),
        headers,
        table: table
            .into_iter()
            .map(|row| row.into_iter().map(short).collect())
            .collect(),
        footer: label("disclaimer"),
        language: label("lang"),
    }
}

// ---- the sheet and the page --------------------------------------------------

fn facts_cell(rows: &[Vec<String>], column: usize) -> String {
    rows.iter()
        .filter(|row| !row[column].is_empty())
        .map(|row| format!("{}: {}", row[0], row[column]))
        .collect::<Vec<_>>()
        .join("; ")
}

fn attached<'a>(
    id: &'a str,
    request: &'a Request,
    names: &'a [String],
) -> impl Iterator<Item = (&'a Attachment, &'a String)> {
    request
        .attachments
        .iter()
        .zip(names)
        .filter(move |(one, _)| one.item == id)
}

/// One row per item: the list a reviewer goes through.
fn sheet_csv(request: &Request, names: &[String], text: Text) -> String {
    let column = |key: &str| text(&format!("audit.report.column.{key}"));
    let label = |key: &str| text(&format!("audit.evidence.{key}"));
    let mut out = String::from("\u{feff}");
    let mut headers = vec![
        column("assetId"),
        column("id"),
        column("title"),
        column("severity"),
        column("statusBefore"),
        column("status"),
        label("result"),
        label("before"),
        label("now"),
        column("changes"),
        label("picture"),
        label("screenshots"),
    ];
    if !request.tables.is_empty() {
        headers.push(logs_title());
    }
    report::push_row(&mut out, &headers);
    for finding in &request.report.findings {
        let (headers, rows) = compared(finding, request, text);
        // The status has columns of its own, here and before.
        let status = column("status");
        let facts: Vec<_> = rows.into_iter().filter(|row| row[0] != status).collect();
        let earlier = request
            .before
            .and_then(|before| before.finding(finding.id))
            .map_or_else(String::new, |found| earlier_status(found, text));
        let before = if headers.len() == 3 {
            facts_cell(&facts, 1)
        } else {
            String::new()
        };
        let changes: Vec<_> = history_of(finding.id, request)
            .map(|entry| history_line(entry, text))
            .collect();
        let screenshots: Vec<_> = attached(finding.id, request, names)
            .map(|(_, name)| name.as_str())
            .collect();
        let mut row = vec![
            request.options.asset_id.clone().unwrap_or_default(),
            finding.id.to_owned(),
            text(&report::title_key(finding.id, "title")),
            report::severity_text(finding.id, text),
            earlier,
            report::status_text(finding, text),
            change_text(finding, request, text),
            before,
            facts_cell(&facts, headers.len() - 1),
            changes.join("; "),
            picture_name(finding.id),
            screenshots.join("; "),
        ];
        if !request.tables.is_empty() {
            row.push(logs_cell(finding.id, request, text));
        }
        report::push_row(&mut out, &row);
    }
    out
}

fn logs_cell(id: &str, request: &Request, text: Text) -> String {
    match request.tables.iter().find(|table| table.item == id) {
        None => String::new(),
        Some(table) => match &table.contents {
            Ok(_) => logs_name(table.item),
            Err(failure) => logs_failure(*failure, text),
        },
    }
}

fn logs_failure(failure: Failure, text: Text) -> String {
    let code = match failure {
        Failure::Denied => "denied",
        Failure::Missing => "missing",
        Failure::Query | Failure::Other(_) => "failed",
    };
    text(&format!("audit.evidence.logs.{code}"))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let joined = group
            .iter()
            .fold(0u32, |joined, byte| joined << 8 | u32::from(*byte))
            << (8 * (3 - group.len()));
        for index in 0..4 {
            out.push(if index <= group.len() {
                DIGITS[(joined >> (18 - 6 * index) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn page_logs(out: &mut String, table: &Table, text: Text) {
    let _ = write!(out, "<dt>{}</dt><dd>", escape(&logs_title()));
    match &table.contents {
        Err(failure) => {
            let reason = logs_failure(*failure, text);
            let _ = write!(out, "{}", escape(&reason));
        }
        Ok(_) => {
            let name = logs_name(table.item);
            let count =
                crate::i18n::format("audit.evidence.logs.events", &[("count", &table.events)]);
            let _ = write!(
                out,
                "<a href=\"{}\">{}</a> · {}",
                escape(&name),
                escape(&name),
                escape(&count)
            );
            if table.more {
                let _ = write!(out, " · {}", escape(&text("audit.evidence.logs.partial")));
            }
        }
    }
    out.push_str("</dd>");
}

/// The page holds the screenshots itself, so it can be printed or sent alone.
fn page(request: &Request, names: &[String], text: Text) -> String {
    let report = request.report;
    let label = |key: &str| text(&format!("audit.evidence.{key}"));
    let shared = |key: &str| text(&format!("audit.report.{key}"));
    let (before_at, now_at) = times(request);
    let mut out = String::from("<!doctype html>\n");
    let _ = write!(
        out,
        "<html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{}figure{{margin:8px 0;break-inside:avoid}}img{{max-width:100%;border:1px solid #c9ced6}}</style></head><body>\n<h1>{}</h1>\n<dl>",
        escape(&shared("lang")),
        escape(&label("title")),
        report::STYLE,
        escape(&label("title")),
    );
    report::term(
        &mut out,
        &shared("column.standard"),
        &shared("standardName"),
    );
    if let Some(mark) = request.mark {
        report::term(&mut out, &label("host"), &mark.host);
    }
    if let Some(asset) = &request.options.asset_id {
        report::term(&mut out, &shared("column.assetId"), asset);
    }
    let profile = match report.profile {
        Profile::Server => "profile.server",
        Profile::Pc => "profile.pc",
    };
    report::term(&mut out, &shared("column.profile"), &shared(profile));
    report::term(&mut out, &shared("os"), &report::os_text(report));
    if let Some(at) = &before_at {
        report::term(&mut out, &label("beforeAt"), at);
    }
    if let Some(origin) = origin(request) {
        let origin = origin_text(origin, text);
        report::term(&mut out, &label("beforeReport"), &origin);
    }
    report::term(&mut out, &label("nowAt"), &now_at);
    report::term(
        &mut out,
        &shared("column.privilege"),
        &report::privilege_text(report, text),
    );
    out.push_str("</dl>\n");

    let mut notices = vec![
        shared("disclaimer"),
        shared(if request.options.include_sensitive {
            "sensitiveShown"
        } else {
            "sensitiveHidden"
        }),
        label("drawn"),
        label("integrity"),
    ];
    if request.mark.is_some() {
        notices.push(label("marked"));
    }
    if request.before.is_none() {
        notices.push(label("noBefore"));
    }
    if origin(request).is_some_and(|origin| !origin.matched) {
        notices.push(label("assetUnchecked"));
    }
    if request.attachments.iter().any(|one| one.window.is_some()) {
        notices.push(label("screensTaken"));
    }
    if request.attachments.iter().any(|one| one.window.is_none()) {
        notices.push(label("screenshotsUnchecked"));
    }
    for notice in notices {
        let _ = writeln!(out, "<p class=\"notice\">{}</p>", escape(&notice));
    }

    let _ = writeln!(out, "<h2>{}</h2>", escape(&label("overview")));
    let mut headers = vec![
        shared("column.id"),
        shared("column.title"),
        shared("column.severity"),
    ];
    if request.before.is_some() {
        headers.push(shared("column.statusBefore"));
    }
    headers.push(shared("column.status"));
    if request.before.is_some() {
        headers.push(label("result"));
    }
    headers.push(label("screenshots"));
    let rows: Vec<Vec<String>> = report
        .findings
        .iter()
        .map(|finding| {
            let mut row = vec![
                finding.id.to_owned(),
                text(&report::title_key(finding.id, "title")),
                report::severity_text(finding.id, text),
            ];
            if let Some(before) = request.before {
                let found = before.finding(finding.id);
                row.push(found.map_or_else(String::new, |found| earlier_status(found, text)));
            }
            row.push(report::status_text(finding, text));
            if request.before.is_some() {
                row.push(change_text(finding, request, text));
            }
            row.push(attached(finding.id, request, names).count().to_string());
            row
        })
        .collect();
    report::table(&mut out, &headers, &rows);

    let _ = writeln!(out, "<h2>{}</h2>", escape(&label("items")));
    for finding in &report.findings {
        let _ = write!(
            out,
            "<section class=\"item {}\"><h3>{} {}</h3><dl>",
            report::status_code(finding.status),
            escape(finding.id),
            escape(&text(&report::title_key(finding.id, "title"))),
        );
        report::term(
            &mut out,
            &shared("column.criterion"),
            &text(&report::title_key(finding.id, "criterion")),
        );
        if finding.reason.is_some() {
            let reason = report::reason_text(finding, text);
            report::term(&mut out, &shared("column.reason"), &reason);
        }
        if request.before.is_some() {
            report::term(
                &mut out,
                &label("result"),
                &change_text(finding, request, text),
            );
        }
        for entry in history_of(finding.id, request) {
            report::term(&mut out, &shared("history"), &history_line(entry, text));
        }
        if let Some(table) = request.tables.iter().find(|table| table.item == finding.id) {
            page_logs(&mut out, table, text);
        }
        let picture = picture_name(finding.id);
        let _ = write!(
            out,
            "<dt>{}</dt><dd><a href=\"{picture}\">{picture}</a></dd></dl>",
            escape(&label("picture")),
        );
        let (headers, rows) = compared(finding, request, text);
        report::table(&mut out, &headers, &rows);
        for (one, name) in attached(finding.id, request, names) {
            let _ = write!(
                out,
                "<figure><img alt=\"{name}\" src=\"data:image/png;base64,{}\"><figcaption>{}: {name}</figcaption></figure>",
                base64(&one.png),
                escape(&one.caption(text)),
            );
        }
        out.push_str("</section>\n");
    }
    out.push_str("</body></html>\n");
    out
}

#[cfg(test)]
mod tests;
