//! A minimal HTTP/1.1 client for the Docker Engine API over a Windows named
//! pipe. It can only send `GET`: there is no method argument, so nothing here
//! can start, stop or remove a container.
//!
//! Every request opens its own connection and asks the server to close it
//! (`Connection: close`), so no connection outlives a request and a hidden
//! window holds none. The pipe is opened for identification only
//! (`SECURITY_IDENTIFICATION`): a program that took the pipe's name cannot
//! act as the user. Nothing the server says is trusted: the head, the body
//! and the chunk framing have size limits, and every wait ends at a deadline
//! (`CancelIoEx`, then the buffer is released once the cancellation is
//! complete).
//!
//! The decoder (`Decoder`) is a pure state machine over bytes, so framing is
//! tested without a pipe; the transport is tested against a mock server on a
//! pipe with a random name (`docker::testing`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_HANDLE_EOF,
    ERROR_IO_PENDING, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED,
    ERROR_SEM_TIMEOUT, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_READ_DATA, FILE_WRITE_DATA, OPEN_EXISTING, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::core::PCWSTR;

use crate::util::{OwnedHandle, wide};

/// The most a response head (status line and headers) may take.
pub const MAX_HEAD_BYTES: usize = 64 * 1024;
/// Body limits by kind of request: the container list, one container's
/// statistics, and the version document.
pub const MAX_LIST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_STATS_BYTES: usize = 256 * 1024;
pub const MAX_DETAIL_BYTES: usize = 512 * 1024;
pub const MAX_VERSION_BYTES: usize = 64 * 1024;
/// A chunk's size line (hex digits and extensions) is far shorter in practice.
const MAX_CHUNK_LINE: usize = 32;
/// Chunked trailers are read and dropped; they get this much.
const MAX_TRAILER_BYTES: usize = 8 * 1024;
const MAX_HEADER_LINES: usize = 128;
/// Connections one client has open at once.
pub const MAX_CONNECTIONS: usize = 4;
const READ_BUFFER: usize = 32 * 1024;
/// The request line starts with this and nothing else: `GET` is the only
/// method this client has.
const REQUEST_LINE_START: &str = "GET ";
/// Where the endpoint names must live.
pub const PIPE_PREFIX: &str = r"\\.\pipe\";

/// Why a request produced no response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// No such pipe: the engine is not running here.
    NotFound,
    /// The pipe exists and refused this account.
    AccessDenied,
    Timeout,
    /// The client's connection limit is reached.
    TooManyConnections,
    /// Another Win32 failure, by code.
    Io(u32),
    /// The server did not speak HTTP/1.x as expected.
    Malformed,
    /// A limit on the response's size was exceeded.
    TooLarge,
    /// The connection ended before the response was complete.
    Truncated,
    /// The request itself is not one this client sends.
    BadRequest,
}

impl Error {
    /// How a Win32 failure to open or use the pipe reads.
    pub fn from_win32(code: u32) -> Self {
        match code {
            c if c == ERROR_FILE_NOT_FOUND.0 || c == ERROR_PATH_NOT_FOUND.0 => Self::NotFound,
            c if c == ERROR_ACCESS_DENIED.0 => Self::AccessDenied,
            c => Self::Io(c),
        }
    }
}

/// A complete, decoded response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// Lower-case names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    #[cfg(test)]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Head,
    Fixed(usize),
    ChunkLine,
    ChunkData(usize),
    /// The CRLF after a chunk's data: how many of its two bytes are read.
    ChunkEnd(u8),
    Trailers,
    UntilClose,
    Done,
}

/// Reads a response as its bytes arrive, in pieces of any size.
pub struct Decoder {
    limit: usize,
    state: State,
    head: Vec<u8>,
    line: Vec<u8>,
    trailer_bytes: usize,
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Decoder {
    /// A decoder that rejects a body of more than `limit` bytes.
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            state: State::Head,
            head: Vec::new(),
            line: Vec::new(),
            trailer_bytes: 0,
            status: 0,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Takes the next bytes; true once the response is complete (bytes after
    /// its end are ignored).
    pub fn feed(&mut self, mut data: &[u8]) -> Result<bool, Error> {
        while !data.is_empty() && self.state != State::Done {
            match self.state {
                State::Head => {
                    let scanned = self.head.len().saturating_sub(3);
                    self.head.extend_from_slice(data);
                    data = &[];
                    let found = self.head[scanned..]
                        .windows(4)
                        .position(|window| window == b"\r\n\r\n")
                        .map(|at| at + scanned);
                    match found {
                        None if self.head.len() > MAX_HEAD_BYTES => return Err(Error::TooLarge),
                        None => {}
                        Some(end) if end > MAX_HEAD_BYTES => return Err(Error::TooLarge),
                        Some(end) => {
                            let rest = self.head.split_off(end + 4);
                            self.head.truncate(end);
                            self.begin_body()?;
                            self.head = Vec::new();
                            return self.feed(&rest);
                        }
                    }
                }
                State::Fixed(remaining) => {
                    let take = remaining.min(data.len());
                    self.body.extend_from_slice(&data[..take]);
                    data = &data[take..];
                    self.state = if take == remaining {
                        State::Done
                    } else {
                        State::Fixed(remaining - take)
                    };
                }
                State::ChunkLine => {
                    let mut used = 0;
                    for &byte in data {
                        used += 1;
                        if byte == b'\n' {
                            let size = parse_chunk_line(&self.line)?;
                            self.line.clear();
                            if size == 0 {
                                self.state = State::Trailers;
                            } else if self
                                .body
                                .len()
                                .checked_add(size)
                                .is_none_or(|total| total > self.limit)
                            {
                                return Err(Error::TooLarge);
                            } else {
                                self.state = State::ChunkData(size);
                            }
                            break;
                        }
                        self.line.push(byte);
                        if self.line.len() > MAX_CHUNK_LINE {
                            return Err(Error::Malformed);
                        }
                    }
                    data = &data[used..];
                }
                State::ChunkData(remaining) => {
                    let take = remaining.min(data.len());
                    self.body.extend_from_slice(&data[..take]);
                    data = &data[take..];
                    self.state = if take == remaining {
                        State::ChunkEnd(0)
                    } else {
                        State::ChunkData(remaining - take)
                    };
                }
                State::ChunkEnd(seen) => {
                    let expected = if seen == 0 { b'\r' } else { b'\n' };
                    if data[0] != expected {
                        return Err(Error::Malformed);
                    }
                    data = &data[1..];
                    self.state = if seen == 0 {
                        State::ChunkEnd(1)
                    } else {
                        State::ChunkLine
                    };
                }
                State::Trailers => {
                    let mut used = 0;
                    for &byte in data {
                        used += 1;
                        self.trailer_bytes += 1;
                        if self.trailer_bytes > MAX_TRAILER_BYTES {
                            return Err(Error::TooLarge);
                        }
                        if byte == b'\n' {
                            if self.line.is_empty() || self.line == b"\r" {
                                self.state = State::Done;
                                break;
                            }
                            self.line.clear();
                        } else {
                            self.line.push(byte);
                        }
                    }
                    data = &data[used..];
                }
                State::UntilClose => {
                    if self.body.len() + data.len() > self.limit {
                        return Err(Error::TooLarge);
                    }
                    self.body.extend_from_slice(data);
                    data = &[];
                }
                State::Done => break,
            }
        }
        Ok(self.state == State::Done)
    }

    /// The connection ended: the response, if what came is all of it. A
    /// response without a length ends with the connection.
    pub fn finish(self) -> Result<Response, Error> {
        match self.state {
            State::Done | State::UntilClose => Ok(Response {
                status: self.status,
                headers: self.headers,
                body: self.body,
            }),
            _ => Err(Error::Truncated),
        }
    }

    /// Reads the head and decides how the body is framed.
    fn begin_body(&mut self) -> Result<(), Error> {
        let (status, headers) = parse_head(&self.head)?;
        self.status = status;
        // A response without a body, whatever its headers say.
        if status == 204 || status == 304 {
            self.headers = headers;
            self.state = State::Done;
            return Ok(());
        }
        let mut lengths = headers.iter().filter(|(name, _)| name == "content-length");
        let length = match lengths.next() {
            None => None,
            Some((_, first)) => {
                let first = parse_length(first)?;
                for (_, other) in lengths {
                    if parse_length(other)? != first {
                        return Err(Error::Malformed);
                    }
                }
                Some(first)
            }
        };
        let coding = headers
            .iter()
            .find(|(name, _)| name == "transfer-encoding")
            .map(|(_, value)| value.to_ascii_lowercase());
        self.state = match coding {
            // Chunked framing wins over a length (RFC 9112, 6.3).
            Some(coding) if coding.trim().ends_with("chunked") => State::ChunkLine,
            Some(_) => return Err(Error::Malformed),
            None => match length {
                Some(0) => State::Done,
                Some(length) if length > self.limit => return Err(Error::TooLarge),
                Some(length) => State::Fixed(length),
                None => State::UntilClose,
            },
        };
        self.headers = headers;
        Ok(())
    }
}

fn parse_length(value: &str) -> Result<usize, Error> {
    let value = value.trim();
    if value.is_empty() || value.len() > 18 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Malformed);
    }
    value.parse().map_err(|_| Error::Malformed)
}

/// A chunk size line: hexadecimal digits, then optional extensions.
fn parse_chunk_line(line: &[u8]) -> Result<usize, Error> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let digits = line
        .split(|&b| b == b';')
        .next()
        .unwrap_or_default()
        .trim_ascii();
    if digits.is_empty() || digits.len() > 15 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(Error::Malformed);
    }
    usize::from_str_radix(
        std::str::from_utf8(digits).map_err(|_| Error::Malformed)?,
        16,
    )
    .map_err(|_| Error::Malformed)
}

type Headers = Vec<(String, String)>;

/// The lines of a head, split at CRLF. A bare LF or CR inside a line is not
/// HTTP.
fn head_lines(head: &[u8]) -> Result<Vec<&[u8]>, Error> {
    let mut lines = Vec::new();
    let mut rest = head;
    loop {
        let (line, tail) = match rest.windows(2).position(|pair| pair == b"\r\n") {
            Some(at) => (&rest[..at], Some(&rest[at + 2..])),
            None => (rest, None),
        };
        if line.iter().any(|&b| b == b'\r' || b == b'\n') {
            return Err(Error::Malformed);
        }
        lines.push(line);
        match tail {
            Some(tail) => rest = tail,
            None => return Ok(lines),
        }
    }
}

fn parse_head(head: &[u8]) -> Result<(u16, Headers), Error> {
    let mut lines = head_lines(head)?.into_iter();
    let status_line = lines.next().ok_or(Error::Malformed)?;
    let status_line = std::str::from_utf8(status_line).map_err(|_| Error::Malformed)?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(Error::Malformed);
    }
    let code = parts.next().unwrap_or_default();
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Malformed);
    }
    let status: u16 = code.parse().map_err(|_| Error::Malformed)?;
    // This client never asks for an interim response.
    if status < 200 {
        return Err(Error::Malformed);
    }
    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADER_LINES {
            return Err(Error::TooLarge);
        }
        let colon = line
            .iter()
            .position(|&b| b == b':')
            .ok_or(Error::Malformed)?;
        let name = &line[..colon];
        // No obsolete line folding, no spaces in a name.
        if name.is_empty() || !name.iter().all(|&b| b.is_ascii_graphic()) {
            return Err(Error::Malformed);
        }
        let value = String::from_utf8_lossy(&line[colon + 1..])
            .trim()
            .to_owned();
        headers.push((String::from_utf8_lossy(name).to_ascii_lowercase(), value));
    }
    Ok((status, headers))
}

/// The request for `path`, or `None` when the path is not one this client
/// sends: it must be an absolute path with no spaces or control characters,
/// so a path cannot add a header or a second request.
pub fn request_for(path: &str) -> Option<Vec<u8>> {
    if !path.starts_with('/') || !path.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(
        format!(
            "{REQUEST_LINE_START}{path} HTTP/1.1\r\nHost: docker\r\nUser-Agent: GoodGood\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        )
        .into_bytes(),
    )
}

/// Whether `name` is a path of a pipe on this machine: `\\.\pipe\` and a
/// name of plain characters (no further separators, so it cannot name a
/// subdirectory or another machine).
pub fn valid_pipe_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(PIPE_PREFIX) else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 200
        && rest.chars().all(|c| {
            !c.is_control() && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

/// What a request got back.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    /// The process serving the pipe, for showing who answers.
    pub server_pid: Option<u32>,
}

/// A client for one pipe. Cloning shares the connection count, so every user
/// of the pipe is held to the limit together.
#[derive(Clone)]
pub struct Client {
    name: String,
    open: Arc<AtomicUsize>,
    limit: usize,
}

impl Client {
    pub fn new(name: &str) -> Self {
        Self::with_limit(name, MAX_CONNECTIONS)
    }

    pub(crate) fn with_limit(name: &str, limit: usize) -> Self {
        Self {
            name: name.to_owned(),
            open: Arc::new(AtomicUsize::new(0)),
            limit,
        }
    }

    /// One GET: connects, sends, reads the whole response within `timeout`
    /// and closes. A body over `max_body` bytes is an error, not a prefix.
    pub fn get(&self, path: &str, max_body: usize, timeout: Duration) -> Result<Reply, Error> {
        let deadline = Instant::now() + timeout;
        let request = request_for(path).ok_or(Error::BadRequest)?;
        if !valid_pipe_name(&self.name) {
            return Err(Error::BadRequest);
        }
        let _slot = Slot::take(&self.open, self.limit)?;
        let pipe = Pipe::connect(&self.name, deadline)?;
        // Asked while the server still has its end: it is gone once it has
        // closed after the answer.
        let server_pid = pipe.server_pid();
        pipe.write_all(&request, deadline)?;
        let mut decoder = Decoder::new(max_body);
        let mut buffer = vec![0u8; READ_BUFFER];
        loop {
            let read = pipe.read_some(&mut buffer, deadline)?;
            if read == 0 {
                break;
            }
            if decoder.feed(&buffer[..read])? {
                break;
            }
        }
        let response = decoder.finish()?;
        Ok(Reply {
            status: response.status,
            body: response.body,
            server_pid,
        })
    }
}

/// One of a client's connections; the count drops when it is let go.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(open: &Arc<AtomicUsize>, limit: usize) -> Result<Self, Error> {
        if open.fetch_add(1, Ordering::AcqRel) >= limit {
            open.fetch_sub(1, Ordering::AcqRel);
            return Err(Error::TooManyConnections);
        }
        Ok(Self(open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// An open pipe and the event its overlapped calls wait on.
struct Pipe {
    handle: OwnedHandle,
    event: OwnedHandle,
}

fn win32(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        code & 0xffff
    } else {
        code
    }
}

/// Milliseconds to the deadline, at least 1, below the infinite wait.
fn remaining_ms(deadline: Instant) -> Option<u32> {
    let left = deadline.checked_duration_since(Instant::now())?;
    if left.is_zero() {
        return None;
    }
    Some((left.as_millis().max(1)).min(u32::MAX as u128 - 1) as u32)
}

impl Pipe {
    /// Opens `name`, waiting for a free instance while the server is busy.
    fn connect(name: &str, deadline: Instant) -> Result<Self, Error> {
        let path = wide(name);
        loop {
            if remaining_ms(deadline).is_none() {
                return Err(Error::Timeout);
            }
            let opened = unsafe {
                CreateFileW(
                    PCWSTR(path.as_ptr()),
                    FILE_READ_DATA.0 | FILE_WRITE_DATA.0 | 0x0010_0080,
                    Default::default(),
                    None,
                    OPEN_EXISTING,
                    // Identification only: the server learns who connects but
                    // cannot act as that user.
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            match opened {
                Ok(handle) => {
                    let handle = OwnedHandle(handle);
                    let event = unsafe { CreateEventW(None, true, false, None) }
                        .map_err(|e| Error::Io(win32(&e)))?;
                    return Ok(Self {
                        handle,
                        event: OwnedHandle(event),
                    });
                }
                Err(error) if win32(&error) == ERROR_PIPE_BUSY.0 => {
                    // Nothing has been sent yet, so waiting for a free
                    // instance cannot repeat a request.
                    let wait = remaining_ms(deadline).ok_or(Error::Timeout)?;
                    let waited = unsafe { WaitNamedPipeW(PCWSTR(path.as_ptr()), wait) };
                    if let Err(error) = waited.ok()
                        && win32(&error) != ERROR_SEM_TIMEOUT.0
                    {
                        return Err(Error::from_win32(win32(&error)));
                    }
                }
                Err(error) => return Err(Error::from_win32(win32(&error))),
            }
        }
    }

    fn server_pid(&self) -> Option<u32> {
        let mut pid = 0;
        unsafe { GetNamedPipeServerProcessId(self.handle.0, &mut pid) }
            .ok()
            .map(|()| pid)
            .filter(|pid| *pid != 0)
    }

    /// Waits for the pending overlapped call, or cancels it at the deadline
    /// and waits for the cancellation, so `ov` and the buffer it uses can be
    /// released. Returns the bytes transferred.
    fn finish(&self, ov: &mut OVERLAPPED, deadline: Instant) -> Result<usize, Error> {
        let waited = match remaining_ms(deadline) {
            Some(ms) => unsafe { WaitForSingleObject(self.event.0, ms) },
            None => windows::Win32::Foundation::WAIT_TIMEOUT,
        };
        if waited != WAIT_OBJECT_0 {
            let mut transferred = 0;
            unsafe {
                let _ = CancelIoEx(self.handle.0, Some(ov));
                let _ = GetOverlappedResult(self.handle.0, ov, &mut transferred, true);
            }
            return Err(Error::Timeout);
        }
        let mut transferred = 0;
        match unsafe { GetOverlappedResult(self.handle.0, ov, &mut transferred, false) } {
            Ok(()) => Ok(transferred as usize),
            Err(error) => Err(Error::Io(win32(&error))),
        }
    }

    /// Reads what is available, 0 at the end of the stream.
    fn read_some(&self, buffer: &mut [u8], deadline: Instant) -> Result<usize, Error> {
        if remaining_ms(deadline).is_none() {
            return Err(Error::Timeout);
        }
        unsafe {
            let _ = ResetEvent(self.event.0);
        }
        let mut ov = OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        };
        let started = unsafe { ReadFile(self.handle.0, Some(buffer), None, Some(&mut ov)) };
        match started {
            Ok(()) => match self.finish(&mut ov, deadline) {
                Err(Error::Io(code)) if ended(code) => Ok(0),
                result => result,
            },
            Err(error) if win32(&error) == ERROR_IO_PENDING.0 => {
                match self.finish(&mut ov, deadline) {
                    Err(Error::Io(code)) if ended(code) => Ok(0),
                    result => result,
                }
            }
            Err(error) if ended(win32(&error)) => Ok(0),
            Err(error) => Err(Error::Io(win32(&error))),
        }
    }

    fn write_all(&self, data: &[u8], deadline: Instant) -> Result<(), Error> {
        let mut sent = 0;
        while sent < data.len() {
            if remaining_ms(deadline).is_none() {
                return Err(Error::Timeout);
            }
            unsafe {
                let _ = ResetEvent(self.event.0);
            }
            let mut ov = OVERLAPPED {
                hEvent: self.event.0,
                ..Default::default()
            };
            let started =
                unsafe { WriteFile(self.handle.0, Some(&data[sent..]), None, Some(&mut ov)) };
            let written = match started {
                Ok(()) => self.finish(&mut ov, deadline)?,
                Err(error) if win32(&error) == ERROR_IO_PENDING.0 => {
                    self.finish(&mut ov, deadline)?
                }
                Err(error) => return Err(Error::Io(win32(&error))),
            };
            if written == 0 {
                return Err(Error::Io(ERROR_BROKEN_PIPE.0));
            }
            sent += written;
        }
        Ok(())
    }
}

/// The codes that mean the server closed its end (it closes its handle, or
/// disconnects the instance after its answer).
fn ended(code: u32) -> bool {
    code == ERROR_BROKEN_PIPE.0 || code == ERROR_HANDLE_EOF.0 || code == ERROR_PIPE_NOT_CONNECTED.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(limit: usize, parts: &[&[u8]]) -> Result<Response, Error> {
        let mut decoder = Decoder::new(limit);
        for part in parts {
            if decoder.feed(part)? {
                break;
            }
        }
        decoder.finish()
    }

    fn whole(limit: usize, bytes: &[u8]) -> Result<Response, Error> {
        decode(limit, &[bytes])
    }

    const PLAIN: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n[{\"a\":\"b\"}]";

    #[test]
    fn a_response_with_a_length_is_read_whole() {
        let response = whole(1024, PLAIN).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"[{\"a\":\"b\"}]");
        assert_eq!(response.header("content-type"), Some("application/json"));
    }

    #[test]
    fn pieces_of_any_size_read_the_same() {
        let chunked: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nTrailer: x\r\n\r\n";
        for sample in [PLAIN, chunked] {
            let expected = whole(1024, sample).unwrap();
            for step in [1, 2, 3, 7, 16, sample.len()] {
                let parts: Vec<&[u8]> = sample.chunks(step).collect();
                assert_eq!(decode(1024, &parts).unwrap(), expected, "step {step}");
            }
        }
        assert_eq!(whole(1024, chunked).unwrap().body, b"hello world");
    }

    #[test]
    fn chunk_sizes_read_in_either_case_with_extensions() {
        let sample = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nA\r\n0123456789\r\na\r\nabcdefghij\r\n0\r\n\r\n";
        assert_eq!(whole(1024, sample).unwrap().body.len(), 20);
    }

    #[test]
    fn a_chunked_response_beats_a_length() {
        let sample = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";
        assert_eq!(whole(1024, sample).unwrap().body, b"abc");
    }

    #[test]
    fn a_response_without_a_length_ends_with_the_connection() {
        let sample = b"HTTP/1.1 200 OK\r\nServer: x\r\n\r\nstreaming";
        assert_eq!(whole(1024, sample).unwrap().body, b"streaming");
        // A head alone is a response with an empty body.
        assert!(
            whole(1024, b"HTTP/1.0 200 OK\r\n\r\n")
                .unwrap()
                .body
                .is_empty()
        );
    }

    #[test]
    fn a_response_without_a_body_has_none() {
        let sample = b"HTTP/1.1 204 No Content\r\nContent-Length: 40\r\n\r\n";
        let response = whole(1024, sample).unwrap();
        assert_eq!((response.status, response.body.len()), (204, 0));
        let empty = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(whole(1024, empty).unwrap().status, 404);
    }

    #[test]
    fn bytes_after_the_end_are_ignored() {
        let mut sample = PLAIN.to_vec();
        sample.extend_from_slice(b"HTTP/1.1 500 \r\n\r\n");
        assert_eq!(whole(1024, &sample).unwrap().body, b"[{\"a\":\"b\"}]");
    }

    #[test]
    fn a_response_cut_short_is_truncated() {
        for cut in [
            &PLAIN[..PLAIN.len() - 1],
            &PLAIN[..20],
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel".as_slice(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n".as_slice(),
            b"".as_slice(),
        ] {
            assert_eq!(whole(1024, cut), Err(Error::Truncated), "{cut:?}");
        }
    }

    #[test]
    fn limits_apply_to_the_head_and_the_body() {
        // A length over the limit is refused before any body is read.
        assert_eq!(whole(10, PLAIN), Err(Error::TooLarge));
        // Chunks add up.
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\nabcdef\r\n6\r\nabcdef\r\n0\r\n\r\n";
        assert_eq!(whole(11, chunked), Err(Error::TooLarge));
        assert_eq!(whole(12, chunked).unwrap().body.len(), 12);
        // A body without a length is counted as it arrives.
        let open = b"HTTP/1.1 200 OK\r\n\r\n0123456789ab";
        assert_eq!(whole(11, open), Err(Error::TooLarge));
        // A head with no end stops at its limit instead of growing.
        let endless = vec![b'a'; MAX_HEAD_BYTES + 2];
        let mut sample = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
        sample.extend_from_slice(&endless);
        assert_eq!(whole(1024, &sample), Err(Error::TooLarge));
        // So does a head that ends, but past the limit.
        sample.extend_from_slice(b"\r\n\r\n");
        assert_eq!(whole(1024, &sample), Err(Error::TooLarge));
        // And a flood of header lines.
        let mut many = b"HTTP/1.1 200 OK\r\n".to_vec();
        for _ in 0..(MAX_HEADER_LINES + 1) {
            many.extend_from_slice(b"A: b\r\n");
        }
        many.extend_from_slice(b"\r\n");
        assert_eq!(whole(1024, &many), Err(Error::TooLarge));
        // A chunk size larger than anything is not read as a number.
        let huge = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n";
        assert_eq!(whole(1024, huge), Err(Error::Malformed));
        let long_line = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{}\r\n",
            "0".repeat(MAX_CHUNK_LINE + 1)
        );
        assert_eq!(whole(1024, long_line.as_bytes()), Err(Error::Malformed));
        // Trailers are read, not kept, and bounded.
        let mut trailing = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec();
        for _ in 0..1000 {
            trailing.extend_from_slice(b"X-Trailer: 1234567890\r\n");
        }
        assert_eq!(whole(1024, &trailing), Err(Error::TooLarge));
    }

    #[test]
    fn what_is_not_http_is_malformed() {
        for sample in [
            b"garbage\r\n\r\n".as_slice(),
            b"HTTP/2 200 OK\r\n\r\n",
            b"HTTP/1.1 20 OK\r\n\r\n",
            b"HTTP/1.1 2000 OK\r\n\r\n",
            b"HTTP/1.1 abc OK\r\n\r\n",
            // An interim response is not one this client asks for.
            b"HTTP/1.1 100 Continue\r\n\r\n",
            // A header without a colon, a space in a name, a folded line.
            b"HTTP/1.1 200 OK\r\nNoColon\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nBad Name: x\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nA: b\r\n folded\r\n\r\n",
            // Lengths that are not one number, or disagree.
            b"HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 1, 2\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n",
            // Chunk framing broken.
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabcXY",
        ] {
            assert_eq!(whole(1024, sample), Err(Error::Malformed), "{sample:?}");
        }
        // Repeating the same length is harmless.
        let twice = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nab";
        assert_eq!(whole(1024, twice).unwrap().body, b"ab");
    }

    #[test]
    fn a_request_is_one_get_and_nothing_else() {
        let request =
            String::from_utf8(request_for("/v1.47/containers/json?all=1").unwrap()).unwrap();
        assert!(request.starts_with("GET /v1.47/containers/json?all=1 HTTP/1.1\r\n"));
        assert!(request.ends_with("\r\n\r\n"));
        assert!(request.contains("Connection: close\r\n"));
        // The only request line is the first: no header or request can be
        // smuggled in through the path.
        assert_eq!(request.matches("HTTP/1.1").count(), 1);
        for bad in [
            "",
            "containers/json",
            "/a b",
            "/a\r\nX: y",
            "/a\nGET /b",
            "/ü",
            "/a\0b",
        ] {
            assert!(request_for(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn only_local_pipe_names_are_accepted() {
        assert!(valid_pipe_name(r"\\.\pipe\docker_engine"));
        assert!(valid_pipe_name(r"\\.\pipe\dockerDesktopLinuxEngine"));
        for bad in [
            "",
            r"\\.\pipe\",
            r"\\server\pipe\docker_engine",
            r"\\.\pipe\a\b",
            r"\\.\pipe\a/b",
            r"C:\temp\x",
            r"\\.\pipe\x*",
            "docker_engine",
        ] {
            assert!(!valid_pipe_name(bad), "{bad}");
        }
    }

    #[test]
    fn win32_failures_keep_their_meaning() {
        assert_eq!(Error::from_win32(2), Error::NotFound);
        assert_eq!(Error::from_win32(3), Error::NotFound);
        assert_eq!(Error::from_win32(5), Error::AccessDenied);
        assert_eq!(Error::from_win32(231), Error::Io(231));
    }

    // The transport, against a mock engine on a pipe with a random name.
    use crate::docker::testing::{Mock, Reply as Answer, unused_pipe_name};

    fn fetch(mock: &Mock, path: &str, max: usize, millis: u64) -> Result<Reply, Error> {
        Client::new(mock.pipe()).get(path, max, Duration::from_millis(millis))
    }

    #[test]
    fn a_get_goes_through_the_pipe_and_back() {
        let mock = Mock::start(|path: &str| match path {
            "/v1.47/containers/json?all=1" => Answer::json(r#"[{"Id":"abc"}]"#),
            _ => Answer::status(404, "{}"),
        });
        let reply = fetch(&mock, "/v1.47/containers/json?all=1", 1024, 2000).unwrap();
        assert_eq!(
            (reply.status, reply.body.as_slice()),
            (200, br#"[{"Id":"abc"}]"#.as_slice())
        );
        assert_eq!(reply.server_pid, Some(std::process::id()));
        assert_eq!(fetch(&mock, "/other", 1024, 2000).unwrap().status, 404);
        // The only method the server ever saw is GET.
        assert_eq!(mock.methods(), ["GET", "GET"]);
        // The pipe was opened for identification only: the server cannot
        // act as this user.
        assert_eq!(mock.levels(), [1, 1]);
    }

    #[test]
    fn a_chunked_answer_is_decoded_over_the_pipe() {
        let mock = Mock::start(|_: &str| Answer::chunked(&[r#"[{"a""#, r#":1},"#, r#"{"b":2}]"#]));
        let reply = fetch(&mock, "/x", 1024, 2000).unwrap();
        assert_eq!(reply.body, br#"[{"a":1},{"b":2}]"#);
    }

    #[test]
    fn an_answer_cut_short_is_not_taken_for_a_whole_one() {
        let short = Mock::start(|_: &str| {
            Answer::Raw(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort".to_vec())
        });
        assert_eq!(
            fetch(&short, "/x", 1024, 2000).unwrap_err(),
            Error::Truncated
        );
        let cut_chunk = Mock::start(|_: &str| {
            Answer::Raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\nonly".to_vec())
        });
        assert_eq!(
            fetch(&cut_chunk, "/x", 1024, 2000).unwrap_err(),
            Error::Truncated
        );
        let silent = Mock::start(|_: &str| Answer::Close);
        assert_eq!(
            fetch(&silent, "/x", 1024, 2000).unwrap_err(),
            Error::Truncated
        );
        let garbage = Mock::start(|_: &str| Answer::Raw(b"\x00\x01 not http\r\n\r\n".to_vec()));
        assert_eq!(
            fetch(&garbage, "/x", 1024, 2000).unwrap_err(),
            Error::Malformed
        );
    }

    #[test]
    fn an_answer_over_the_limits_is_refused() {
        let body = "x".repeat(5000);
        let big = Mock::start(move |_: &str| Answer::json(&body));
        assert_eq!(fetch(&big, "/x", 1000, 2000).unwrap_err(), Error::TooLarge);
        // The same answer fits a larger limit.
        assert_eq!(fetch(&big, "/x", 5000, 2000).unwrap().body.len(), 5000);
        let part = "y".repeat(1500);
        let chunks = Mock::start(move |_: &str| Answer::chunked(&[&part, &part, &part]));
        assert_eq!(
            fetch(&chunks, "/x", 4000, 2000).unwrap_err(),
            Error::TooLarge
        );
        // A head that never ends.
        let mut endless = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
        endless.extend(std::iter::repeat_n(b'a', MAX_HEAD_BYTES + 1024));
        let head = Mock::start(move |_: &str| Answer::Raw(endless.clone()));
        assert_eq!(fetch(&head, "/x", 1000, 2000).unwrap_err(), Error::TooLarge);
    }

    #[test]
    fn a_slow_answer_times_out_and_frees_its_connection() {
        let mock = Mock::start(|path: &str| match path {
            "/slow" => Answer::Slow(Duration::from_millis(1200)),
            _ => Answer::json("{}"),
        });
        // One connection at a time: a timed-out request must give its slot back.
        let client = Client::with_limit(mock.pipe(), 1);
        let started = Instant::now();
        let slow = client.get("/slow", 1024, Duration::from_millis(250));
        assert_eq!(slow.unwrap_err(), Error::Timeout);
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "{:?}",
            started.elapsed()
        );
        let next = client.get("/fast", 1024, Duration::from_millis(2000));
        assert_eq!(next.unwrap().status, 200);
    }

    #[test]
    fn a_deadline_already_past_asks_nothing() {
        let mock = Mock::start(|_: &str| Answer::json("{}"));
        assert_eq!(fetch(&mock, "/x", 1024, 0).unwrap_err(), Error::Timeout);
        assert!(mock.methods().is_empty());
    }

    #[test]
    fn a_missing_pipe_is_not_found_and_a_refusing_one_is_denied() {
        let name = unused_pipe_name();
        let client = Client::new(&name);
        assert_eq!(
            client
                .get("/x", 1024, Duration::from_millis(500))
                .unwrap_err(),
            Error::NotFound
        );
        let refusing = Mock::refusing();
        assert_eq!(
            fetch(&refusing, "/x", 1024, 500).unwrap_err(),
            Error::AccessDenied
        );
    }

    #[test]
    fn what_is_not_a_request_of_this_client_is_never_sent() {
        let mock = Mock::start(|_: &str| Answer::json("{}"));
        assert_eq!(
            fetch(&mock, "/a b", 1024, 500).unwrap_err(),
            Error::BadRequest
        );
        assert_eq!(
            fetch(&mock, "no-slash", 1024, 500).unwrap_err(),
            Error::BadRequest
        );
        let elsewhere = Client::new(r"\\server\pipe\docker_engine");
        assert_eq!(
            elsewhere
                .get("/x", 1024, Duration::from_millis(500))
                .unwrap_err(),
            Error::BadRequest
        );
        assert!(mock.methods().is_empty());
    }

    #[test]
    fn a_client_holds_to_its_connection_limit() {
        let mock = Mock::start(|_: &str| Answer::Slow(Duration::from_millis(400)));
        let client = Client::with_limit(mock.pipe(), 2);
        let start = std::sync::Barrier::new(5);
        let results: Vec<Result<Reply, Error>> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..5)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        client.get("/x", 1024, Duration::from_millis(3000))
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let refused = results
            .iter()
            .filter(|r| matches!(r, Err(Error::TooManyConnections)))
            .count();
        let answered = results.iter().filter(|r| r.is_ok()).count();
        assert_eq!(refused + answered, 5, "{results:?}");
        assert!(
            answered >= 2 && refused >= 1,
            "answered {answered}, refused {refused}"
        );
        // Once they are done the slots are free again.
        assert!(client.get("/x", 1024, Duration::from_millis(3000)).is_ok());
    }

    #[test]
    fn the_mock_pipe_is_gone_when_the_mock_is_dropped() {
        let mock = Mock::start(|_: &str| Answer::json("{}"));
        let name = mock.pipe().to_owned();
        assert!(
            Client::new(&name)
                .get("/x", 64, Duration::from_millis(1000))
                .is_ok()
        );
        drop(mock);
        assert_eq!(
            Client::new(&name)
                .get("/x", 64, Duration::from_millis(500))
                .unwrap_err(),
            Error::NotFound
        );
    }
}
