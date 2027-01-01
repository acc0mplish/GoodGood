//! hosts file reading, line validation, format-preserving saves and backups.

use super::backup::{self, BackupEntry};
use super::{EditorError, SaveOutcome, decode_hex, encode_hex, now_ms};
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::str::FromStr;

pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_LINE_CHARS: usize = 1024;
const BACKUP_DIR: &str = "hosts";
const BACKUP_PREFIX: &str = "hosts";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Ansi,
}

impl Encoding {
    pub fn key(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Utf8Bom => "utf8Bom",
            Self::Utf16Le => "utf16Le",
            Self::Utf16Be => "utf16Be",
            Self::Ansi => "ansi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostsLine {
    pub text: String,
    pub ending: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsDocument {
    pub path: String,
    pub exists: bool,
    pub encoding: Encoding,
    pub lines: Vec<HostsLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedHosts {
    pub document: HostsDocument,
    pub raw_hex: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsBackup {
    pub existed: bool,
    pub bytes_hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineIssue {
    pub line: usize,
    pub code: String,
    pub severity: Severity,
}

impl LineIssue {
    fn error(line: usize, code: &'static str) -> Self {
        Self {
            line,
            code: code.into(),
            severity: Severity::Error,
        }
    }

    fn warning(line: usize, code: &'static str) -> Self {
        Self {
            line,
            code: code.into(),
            severity: Severity::Warning,
        }
    }
}

pub fn path() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join(r"System32\drivers\etc\hosts")
}

pub fn backup_dir(backup_root: &Path) -> PathBuf {
    backup_root.join(BACKUP_DIR)
}

/// A new document for a file that does not exist yet.
pub fn empty_document(path: &str) -> HostsDocument {
    HostsDocument {
        path: path.to_owned(),
        exists: false,
        encoding: Encoding::Utf8,
        lines: Vec::new(),
    }
}

/// Splits text into lines, keeping each line's original terminator.
pub fn split_lines(text: &str) -> Vec<HostsLine> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let rest = &text[start..];
        let mut split: Option<(usize, &'static str)> = None;
        for (offset, character) in rest.char_indices() {
            if character == '\r' {
                let ending = if rest[offset + 1..].starts_with('\n') {
                    "\r\n"
                } else {
                    "\r"
                };
                split = Some((offset, ending));
                break;
            } else if character == '\n' {
                split = Some((offset, "\n"));
                break;
            }
        }
        match split {
            Some((offset, ending)) => {
                lines.push(HostsLine {
                    text: rest[..offset].to_owned(),
                    ending: ending.to_owned(),
                });
                start += offset + ending.len();
            }
            None => {
                lines.push(HostsLine {
                    text: rest.to_owned(),
                    ending: String::new(),
                });
                start = text.len();
            }
        }
    }
    lines
}

pub fn join_lines(lines: &[HostsLine]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(&line.text);
        out.push_str(&line.ending);
    }
    out
}

/// The line ending new lines use: the most common existing one, or CRLF for a
/// new file.
pub fn dominant_ending(lines: &[HostsLine]) -> &'static str {
    let (mut crlf, mut lf, mut cr) = (0usize, 0usize, 0usize);
    for line in lines {
        match line.ending.as_str() {
            "\r\n" => crlf += 1,
            "\n" => lf += 1,
            "\r" => cr += 1,
            _ => {}
        }
    }
    if lf > crlf && lf >= cr {
        "\n"
    } else if cr > crlf && cr > lf {
        "\r"
    } else {
        "\r\n"
    }
}

/// Inserts an empty line after `after` (or at the end when `None`), keeping a
/// trailing-newline style intact. Returns the inserted index.
pub fn insert_line(lines: &mut Vec<HostsLine>, after: Option<usize>) -> usize {
    let dominant = dominant_ending(lines).to_owned();
    if lines.is_empty() {
        lines.push(HostsLine {
            text: String::new(),
            ending: String::new(),
        });
        return 0;
    }
    let at = after
        .map(|index| index.saturating_add(1).min(lines.len()))
        .unwrap_or(lines.len());
    if at == lines.len() {
        let trailing = lines.last().is_some_and(|line| !line.ending.is_empty());
        if !trailing && let Some(last) = lines.last_mut() {
            last.ending = dominant.clone();
        }
        lines.push(HostsLine {
            text: String::new(),
            ending: if trailing { dominant } else { String::new() },
        });
        lines.len() - 1
    } else {
        let ending = if lines[at].ending.is_empty() {
            dominant
        } else {
            lines[at].ending.clone()
        };
        lines.insert(
            at,
            HostsLine {
                text: String::new(),
                ending,
            },
        );
        at
    }
}

fn decode_ansi(bytes: &[u8]) -> Result<String, EditorError> {
    use windows::Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let needed = unsafe { MultiByteToWideChar(0, flags, bytes, None) };
    if needed <= 0 {
        return Ok(String::new());
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe { MultiByteToWideChar(0, flags, bytes, Some(&mut wide)) };
    if written <= 0 {
        return Err(EditorError::with_os(
            "decodeFailed",
            unsafe { windows::Win32::Foundation::GetLastError() }.0,
        ));
    }
    Ok(String::from_utf16_lossy(&wide[..written as usize]))
}

fn encode_ansi(text: &str) -> Result<Vec<u8>, EditorError> {
    use windows::Win32::Globalization::WideCharToMultiByte;
    let wide: Vec<u16> = text.encode_utf16().collect();
    let needed = unsafe { WideCharToMultiByte(0, 0, &wide, None, None, None) };
    if needed <= 0 {
        if wide.is_empty() {
            return Ok(Vec::new());
        }
        return Err(EditorError::with_os(
            "encodeFailed",
            unsafe { windows::Win32::Foundation::GetLastError() }.0,
        ));
    }
    let mut bytes = vec![0u8; needed as usize];
    let written =
        unsafe { WideCharToMultiByte(0, 0, &wide, Some(bytes.as_mut_slice()), None, None) };
    if written <= 0 {
        return Err(EditorError::with_os(
            "encodeFailed",
            unsafe { windows::Win32::Foundation::GetLastError() }.0,
        ));
    }
    bytes.truncate(written as usize);
    Ok(bytes)
}

/// Decodes the file bytes, recognizing UTF-8 with or without a BOM, UTF-16
/// with a BOM, and the system ANSI code page otherwise.
pub fn decode_bytes(bytes: &[u8]) -> Result<(String, Encoding), EditorError> {
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        let text =
            String::from_utf8(rest.to_vec()).map_err(|_| EditorError::new("decodeFailed"))?;
        return Ok((text, Encoding::Utf8Bom));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if rest.len() % 2 != 0 {
            return Err(EditorError::new("decodeFailed"));
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let text = String::from_utf16(&units).map_err(|_| EditorError::new("decodeFailed"))?;
        return Ok((text, Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if rest.len() % 2 != 0 {
            return Err(EditorError::new("decodeFailed"));
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        let text = String::from_utf16(&units).map_err(|_| EditorError::new("decodeFailed"))?;
        return Ok((text, Encoding::Utf16Be));
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text.to_owned(), Encoding::Utf8)),
        Err(_) => Ok((decode_ansi(bytes)?, Encoding::Ansi)),
    }
}

/// Encodes a document in its original encoding and BOM.
pub fn encode(document: &HostsDocument) -> Result<Vec<u8>, EditorError> {
    for line in &document.lines {
        if !matches!(line.ending.as_str(), "\r\n" | "\n" | "\r" | "") {
            return Err(EditorError::new("invalidDocument"));
        }
    }
    let text = join_lines(&document.lines);
    let mut out = Vec::new();
    match document.encoding {
        Encoding::Utf8 => out.extend_from_slice(text.as_bytes()),
        Encoding::Utf8Bom => {
            out.extend_from_slice(&[0xef, 0xbb, 0xbf]);
            out.extend_from_slice(text.as_bytes());
        }
        Encoding::Utf16Le => {
            out.extend_from_slice(&[0xff, 0xfe]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
        }
        Encoding::Utf16Be => {
            out.extend_from_slice(&[0xfe, 0xff]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
        }
        Encoding::Ansi => out.extend_from_slice(&encode_ansi(&text)?),
    }
    Ok(out)
}

fn valid_hostname(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() {
        return false;
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return false;
        }
    }
    true
}

/// Validates every line. Comment and blank lines pass; malformed addresses,
/// host names, control characters and overly long lines are errors that block
/// saving, while duplicate mappings are warnings.
pub fn validate(lines: &[HostsLine]) -> Vec<LineIssue> {
    let mut issues: Vec<LineIssue> = Vec::new();
    let mut seen_hosts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let mut add = |issue: LineIssue| {
            if !issues
                .iter()
                .any(|existing| existing.line == issue.line && existing.code == issue.code)
            {
                issues.push(issue);
            }
        };
        if line.text.chars().count() > MAX_LINE_CHARS {
            add(LineIssue::error(index, "lineTooLong"));
        }
        if line
            .text
            .chars()
            .any(|character| (character < ' ' && character != '\t') || character == '\x7f')
        {
            add(LineIssue::error(index, "controlCharacter"));
        }
        let code_part = line.text.split('#').next().unwrap_or("");
        let tokens: Vec<&str> = code_part.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        if tokens.len() < 2 {
            add(LineIssue::error(index, "missingHost"));
            continue;
        }
        if Ipv4Addr::from_str(tokens[0]).is_err() && Ipv6Addr::from_str(tokens[0]).is_err() {
            add(LineIssue::error(index, "invalidAddress"));
            continue;
        }
        let mut line_ok = true;
        let mut hosts = Vec::new();
        for host in &tokens[1..] {
            if valid_hostname(host) {
                hosts.push(host.to_lowercase());
            } else {
                line_ok = false;
            }
        }
        if !line_ok {
            add(LineIssue::error(index, "invalidHostname"));
        }
        for host in hosts {
            match seen_hosts.entry(host) {
                std::collections::hash_map::Entry::Occupied(_) => {
                    add(LineIssue::warning(index, "duplicateMapping"));
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(index);
                }
            }
        }
    }
    issues
}

pub fn has_errors(issues: &[LineIssue]) -> bool {
    issues.iter().any(|issue| issue.severity == Severity::Error)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, EditorError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(EditorError::io("readFailed", &error)),
    }
}

fn win32_code(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    }
}

fn write_code(code: u32) -> &'static str {
    match code {
        5 => "accessDenied",
        112 => "diskFull",
        _ => "writeFailed",
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), EditorError> {
    use crate::util::wide;
    use std::io::Write as _;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "hosts".into());
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{name}.goodgood-{}-{sequence}.tmp",
        std::process::id()
    ));
    let write = (|| -> Result<(), EditorError> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| {
                let raw = error.raw_os_error().unwrap_or_default() as u32;
                EditorError::with_os(write_code(raw), raw)
            })?;
        file.write_all(bytes)
            .map_err(|error| EditorError::io("writeFailed", &error))?;
        file.sync_all()
            .map_err(|error| EditorError::io("writeFailed", &error))?;
        drop(file);
        let from = wide(&temp.to_string_lossy());
        let to = wide(&path.to_string_lossy());
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|error| {
            let raw = win32_code(&error);
            EditorError::with_os(write_code(raw), raw)
        })
    })();
    if write.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    write
}

pub fn list_backups(backup_root: &Path) -> Result<Vec<BackupEntry<HostsBackup>>, EditorError> {
    backup::list_backups(&backup_dir(backup_root), BACKUP_PREFIX)
}

pub fn read_backup(
    backup_root: &Path,
    file: &str,
) -> Result<BackupEntry<HostsBackup>, EditorError> {
    backup::read_backup(&backup_dir(backup_root), file)
}

pub fn backup_bytes(payload: &HostsBackup) -> Result<Option<Vec<u8>>, EditorError> {
    if !payload.existed {
        return Ok(None);
    }
    decode_hex(&payload.bytes_hex)
        .map(Some)
        .ok_or_else(|| EditorError::new("invalidBackup"))
}

/// Reads the hosts file without asking for elevation. A missing file is an
/// empty document that a save can create.
pub fn current_bytes() -> Result<Option<Vec<u8>>, EditorError> {
    read_optional(&path())
}

pub fn load() -> Result<LoadedHosts, EditorError> {
    let path = path();
    let raw = read_optional(&path)?;
    let path_text = path.to_string_lossy().into_owned();
    match raw {
        Some(bytes) => {
            if bytes.len() > MAX_FILE_BYTES {
                return Err(EditorError::new("tooLarge"));
            }
            let (text, encoding) = decode_bytes(&bytes)?;
            Ok(LoadedHosts {
                document: HostsDocument {
                    path: path_text,
                    exists: true,
                    encoding,
                    lines: split_lines(&text),
                },
                raw_hex: Some(encode_hex(&bytes)),
            })
        }
        None => Ok(LoadedHosts {
            document: empty_document(&path_text),
            raw_hex: None,
        }),
    }
}

pub fn save_with_path(
    path: &Path,
    document: &HostsDocument,
    expected_raw: Option<&[u8]>,
    overwrite: bool,
    backup_root: &Path,
    now_ms: i64,
) -> Result<SaveOutcome, EditorError> {
    let issues = validate(&document.lines);
    if has_errors(&issues) {
        return Err(EditorError::new("invalidLines"));
    }
    let new_bytes = encode(document)?;
    if new_bytes.len() > MAX_FILE_BYTES {
        return Err(EditorError::new("tooLarge"));
    }
    let current = read_optional(path)?;
    if !overwrite && current.as_deref() != expected_raw {
        return Err(EditorError::new("conflict"));
    }
    if current.as_deref() == Some(new_bytes.as_slice()) {
        return Ok(SaveOutcome::default());
    }
    let directory = backup_dir(backup_root);
    let backup = backup::write_backup(
        &directory,
        BACKUP_PREFIX,
        &HostsBackup {
            existed: current.is_some(),
            bytes_hex: encode_hex(current.as_deref().unwrap_or(&[])),
        },
        now_ms,
    )?;
    atomic_write(path, &new_bytes)?;
    backup::prune(&directory, BACKUP_PREFIX, now_ms);
    Ok(SaveOutcome {
        changed: true,
        backup: Some(backup),
    })
}

pub fn save(
    document: &HostsDocument,
    expected_raw: Option<&[u8]>,
    overwrite: bool,
    backup_root: &Path,
) -> Result<SaveOutcome, EditorError> {
    save_with_path(
        &path(),
        document,
        expected_raw,
        overwrite,
        backup_root,
        now_ms(),
    )
}

pub fn restore_with_path(
    path: &Path,
    backup_root: &Path,
    file: &str,
    now_ms: i64,
) -> Result<SaveOutcome, EditorError> {
    let entry = read_backup(backup_root, file)?;
    let target = backup_bytes(&entry.data)?;
    let current = read_optional(path)?;
    let current_payload = HostsBackup {
        existed: current.is_some(),
        bytes_hex: encode_hex(current.as_deref().unwrap_or(&[])),
    };
    if current == target {
        return Ok(SaveOutcome::default());
    }
    let directory = backup_dir(backup_root);
    let backup = backup::write_backup(&directory, BACKUP_PREFIX, &current_payload, now_ms)?;
    match target {
        Some(bytes) => atomic_write(path, &bytes)?,
        None => match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                let raw = error.raw_os_error().unwrap_or_default() as u32;
                return Err(EditorError::with_os(write_code(raw), raw));
            }
        },
    }
    backup::prune(&directory, BACKUP_PREFIX, now_ms);
    Ok(SaveOutcome {
        changed: true,
        backup: Some(backup),
    })
}

pub fn restore(backup_root: &Path, file: &str) -> Result<SaveOutcome, EditorError> {
    restore_with_path(&path(), backup_root, file, now_ms())
}

#[cfg(test)]
mod tests {
    use super::{
        Encoding, HostsDocument, HostsLine, Severity, backup_bytes, decode_bytes, dominant_ending,
        empty_document, encode, has_errors, insert_line, join_lines, list_backups,
        restore_with_path, save_with_path, split_lines, validate,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "goodgood-editor-hosts-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn doc(lines: &[(&str, &str)], encoding: Encoding) -> HostsDocument {
        HostsDocument {
            path: "hosts".into(),
            exists: true,
            encoding,
            lines: lines
                .iter()
                .map(|(text, ending)| HostsLine {
                    text: (*text).into(),
                    ending: (*ending).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn lines_keep_their_original_endings_and_trailing_newline_state() {
        let text = "# comment\r\n\r\n127.0.0.1 localhost\r\n::1 localhost";
        let lines = split_lines(text);
        assert_eq!(
            lines,
            vec![
                HostsLine {
                    text: "# comment".into(),
                    ending: "\r\n".into()
                },
                HostsLine {
                    text: String::new(),
                    ending: "\r\n".into()
                },
                HostsLine {
                    text: "127.0.0.1 localhost".into(),
                    ending: "\r\n".into()
                },
                HostsLine {
                    text: "::1 localhost".into(),
                    ending: String::new()
                },
            ]
        );
        assert_eq!(join_lines(&lines), text);
        assert_eq!(dominant_ending(&lines), "\r\n");
        let mixed = split_lines("a\nb\nc\r\n");
        assert_eq!(dominant_ending(&mixed), "\n");
        assert_eq!(
            split_lines("a\n\n"),
            vec![
                HostsLine {
                    text: "a".into(),
                    ending: "\n".into()
                },
                HostsLine {
                    text: String::new(),
                    ending: "\n".into()
                },
            ]
        );
    }

    #[test]
    fn encodings_and_bom_round_trip_exactly() {
        let text = "# hosts\r\n127.0.0.1 localhost\r\n";
        for (encoding, bytes) in [
            (Encoding::Utf8, text.as_bytes().to_vec()),
            (
                Encoding::Utf8Bom,
                [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat(),
            ),
            (
                Encoding::Utf16Le,
                [
                    &[0xff, 0xfe][..],
                    &text
                        .encode_utf16()
                        .flat_map(u16::to_le_bytes)
                        .collect::<Vec<_>>()[..],
                ]
                .concat(),
            ),
            (
                Encoding::Utf16Be,
                [
                    &[0xfe, 0xff][..],
                    &text
                        .encode_utf16()
                        .flat_map(u16::to_be_bytes)
                        .collect::<Vec<_>>()[..],
                ]
                .concat(),
            ),
        ] {
            let (decoded, detected) = decode_bytes(&bytes).expect("decode");
            assert_eq!(detected, encoding);
            assert_eq!(decoded, text);
            let document = HostsDocument {
                path: "hosts".into(),
                exists: true,
                encoding,
                lines: split_lines(&decoded),
            };
            assert_eq!(encode(&document).expect("encode"), bytes);
        }
    }

    #[test]
    fn valid_lines_pass_and_bad_lines_are_explained() {
        let lines = vec![
            HostsLine {
                text: "# comment".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: String::new(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "127.0.0.1 localhost".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "::1 ip6-localhost".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "10.0.0.1 example.com # inline".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "999.1.1.1 bad".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "10.0.0.2 -bad.example".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "10.0.0.3".into(),
                ending: "\n".into(),
            },
            HostsLine {
                text: "10.0.0.4 example.com".into(),
                ending: "\n".into(),
            },
        ];
        let issues = validate(&lines);
        let at = |line: usize, code: &str| {
            issues
                .iter()
                .any(|issue| issue.line == line && issue.code == code)
        };
        assert!(!issues.iter().any(|issue| issue.line < 4));
        assert!(at(5, "invalidAddress"));
        assert!(at(6, "invalidHostname"));
        assert!(at(7, "missingHost"));
        assert!(at(8, "duplicateMapping"));
        let duplicate = issues
            .iter()
            .find(|issue| issue.line == 8 && issue.code == "duplicateMapping")
            .unwrap();
        assert_eq!(duplicate.severity, Severity::Warning);
        assert!(has_errors(&issues));
        let long = vec![HostsLine {
            text: "x".repeat(super::MAX_LINE_CHARS + 1),
            ending: String::new(),
        }];
        assert!(
            validate(&long)
                .iter()
                .any(|issue| issue.code == "lineTooLong")
        );
    }

    #[test]
    fn inserting_lines_keeps_the_files_line_ending_style() {
        let mut lines = split_lines("a\r\nb");
        let at = insert_line(&mut lines, Some(1));
        assert_eq!(at, 2);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].text, "b");
        assert_eq!(lines[1].ending, "\r\n");
        assert_eq!(lines[2].text, "");
        assert_eq!(lines[2].ending, "");
        let at = insert_line(&mut lines, None);
        assert_eq!(at, 3);
        assert_eq!(lines.len(), 4);
        // The file without a trailing newline keeps that style for its end.
        assert_eq!(join_lines(&lines), "a\r\nb\r\n\r\n");
        let mut lf = split_lines("a\nb\n");
        insert_line(&mut lf, Some(0));
        assert_eq!(join_lines(&lf), "a\n\nb\n");
        // Appending to a file that ended with a newline keeps that style.
        let at = insert_line(&mut lf, None);
        assert_eq!(at, 3);
        assert_eq!(join_lines(&lf), "a\n\nb\n\n");
    }

    #[test]
    fn save_is_atomic_backs_up_and_detects_external_changes() {
        let scratch = Scratch::new("save");
        let target = scratch.0.join("hosts");
        let backup_root = scratch.0.join("backups");
        let original = b"# hosts\r\n127.0.0.1 localhost\r\n";
        std::fs::write(&target, original).unwrap();
        let document = doc(
            &[
                ("# hosts", "\r\n"),
                ("127.0.0.1 localhost", "\r\n"),
                ("10.0.0.5 intranet.example", "\r\n"),
            ],
            Encoding::Utf8,
        );
        let outcome = save_with_path(
            &target,
            &document,
            Some(original),
            false,
            &backup_root,
            1_700_000_000_000,
        )
        .expect("save");
        assert!(outcome.changed);
        assert!(outcome.backup.is_some());
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"# hosts\r\n127.0.0.1 localhost\r\n10.0.0.5 intranet.example\r\n"
        );
        // The backup holds the old bytes exactly.
        let backups = list_backups(&backup_root).expect("list");
        assert_eq!(backups.len(), 1);
        assert_eq!(
            backup_bytes(&backups[0].data).unwrap().as_deref(),
            Some(original.as_slice())
        );
        // Someone else changed the file: saving without overwrite is refused.
        std::fs::write(&target, b"# changed elsewhere\r\n").unwrap();
        let error = save_with_path(
            &target,
            &document,
            Some(original),
            false,
            &backup_root,
            1_700_000_001_000,
        )
        .unwrap_err();
        assert_eq!(error.code, "conflict");
        assert_eq!(std::fs::read(&target).unwrap(), b"# changed elsewhere\r\n");
        // Overwriting is explicit.
        let outcome = save_with_path(
            &target,
            &document,
            Some(original),
            true,
            &backup_root,
            1_700_000_002_000,
        )
        .expect("overwrite");
        assert!(outcome.changed);
    }

    #[test]
    fn restore_puts_the_exact_previous_bytes_back() {
        let scratch = Scratch::new("restore");
        let target = scratch.0.join("hosts");
        let backup_root = scratch.0.join("backups");
        let original = b"# hosts\r\n127.0.0.1 localhost\r\n";
        std::fs::write(&target, original).unwrap();
        let document = doc(&[("127.0.0.1 localhost", "\n")], Encoding::Utf16Le);
        let saved = save_with_path(
            &target,
            &document,
            Some(original),
            false,
            &backup_root,
            1_700_000_000_000,
        )
        .expect("save");
        let backup = saved.backup.unwrap();
        assert!(std::fs::read(&target).unwrap().starts_with(&[0xff, 0xfe]));
        let restored =
            restore_with_path(&target, &backup_root, &backup, 1_700_000_010_000).expect("restore");
        assert!(restored.changed);
        assert_eq!(std::fs::read(&target).unwrap(), original);
        assert_eq!(list_backups(&backup_root).unwrap().len(), 2);
        // Restoring a backup of a missing file removes the created file.
        std::fs::remove_file(&target).unwrap();
        let _ = empty_document("hosts");
        let created = save_with_path(
            &target,
            &doc(&[("127.0.0.1 localhost", "")], Encoding::Utf8),
            None,
            false,
            &backup_root,
            1_700_000_020_000,
        )
        .expect("create");
        let created_backup = created.backup.unwrap();
        assert!(target.exists());
        restore_with_path(&target, &backup_root, &created_backup, 1_700_000_030_000)
            .expect("restore missing");
        assert!(!target.exists());
    }
}
