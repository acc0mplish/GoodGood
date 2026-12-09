//! A mock Docker engine for the tests: a named pipe with a random name
//! (`\\.\pipe\goodgood-test-...`) that answers each request from a closure.
//!
//! The pipe belongs to the test alone. It is created in the test process,
//! needs no privilege and changes nothing on the machine: dropping the mock
//! stops the listener, waits for the connections in flight and closes the
//! pipe.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, RevertToSelf, SECURITY_ATTRIBUTES,
    SECURITY_IMPERSONATION_LEVEL, TOKEN_QUERY, TokenImpersonationLevel,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    ReadFile, WriteFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, ImpersonateNamedPipeClient,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
use windows::core::PCWSTR;

use crate::util::{OwnedHandle, wide};

/// What the mock answers.
pub enum Reply {
    /// A complete response with a length.
    Status(u16, String),
    /// These bytes exactly, then the connection closes.
    Raw(Vec<u8>),
    /// Nothing; the connection just closes.
    Close,
    /// Waits, then answers an empty list.
    Slow(Duration),
}

impl Reply {
    pub fn json(body: &str) -> Self {
        Self::Status(200, body.to_owned())
    }

    pub fn status(code: u16, body: &str) -> Self {
        Self::Status(code, body.to_owned())
    }

    pub fn chunked(parts: &[&str]) -> Self {
        let mut bytes = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for part in parts {
            bytes.extend_from_slice(format!("{:x}\r\n{part}\r\n", part.len()).as_bytes());
        }
        bytes.extend_from_slice(b"0\r\n\r\n");
        Self::Raw(bytes)
    }

    fn bytes(self) -> Option<Vec<u8>> {
        match self {
            Self::Status(code, body) => Some(
                format!(
                    "HTTP/1.1 {code} Reason\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes(),
            ),
            Self::Raw(bytes) => Some(bytes),
            Self::Close => None,
            Self::Slow(wait) => {
                std::thread::sleep(wait);
                Self::json("[]").bytes()
            }
        }
    }
}

type Handler = Arc<dyn Fn(&str) -> Reply + Send + Sync>;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A pipe name that nothing has created: random, in this process's name
/// space of tests.
pub fn unused_pipe_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        r"\\.\pipe\goodgood-test-{}-{}-{nanos:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn create(name: &str, first: bool, deny_all: bool) -> OwnedHandle {
    let path = wide(name);
    let mut mode = PIPE_ACCESS_DUPLEX;
    if first {
        // The name must be new: a clash would mean talking to something else.
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let attributes = deny_all.then(|| {
        // Everyone is denied everything: opening the pipe fails with
        // "access denied", as a pipe of another account's would.
        let sddl = wide("D:(D;;GA;;;WD)");
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                1,
                &mut descriptor,
                None,
            )
        }
        .expect("security descriptor");
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        }
    });
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(path.as_ptr()),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            255,
            64 * 1024,
            64 * 1024,
            1000,
            attributes.as_ref().map(|a| a as *const SECURITY_ATTRIBUTES),
        )
    };
    if !descriptor.0.is_null() {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
    }
    assert!(!handle.is_invalid(), "mock pipe was not created");
    OwnedHandle(handle)
}

pub struct Mock {
    pipe: String,
    stop: Arc<AtomicBool>,
    listener: Option<std::thread::JoinHandle<()>>,
    /// Only for a pipe nobody can open: it needs no listener.
    _instance: Option<OwnedHandle>,
    seen: Arc<Seen>,
}

/// What the server saw of its clients.
#[derive(Default)]
struct Seen {
    methods: Mutex<Vec<String>>,
    /// The impersonation level each client allowed the server, as the
    /// `SECURITY_IMPERSONATION_LEVEL` number (1 is identification), or -1.
    levels: Mutex<Vec<i32>>,
}

impl Mock {
    /// A pipe answering each request with `handler(path)`.
    pub fn start(handler: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let pipe = unused_pipe_name();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Seen::default());
        let handler: Handler = Arc::new(handler);
        let mut listener = create(&pipe, true, false);
        let thread = {
            let (pipe, stop, seen) = (pipe.clone(), stop.clone(), seen.clone());
            std::thread::spawn(move || {
                let mut connections = Vec::new();
                loop {
                    let connected = unsafe { ConnectNamedPipe(listener.0, None) };
                    if let Err(error) = connected
                        && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
                    {
                        break;
                    }
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    // The next instance exists before this one is handed
                    // over, so the name is never without a listener.
                    let next = create(&pipe, false, false);
                    let connection = std::mem::replace(&mut listener, next);
                    let (handler, seen) = (handler.clone(), seen.clone());
                    connections.push(std::thread::spawn(move || {
                        serve(connection, &handler, &seen)
                    }));
                }
                for connection in connections {
                    let _ = connection.join();
                }
            })
        };
        Self {
            pipe,
            stop,
            listener: Some(thread),
            _instance: None,
            seen,
        }
    }

    /// A pipe that exists and refuses every account.
    pub fn refusing() -> Self {
        let pipe = unused_pipe_name();
        let instance = create(&pipe, true, true);
        Self {
            pipe,
            stop: Arc::new(AtomicBool::new(true)),
            listener: None,
            _instance: Some(instance),
            seen: Arc::new(Seen::default()),
        }
    }

    pub fn pipe(&self) -> &str {
        &self.pipe
    }

    /// The methods of the requests received so far.
    pub fn methods(&self) -> Vec<String> {
        self.seen.methods.lock().unwrap().clone()
    }

    /// The impersonation level each client connected with.
    pub fn levels(&self) -> Vec<i32> {
        self.seen.levels.lock().unwrap().clone()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(listener) = self.listener.take() else {
            return;
        };
        // A connection wakes the listener, which sees the flag and ends.
        let path = wide(&self.pipe);
        let wake = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
        };
        let _wake = wake.ok().map(OwnedHandle);
        let _ = listener.join();
    }
}

/// One connection: reads the request head, answers, closes.
fn serve(connection: OwnedHandle, handler: &Handler, seen: &Seen) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let mut read = 0;
        if unsafe { ReadFile(connection.0, Some(&mut buffer), Some(&mut read), None) }.is_err()
            || read == 0
        {
            return;
        }
        request.extend_from_slice(&buffer[..read as usize]);
        if request.len() > 64 * 1024 {
            return;
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    let mut line = text.lines().next().unwrap_or_default().split(' ');
    let method = line.next().unwrap_or_default().to_owned();
    let path = line.next().unwrap_or_default().to_owned();
    seen.methods.lock().unwrap().push(method);
    seen.levels
        .lock()
        .unwrap()
        .push(impersonation_level(connection.0));
    if let Some(bytes) = handler(&path).bytes() {
        let mut sent = 0;
        while sent < bytes.len() {
            let mut written = 0;
            let result =
                unsafe { WriteFile(connection.0, Some(&bytes[sent..]), Some(&mut written), None) };
            if result.is_err() || written == 0 {
                break;
            }
            sent += written as usize;
        }
        // Waits until the client has read it all (or gone).
        unsafe {
            let _ = FlushFileBuffers(connection.0);
        }
    }
    unsafe {
        let _ = DisconnectNamedPipe(connection.0);
    }
}

/// The impersonation level the connected client allows this server. The
/// server must have read from the pipe first.
fn impersonation_level(pipe: HANDLE) -> i32 {
    unsafe {
        if ImpersonateNamedPipeClient(pipe).is_err() {
            return -1;
        }
        let mut token = HANDLE::default();
        let mut level = -1;
        if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token).is_ok() {
            let mut value = SECURITY_IMPERSONATION_LEVEL(0);
            let mut length = 0;
            let read = GetTokenInformation(
                token,
                TokenImpersonationLevel,
                Some(&mut value as *mut _ as *mut std::ffi::c_void),
                std::mem::size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32,
                &mut length,
            );
            if read.is_ok() {
                level = value.0;
            }
            let _ = CloseHandle(token);
        }
        let _ = RevertToSelf();
        level
    }
}
