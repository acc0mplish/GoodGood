//! Finds the lines of a log file and decodes the ones asked for.
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

const BUF: usize = 1024 * 1024;
const HEAD: usize = 64 * 1024;
const PREFIX: usize = 1024;
const LINE_MAX: usize = 64 * 1024;
const TOTAL_MAX: usize = 16 * 1024 * 1024;
const LINES_MAX: usize = 20_000;
pub const MOST: usize = 5_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Cp949,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Growth {
    Same,
    Added(usize),
    Replaced,
}

pub struct Index {
    path: PathBuf,
    encoding: Encoding,
    starts: Vec<u64>,
    end: u64,
    limit: u64,
    partial: bool,
    head: Vec<u8>,
    tail: Vec<u8>,
    cut: bool,
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

fn detect(file: &mut File, cancel: &AtomicBool) -> io::Result<(Encoding, u64)> {
    check(cancel)?;
    let mut head = Vec::new();
    file.by_ref().take(HEAD as u64).read_to_end(&mut head)?;
    let parsed = std::str::from_utf8(&head).err();
    let utf8 = parsed.is_none_or(|error| error.error_len().is_none());
    Ok(match head.as_slice() {
        [0xFF, 0xFE, ..] => (Encoding::Utf16Le, 2),
        [0xFE, 0xFF, ..] => (Encoding::Utf16Be, 2),
        [0xEF, 0xBB, 0xBF, ..] => (Encoding::Utf8, 3),
        _ if utf8 => (Encoding::Utf8, 0),
        _ => (Encoding::Cp949, 0),
    })
}

fn scan_chunk(
    encoding: Encoding,
    chunk: &[u8],
    base: u64,
    starts: &mut Vec<u64>,
    most: usize,
) -> bool {
    if matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be) {
        let little_endian = encoding == Encoding::Utf16Le;
        for (index, pair) in chunk.as_chunks::<2>().0.iter().enumerate() {
            if matches!(
                (*pair, little_endian),
                ([0x0A, 0x00], true) | ([0x00, 0x0A], false)
            ) {
                starts.push(base + index as u64 * 2 + 2);
                if starts.len() > most {
                    return true;
                }
            }
        }
    } else {
        for (index, &byte) in chunk.iter().enumerate() {
            if byte == b'\n' {
                starts.push(base + index as u64 + 1);
                if starts.len() > most {
                    return true;
                }
            }
        }
    }
    false
}

fn scan_until(
    file: &mut File,
    encoding: Encoding,
    at: u64,
    len: u64,
    starts: &mut Vec<u64>,
    cancel: &AtomicBool,
    most: usize,
) -> io::Result<bool> {
    file.seek(SeekFrom::Start(at))?;
    let mut buf = vec![0u8; BUF];
    let mut pos = at;
    let utf16 = matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be);
    while pos < len {
        check(cancel)?;
        let take = ((len - pos).min(BUF as u64) as usize) & if utf16 { !1 } else { !0 };
        if take == 0 {
            break;
        }
        let chunk = buf.get_mut(..take).unwrap_or_default();
        file.read_exact(chunk)?;
        if scan_chunk(encoding, chunk, pos, starts, most) {
            return Ok(true);
        }
        pos += take as u64;
    }
    Ok(false)
}

fn scan(
    file: &mut File,
    encoding: Encoding,
    at: u64,
    len: u64,
    starts: &mut Vec<u64>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    scan_until(file, encoding, at, len, starts, cancel, usize::MAX)?;
    Ok(())
}

fn normalize(starts: &mut Vec<u64>, end: u64) -> bool {
    if starts.last() == Some(&end) {
        starts.pop();
        return false;
    }
    !starts.is_empty()
}

fn cp949(bytes: &[u8]) -> String {
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    // SAFETY: the input slice is valid for reads and a null output queries the size.
    let needed = unsafe { MultiByteToWideChar(949, flags, bytes, None) };
    let mut wide = vec![0u16; needed.max(0) as usize];
    // SAFETY: wide holds needed writable u16 slots matching the queried length.
    let written = unsafe { MultiByteToWideChar(949, flags, bytes, Some(&mut wide)) };
    String::from_utf16_lossy(wide.get(..written.max(0) as usize).unwrap_or(&[]))
}

fn read_prefix(file: &mut File, len: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(len.min(PREFIX as u64))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn read_tail(file: &mut File, end: u64) -> io::Result<Vec<u8>> {
    let len = end.min(PREFIX as u64);
    file.seek(SeekFrom::Start(end - len))?;
    let mut bytes = Vec::new();
    file.by_ref().take(len).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn build(file: &mut File, path: &Path, cancel: &AtomicBool, most: usize) -> io::Result<Index> {
    let most = most.max(1);
    file.seek(SeekFrom::Start(0))?;
    let len = file.metadata()?.len();
    let head = read_prefix(file, len)?;
    file.seek(SeekFrom::Start(0))?;
    let (encoding, start) = detect(file, cancel)?;
    let mut starts = vec![start];
    let capped = scan_until(file, encoding, start, len, &mut starts, cancel, most)?;
    let mut cut = false;
    let mut limit = len;
    if capped
        && let Some(&extra) = starts.get(most)
        && extra < len
    {
        cut = true;
        limit = extra;
        starts.truncate(most);
    }
    let partial = if cut {
        false
    } else {
        normalize(&mut starts, len)
    };
    let tail = read_tail(file, len)?;
    Ok(Index {
        path: path.to_path_buf(),
        encoding,
        starts,
        end: len,
        limit,
        partial,
        head,
        tail,
        cut,
    })
}

impl Index {
    pub fn open(path: &Path, cancel: &AtomicBool) -> io::Result<Index> {
        build(&mut File::open(path)?, path, cancel, MOST)
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    pub fn cut(&self) -> bool {
        self.cut
    }

    /// Returns at most `LINES_MAX` (20,000) decoded lines from `range`.
    pub fn lines(&self, range: Range<usize>) -> io::Result<Vec<String>> {
        let start = range.start.min(self.len());
        let end = range
            .end
            .min(self.len())
            .min(start.saturating_add(LINES_MAX));
        if start >= end {
            return Ok(Vec::new());
        }
        let mut reader = BufReader::new(File::open(&self.path)?);
        let mut pos = 0u64;
        let mut out = Vec::new();
        let mut total = 0usize;
        for index in start..end {
            let Some(&line_start) = self.starts.get(index) else {
                break;
            };
            let line_end = self.starts.get(index + 1).copied().unwrap_or(self.limit);
            let delta = line_start.saturating_sub(pos);
            if let Ok(offset) = i64::try_from(delta) {
                reader.seek_relative(offset)?;
            } else {
                reader.seek(SeekFrom::Start(line_start))?;
            }
            let len = line_end.saturating_sub(line_start).min(LINE_MAX as u64) as usize;
            let mut raw = vec![0u8; len];
            reader.read_exact(&mut raw)?;
            pos = line_start + len as u64;
            let line = self.decode(&raw);
            total += line.len();
            if total > TOTAL_MAX {
                break;
            }
            out.push(line);
        }
        Ok(out)
    }

    pub fn refresh(&mut self, cancel: &AtomicBool) -> io::Result<Growth> {
        let mut file = File::open(&self.path)?;
        let len = file.metadata()?.len();
        let current = read_prefix(&mut file, len)?;
        if !current.starts_with(&self.head) {
            *self = build(&mut file, &self.path, cancel, MOST)?;
            return Ok(Growth::Replaced);
        }
        if len < self.end {
            *self = build(&mut file, &self.path, cancel, MOST)?;
            return Ok(Growth::Replaced);
        }
        if read_tail(&mut file, self.end)? != self.tail {
            *self = build(&mut file, &self.path, cancel, MOST)?;
            return Ok(Growth::Replaced);
        }
        if len == self.end || self.cut {
            return Ok(Growth::Same);
        }
        if self.end <= 3 {
            let old = self.starts.len();
            let rebuilt = build(&mut file, &self.path, cancel, MOST)?;
            let added = rebuilt.starts.len().saturating_sub(old);
            *self = rebuilt;
            return Ok(Growth::Added(added));
        }
        if self.encoding == Encoding::Utf8 && self.end < HEAD as u64 {
            file.seek(SeekFrom::Start(0))?;
            let (encoding, _) = detect(&mut file, cancel)?;
            if encoding != Encoding::Utf8 {
                *self = build(&mut file, &self.path, cancel, MOST)?;
                return Ok(Growth::Replaced);
            }
        }
        let old = self.starts.len();
        if !self.partial {
            self.starts.push(self.end);
        }
        let utf16 = matches!(self.encoding, Encoding::Utf16Le | Encoding::Utf16Be);
        let from = self.end - u64::from(self.partial && utf16 && self.end % 2 == 1);
        if let Err(error) = scan(
            &mut file,
            self.encoding,
            from,
            len,
            &mut self.starts,
            cancel,
        ) {
            self.starts.truncate(old);
            return Err(error);
        }
        self.end = len;
        self.limit = len;
        self.partial = normalize(&mut self.starts, len);
        self.head = current;
        self.tail = read_tail(&mut file, len)?;
        Ok(Growth::Added(self.starts.len().saturating_sub(old)))
    }

    fn decode(&self, bytes: &[u8]) -> String {
        let text: String = match self.encoding {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Cp949 => cp949(bytes),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let little_endian = self.encoding == Encoding::Utf16Le;
                let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
                    let value = u16::from_le_bytes(*pair);
                    if little_endian {
                        value
                    } else {
                        value.swap_bytes()
                    }
                });
                String::from_utf16_lossy(&units.collect::<Vec<_>>())
            }
        };
        let text = text.strip_suffix('\n').unwrap_or(&text);
        text.strip_suffix('\r').unwrap_or(text).to_owned()
    }
}
#[cfg(test)]
mod tests {
    use super::{BUF, Encoding, Growth, Index, PREFIX, build, scan};
    use std::fs::{self, File, OpenOptions};
    use std::{io::Write, path::PathBuf, sync::atomic::AtomicBool};

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("gg-ti-{}-{name}", std::process::id()));
            let _ = fs::remove_file(&path);
            Temp(path)
        }

        fn put(&self, bytes: &[u8]) {
            fs::write(&self.0, bytes).unwrap();
        }

        fn add(&self, bytes: &[u8]) {
            OpenOptions::new()
                .append(true)
                .open(&self.0)
                .unwrap()
                .write_all(bytes)
                .unwrap();
        }

        fn idx(&self) -> Index {
            Index::open(&self.0, &AtomicBool::new(false)).unwrap()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn utf16_le_with_bom(text: &str) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    }

    fn check_single_line(temp: &Temp, data: &[u8], encoding: Encoding, line: &str) {
        temp.put(data);
        let index = temp.idx();
        assert_eq!(index.encoding(), encoding);
        assert_eq!(index.lines(0..1).unwrap(), [line.to_string()]);
    }

    #[test]
    fn lines_and_encodings() {
        let temp = Temp::new("lines");
        temp.put(b"a\r\nb\n");
        let index = temp.idx();
        assert_eq!(index.len(), 2);
        assert_eq!(index.lines(0..2).unwrap(), ["a", "b"]);
        assert_eq!(index.lines(1..9).unwrap(), ["b"]);
        assert!(index.lines(9..10).unwrap().is_empty());
        temp.put(b"a\nb");
        assert_eq!(temp.idx().lines(0..2).unwrap(), ["a", "b"]);
        temp.put(b"");
        assert!(temp.idx().is_empty());
        check_single_line(
            &temp,
            &[0xEF, 0xBB, 0xBF, b'h', b'i', b'\n'],
            Encoding::Utf8,
            "hi",
        );
        let little = utf16_le_with_bom("가나\r\n");
        check_single_line(&temp, &little, Encoding::Utf16Le, "가나");
        let mut big = vec![0xFE, 0xFF];
        big.extend("가나\n".encode_utf16().flat_map(u16::to_be_bytes));
        check_single_line(&temp, &big, Encoding::Utf16Be, "가나");
        check_single_line(&temp, &[0xB0, 0xA1, 0xB3, 0xAA], Encoding::Cp949, "가나");
    }

    #[test]
    fn large_file() {
        let temp = Temp::new("large");
        let mut data = Vec::new();
        for number in 0..200_000 {
            data.extend_from_slice(format!("line{number:06}\n").as_bytes());
        }
        data.extend_from_slice(b"last");
        temp.put(&data);
        let index = temp.idx();
        assert_eq!(index.len(), 200_001);
        assert_eq!(index.lines(200_000..200_001).unwrap(), ["last"]);
    }

    #[test]
    fn refresh_and_cancel() {
        let temp = Temp::new("refresh");
        temp.put(b"a\nb");
        let mut index = temp.idx();
        let running = AtomicBool::new(false);
        assert_eq!(index.refresh(&running).unwrap(), Growth::Same);
        temp.add(b"c\nd\n");
        assert_eq!(index.refresh(&running).unwrap(), Growth::Added(1));
        assert_eq!(index.len(), 3);
        assert_eq!(index.lines(1..3).unwrap(), ["bc", "d"]);
        temp.put(b"x\n");
        assert_eq!(index.refresh(&running).unwrap(), Growth::Replaced);
        assert_eq!(index.lines(0..1).unwrap(), ["x"]);
        let cancelled = AtomicBool::new(true);
        let open_err = Index::open(&temp.0, &cancelled).err().unwrap();
        assert_eq!(open_err.kind(), std::io::ErrorKind::Interrupted);
        temp.add(b"y\n");
        let refresh_err = index.refresh(&cancelled).err().unwrap();
        assert_eq!(refresh_err.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(index.len(), 1);
    }

    #[test]
    fn larger_replaced_file_is_detected() {
        let temp = Temp::new("larger-replaced");
        temp.put(b"old line\n");
        let mut index = temp.idx();
        temp.put(b"new line\nsecond line\n");
        let growth = index.refresh(&AtomicBool::new(false)).unwrap();
        assert_eq!(growth, Growth::Replaced);
        assert_eq!(index.len(), 2);
        assert_eq!(index.lines(0..1).unwrap(), ["new line"]);
    }

    #[test]
    fn same_size_replaced_file_is_detected() {
        let temp = Temp::new("same-size-replaced");
        temp.put(b"aaa\nbbb\n");
        let mut index = temp.idx();
        temp.put(b"xxx\nyyy\n");
        let growth = index.refresh(&AtomicBool::new(false)).unwrap();
        assert_eq!(growth, Growth::Replaced);
        assert_eq!(index.lines(0..2).unwrap(), ["xxx", "yyy"]);
    }

    #[test]
    fn grown_file_redetects_cp949() {
        let temp = Temp::new("redetect-cp949");
        temp.put(b"ascii line\n");
        let mut index = temp.idx();
        assert_eq!(index.encoding(), Encoding::Utf8);
        temp.add(&[0xB0, 0xA1, 0xB3, 0xAA, b'\n']);
        let growth = index.refresh(&AtomicBool::new(false)).unwrap();
        assert_eq!(growth, Growth::Replaced);
        assert_eq!(index.encoding(), Encoding::Cp949);
        assert_eq!(index.len(), 2);
        assert_eq!(index.lines(0..2).unwrap(), ["ascii line", "가나"]);
    }

    #[test]
    fn empty_file_refreshes_as_utf16() {
        let temp = Temp::new("empty-utf16");
        temp.put(b"");
        let mut index = temp.idx();
        assert!(index.is_empty());
        temp.put(&utf16_le_with_bom("가나\n"));
        let growth = index.refresh(&AtomicBool::new(false)).unwrap();
        assert_eq!(growth, Growth::Added(1));
        assert_eq!(index.encoding(), Encoding::Utf16Le);
        assert_eq!(index.lines(0..1).unwrap(), ["가나"]);
    }

    #[test]
    fn appended_lines_match_fresh_index() {
        let temp = Temp::new("append-fresh");
        temp.put(b"one\ntwo\n");
        let mut index = temp.idx();
        temp.add(b"three\nfour\n");
        let growth = index.refresh(&AtomicBool::new(false)).unwrap();
        assert_eq!(growth, Growth::Added(2));
        let fresh = temp.idx();
        assert_eq!(index.len(), fresh.len());
        assert_eq!(
            index.lines(0..index.len()).unwrap(),
            fresh.lines(0..fresh.len()).unwrap()
        );
    }

    #[test]
    fn many_blank_lines_are_capped() {
        let temp = Temp::new("blank-cap");
        temp.put(&vec![b'\n'; 25_000]);
        let index = temp.idx();
        assert_eq!(index.len(), 25_000);
        let lines = index.lines(0..25_000).unwrap();
        assert_eq!(lines.len(), 20_000);
        assert!(lines.iter().all(|line| line.is_empty()));
    }

    #[test]
    fn long_line_is_truncated_without_losing_next_line() {
        let temp = Temp::new("long-line");
        let mut data = vec![b'a'; 3 * 1024 * 1024];
        data.extend_from_slice(b"\ntail\n");
        temp.put(&data);
        let lines = temp.idx().lines(0..2).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "a".repeat(64 * 1024));
        assert_eq!(lines[1], "tail");
    }

    #[test]
    fn utf16_newline_at_buffer_boundary_is_counted() {
        let temp = Temp::new("utf16-boundary");
        let mut data = vec![0xFF, 0xFE];
        for _ in 0..(BUF / 2 - 1) {
            data.extend_from_slice(&[b'a', 0]);
        }
        data.extend_from_slice(&[b'\n', 0]);
        data.extend_from_slice(&[b'b', 0, b'\n', 0]);
        temp.put(&data);
        let index = temp.idx();
        assert_eq!(index.encoding(), Encoding::Utf16Le);
        assert_eq!(index.len(), 2);
        assert_eq!(index.lines(1..2).unwrap(), ["b"]);
    }

    #[test]
    fn line_count_is_capped() {
        let temp = Temp::new("cap");
        let running = AtomicBool::new(false);
        temp.put(b"a\nb\n");
        let mut file = File::open(&temp.0).unwrap();
        let exact = build(&mut file, &temp.0, &running, 2).unwrap();
        assert!(!exact.cut());
        assert_eq!(exact.len(), 2);
        temp.put(b"a\nb\nc\nd\n");
        let mut file = File::open(&temp.0).unwrap();
        let mut index = build(&mut file, &temp.0, &running, 2).unwrap();
        assert!(index.cut());
        assert_eq!(index.len(), 2);
        assert_eq!(index.lines(0..2).unwrap(), ["a", "b"]);
        assert_eq!(index.refresh(&running).unwrap(), Growth::Same);
        temp.put(b"x\ny\nz\nw\n");
        assert_eq!(index.refresh(&running).unwrap(), Growth::Replaced);
        assert_eq!(index.lines(0..2).unwrap(), ["x", "y"]);
    }

    #[test]
    fn same_head_different_tail_is_replaced() {
        let temp = Temp::new("tail-replaced");
        let mut original = vec![b'a'; PREFIX];
        original.push(b'\n');
        original.extend_from_slice(&b"bbbbbbbbbbbbbbbbbbbbbbbbb\n".repeat(40));
        temp.put(&original);
        let running = AtomicBool::new(false);
        let mut index = temp.idx();
        assert_eq!(index.refresh(&running).unwrap(), Growth::Same);
        temp.add(b"appended\n");
        assert_eq!(index.refresh(&running).unwrap(), Growth::Added(1));
        let mut replaced = vec![b'a'; PREFIX];
        replaced.push(b'\n');
        replaced.extend_from_slice(&b"ccccccccccccccccccccccccc\n".repeat(50));
        temp.put(&replaced);
        assert_eq!(index.refresh(&running).unwrap(), Growth::Replaced);
    }

    #[test]
    fn appending_to_partial_line_is_added() {
        let temp = Temp::new("partial-append");
        let mut original = vec![b'a'; PREFIX];
        original.extend_from_slice(b"\npartial");
        temp.put(&original);
        let mut index = temp.idx();
        temp.add(b" tail\nnext\n");
        let growth = index.refresh(&AtomicBool::new(false)).unwrap();
        assert_eq!(growth, Growth::Added(1));
        let fresh = temp.idx();
        assert_eq!(index.len(), fresh.len());
        assert_eq!(
            index.lines(0..index.len()).unwrap(),
            fresh.lines(0..fresh.len()).unwrap()
        );
    }

    #[test]
    fn scan_stops_at_given_length() {
        let temp = Temp::new("scan-len");
        temp.put(b"a\nb\nc\n");
        let mut file = File::open(&temp.0).unwrap();
        let mut starts = vec![0];
        let cancel = AtomicBool::new(false);
        scan(&mut file, Encoding::Utf8, 0, 2, &mut starts, &cancel).unwrap();
        assert_eq!(starts, [0, 2]);
        let error = scan(&mut file, Encoding::Utf8, 0, 100, &mut starts, &cancel).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    }
}
