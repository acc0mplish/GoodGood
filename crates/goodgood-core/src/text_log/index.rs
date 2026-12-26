//! Finds the lines of a log file and decodes the ones asked for.
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
const BUF: usize = 1024 * 1024;
const HEAD: usize = 64 * 1024;
const LINE_MAX: usize = 64 * 1024;
const TOTAL_MAX: usize = 16 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[rustfmt::skip]
pub enum Encoding { Utf8, Utf16Le, Utf16Be, Cp949 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[rustfmt::skip]
pub enum Growth { Same, Added(usize), Replaced }
#[rustfmt::skip]
pub struct Index { path: PathBuf, encoding: Encoding, starts: Vec<u64>, end: u64, partial: bool }
#[rustfmt::skip]
fn check(c: &AtomicBool) -> io::Result<()> { if c.load(Ordering::Relaxed) { Err(io::ErrorKind::Interrupted.into()) } else { Ok(()) } }
fn detect(file: &mut File, cancel: &AtomicBool) -> io::Result<(Encoding, u64)> {
    check(cancel)?;
    let mut head = Vec::new();
    file.by_ref().take(HEAD as u64).read_to_end(&mut head)?;
    let parsed = std::str::from_utf8(&head).err();
    let utf8 = parsed.is_none_or(|e| e.error_len().is_none());
    Ok(match head.as_slice() {
        [0xFF, 0xFE, ..] => (Encoding::Utf16Le, 2),
        [0xFE, 0xFF, ..] => (Encoding::Utf16Be, 2),
        [0xEF, 0xBB, 0xBF, ..] => (Encoding::Utf8, 3),
        _ if utf8 => (Encoding::Utf8, 0),
        _ => (Encoding::Cp949, 0),
    })
}
fn scan_chunk(e: Encoding, chunk: &[u8], base: u64, starts: &mut Vec<u64>) {
    if matches!(e, Encoding::Utf16Le | Encoding::Utf16Be) {
        let le = e == Encoding::Utf16Le;
        for (i, p) in chunk.as_chunks::<2>().0.iter().enumerate() {
            if matches!((*p, le), ([0x0A, 0x00], true) | ([0x00, 0x0A], false)) {
                starts.push(base + i as u64 * 2 + 2);
            }
        }
    } else {
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'\n' {
                starts.push(base + i as u64 + 1);
            }
        }
    }
}
fn scan(f: &mut File, e: Encoding, at: u64, s: &mut Vec<u64>, c: &AtomicBool) -> io::Result<()> {
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(at))?;
    let mut buf = vec![0u8; BUF];
    let mut pos = at;
    let utf16 = matches!(e, Encoding::Utf16Le | Encoding::Utf16Be);
    while pos < len {
        check(c)?;
        let take = ((len - pos).min(BUF as u64) as usize) & if utf16 { !1 } else { !0 };
        if take == 0 {
            break;
        }
        let chunk = buf.get_mut(..take).unwrap_or_default();
        f.read_exact(chunk)?;
        scan_chunk(e, chunk, pos, s);
        pos += take as u64;
    }
    Ok(())
}
#[rustfmt::skip]
fn normalize(s: &mut Vec<u64>, end: u64) -> bool {
    if s.last() == Some(&end) { s.pop(); return false; }
    !s.is_empty()
}
fn cp949(b: &[u8]) -> String {
    let cp = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    // SAFETY: the input slice is valid for reads and a null output queries the size.
    let n = unsafe { MultiByteToWideChar(949, cp, b, None) };
    let mut w = vec![0u16; n.max(0) as usize];
    // SAFETY: w holds n writable u16 slots matching the queried length.
    let m = unsafe { MultiByteToWideChar(949, cp, b, Some(&mut w)) };
    String::from_utf16_lossy(w.get(..m.max(0) as usize).unwrap_or(&[]))
}
#[rustfmt::skip]
fn build(file: &mut File, path: &Path, cancel: &AtomicBool) -> io::Result<Index> {
    let len = file.metadata()?.len();
    let (encoding, start) = detect(file, cancel)?;
    let mut starts = vec![start];
    scan(file, encoding, start, &mut starts, cancel)?;
    let partial = normalize(&mut starts, len);
    Ok(Index { path: path.to_path_buf(), encoding, starts, end: len, partial })
}
impl Index {
    pub fn open(path: &Path, cancel: &AtomicBool) -> io::Result<Index> {
        build(&mut File::open(path)?, path, cancel)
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
    pub fn lines(&self, range: Range<usize>) -> io::Result<Vec<String>> {
        let start = range.start.min(self.len());
        let end = range.end.min(self.len());
        if start >= end {
            return Ok(Vec::new());
        }
        let byte_start = self.starts.get(start).copied().unwrap_or(self.end);
        let byte_end = self.starts.get(end).copied().unwrap_or(self.end);
        let mut raw = vec![0u8; byte_end.saturating_sub(byte_start) as usize];
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(byte_start))?;
        file.read_exact(&mut raw)?;
        let (mut out, mut total) = (Vec::new(), 0);
        for i in start..end {
            let s = self.starts.get(i).copied().unwrap_or(self.end);
            let e = self.starts.get(i + 1).copied().unwrap_or(self.end);
            let rel = s.saturating_sub(byte_start) as usize;
            let len = e.saturating_sub(s).min(LINE_MAX as u64) as usize;
            let line = self.decode(raw.get(rel..rel.saturating_add(len)).unwrap_or(&[]));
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
        if len == self.end {
            return Ok(Growth::Same);
        }
        if len < self.end {
            *self = build(&mut file, &self.path, cancel)?;
            return Ok(Growth::Replaced);
        }
        let old = self.starts.len();
        if !self.partial {
            self.starts.push(self.end);
        }
        let utf16 = matches!(self.encoding, Encoding::Utf16Le | Encoding::Utf16Be);
        let from = self.end - u64::from(self.partial && utf16 && self.end % 2 == 1);
        if let Err(e) = scan(&mut file, self.encoding, from, &mut self.starts, cancel) {
            self.starts.truncate(old);
            return Err(e);
        }
        self.end = len;
        self.partial = normalize(&mut self.starts, len);
        Ok(Growth::Added(self.starts.len().saturating_sub(old)))
    }
    fn decode(&self, bytes: &[u8]) -> String {
        let s: String = match self.encoding {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Cp949 => cp949(bytes),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let le = self.encoding == Encoding::Utf16Le;
                let raw = bytes.as_chunks::<2>().0.iter().map(|p| {
                    let v = u16::from_le_bytes(*p);
                    if le { v } else { v.swap_bytes() }
                });
                String::from_utf16_lossy(&raw.collect::<Vec<_>>())
            }
        };
        let s = s.strip_suffix('\n').unwrap_or(&s);
        s.strip_suffix('\r').unwrap_or(s).to_owned()
    }
}
#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use super::{Encoding, Growth, Index};
    use std::fs::{self, OpenOptions};
    use std::{io::Write, path::PathBuf, sync::atomic::AtomicBool};
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("gg-ti-{}-{name}", std::process::id()));
            let _ = fs::remove_file(&p); Temp(p)
        }
        fn put(&self, b: &[u8]) { fs::write(&self.0, b).unwrap(); }
        fn add(&self, b: &[u8]) { OpenOptions::new().append(true).open(&self.0).unwrap().write_all(b).unwrap(); }
        fn idx(&self) -> Index { Index::open(&self.0, &AtomicBool::new(false)).unwrap() }
    }
    impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_file(&self.0); } }
    fn check(t: &Temp, d: &[u8], e: Encoding, l: &str) {
        t.put(d); let i = t.idx();
        assert_eq!(i.encoding(), e); assert_eq!(i.lines(0..1).unwrap(), [l.to_string()]);
    }
    #[test]
    fn lines_and_encodings() {
        let t = Temp::new("lines"); t.put(b"a\r\nb\n");
        let i = t.idx();
        assert_eq!(i.len(), 2);
        assert_eq!(i.lines(0..2).unwrap(), ["a", "b"]);
        assert_eq!(i.lines(1..9).unwrap(), ["b"]);
        assert!(i.lines(9..10).unwrap().is_empty());
        t.put(b"a\nb"); assert_eq!(t.idx().lines(0..2).unwrap(), ["a", "b"]);
        t.put(b""); assert!(t.idx().is_empty());
        check(&t, &[0xEF, 0xBB, 0xBF, b'h', b'i', b'\n'], Encoding::Utf8, "hi");
        let mut le = vec![0xFF, 0xFE];
        le.extend("가나\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        check(&t, &le, Encoding::Utf16Le, "가나");
        let mut be = vec![0xFE, 0xFF];
        be.extend("가나\n".encode_utf16().flat_map(u16::to_be_bytes));
        check(&t, &be, Encoding::Utf16Be, "가나");
        check(&t, &[0xB0, 0xA1, 0xB3, 0xAA], Encoding::Cp949, "가나");
    }
    #[test]
    fn large_file() {
        let t = Temp::new("large");
        let mut data = Vec::new();
        for n in 0..200_000 { data.extend_from_slice(format!("line{n:06}\n").as_bytes()); }
        data.extend_from_slice(b"last"); t.put(&data);
        let i = t.idx();
        assert_eq!(i.len(), 200_001);
        assert_eq!(i.lines(200_000..200_001).unwrap(), ["last"]);
    }
    #[test]
    fn refresh_and_cancel() {
        let t = Temp::new("refresh"); t.put(b"a\nb");
        let mut i = t.idx();
        let no = AtomicBool::new(false);
        assert_eq!(i.refresh(&no).unwrap(), Growth::Same);
        t.add(b"c\nd\n"); assert_eq!(i.refresh(&no).unwrap(), Growth::Added(1));
        assert_eq!(i.len(), 3); assert_eq!(i.lines(1..3).unwrap(), ["bc", "d"]);
        t.put(b"x\n"); assert_eq!(i.refresh(&no).unwrap(), Growth::Replaced);
        assert_eq!(i.lines(0..1).unwrap(), ["x"]);
        let yes = AtomicBool::new(true);
        let open_err = Index::open(&t.0, &yes).err().unwrap();
        assert_eq!(open_err.kind(), std::io::ErrorKind::Interrupted);
        t.add(b"y\n");
        let refresh_err = i.refresh(&yes).err().unwrap();
        assert_eq!(refresh_err.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(i.len(), 1);
    }
}
