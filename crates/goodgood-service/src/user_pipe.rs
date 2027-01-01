//! The pipe the user's own programs ask a running GoodGood over: AI access,
//! where `goodgood --mcp` asks the instance. One request and one reply per
//! connection, each framed as a 32-bit little-endian length followed by the
//! bytes. The listening end answers only the owner's processes in the same
//! logon session that are not sandboxed and run at medium integrity or above;
//! the asking end checks the listening process the same way and requires its
//! image to be the same executable as the asking process.
//!
//! One instance, reused: the name stays claimed between connections, and a
//! second client waits while the first is answered.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Security::TOKEN_QUERY;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_DATA,
    FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetProcessTimes, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use crate::security;
use crate::util::{Handle, Result, wide, win};

/// How long the listening end waits for the request once a client is
/// connected, and for the client to read the reply.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);
/// What the pipe buffers each way; longer messages wait for the reader.
const BUFFER: u32 = 64 * 1024;
/// Windows FILETIME ticks between 1601 and the Unix epoch.
const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;

/// The pipe's name for an identifier, in the current session for the current
/// user: the instance a bridge asks is the one on its own desktop.
pub fn name(identifier: &str) -> Result<String> {
    let sid = security::current_sid()?;
    let session = session_of(std::process::id())?;
    Ok(format!(
        r"\\.\pipe\GoodGood.Automation.{identifier}.{session}.{sid}"
    ))
}

fn session_of(pid: u32) -> Result<u32> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }
    let mut value = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut value) } == 0 {
        return Err(win(windows::core::Error::from_thread()));
    }
    Ok(value)
}

/// The listening end.
pub struct Listener {
    pipe: Handle,
    owner: String,
    stop: Arc<Handle>,
}

/// The process asking, as `Listener::serve` gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Client {
    pub pid: u32,
    /// When it started, read while it was connected, in Unix milliseconds as
    /// the process list carries `create_time`; None when it could not be read.
    /// A process list sampled earlier may still show another process under
    /// the same PID.
    pub started: Option<i64>,
}

/// When the process `pid` started, in the process list's terms.
fn started(pid: u32) -> Option<i64> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let process = Handle(process);
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) }
        .ok()?;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let ticks = ticks as i64;
    if ticks <= EPOCH_DIFF_100NS {
        Some(0)
    } else {
        Some((ticks - EPOCH_DIFF_100NS) / 10_000)
    }
}

/// Ends `Listener::serve` from another thread.
#[derive(Clone)]
pub struct Stopper(Arc<Handle>);

impl Stopper {
    pub fn stop(&self) {
        unsafe {
            let _ = SetEvent(self.0.0);
        }
    }
}

fn event() -> Result<Handle> {
    unsafe { CreateEventW(None, true, false, None) }
        .map(Handle)
        .map_err(win)
}

fn wait_io(
    pipe: HANDLE,
    ov: &mut OVERLAPPED,
    result: windows::core::Result<()>,
    stop: Option<HANDLE>,
    deadline: Instant,
) -> Result<u32> {
    if let Err(e) = result {
        if e.code() != ERROR_IO_PENDING.to_hresult() {
            return Err(win(e));
        }
        let mut events = vec![ov.hEvent];
        if let Some(stop) = stop {
            events.insert(0, stop);
        }
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(u32::MAX as u128 - 1) as u32;
        let r = unsafe { WaitForMultipleObjects(&events, false, timeout) };
        if r.0 != WAIT_OBJECT_0.0 + events.len() as u32 - 1 {
            // Cancel and drain before dropping OVERLAPPED or its buffer.
            unsafe {
                let _ = CancelIoEx(pipe, Some(ov));
                let mut transferred = 0;
                let _ = GetOverlappedResult(pipe, ov, &mut transferred, true);
            }
            return Err(if stop.is_some() && r == WAIT_OBJECT_0 {
                995
            } else {
                1460
            });
        }
    }
    let mut transferred = 0;
    unsafe { GetOverlappedResult(pipe, ov, &mut transferred, false) }.map_err(win)?;
    Ok(transferred)
}

fn transfer(
    pipe: HANDLE,
    data: &mut [u8],
    writing: bool,
    stop: Option<HANDLE>,
    deadline: Instant,
) -> Result<()> {
    let mut offset = 0;
    while offset < data.len() {
        if Instant::now() >= deadline {
            return Err(1460);
        }
        let done = event()?;
        let mut ov = OVERLAPPED {
            hEvent: done.0,
            ..Default::default()
        };
        let result = unsafe {
            if writing {
                windows::Win32::Storage::FileSystem::WriteFile(
                    pipe,
                    Some(&data[offset..]),
                    None,
                    Some(&mut ov),
                )
            } else {
                windows::Win32::Storage::FileSystem::ReadFile(
                    pipe,
                    Some(&mut data[offset..]),
                    None,
                    Some(&mut ov),
                )
            }
        };
        let n = wait_io(pipe, &mut ov, result, stop, deadline)? as usize;
        if n == 0 {
            return Err(109);
        }
        offset += n;
    }
    Ok(())
}

impl Listener {
    /// Claims the name. Fails with the system's error code: 5 or 231 when
    /// another process holds it.
    pub fn open(name: &str) -> Result<Self> {
        let owner = security::current_sid()?;
        security::validate_sid(&owner)?;
        // The owner alone, and only to read and write (FILE_WRITE_DATA, not
        // GENERIC_WRITE, which grants creating instances); the label keeps
        // out writers below medium integrity.
        let descriptor =
            security::Descriptor::new(&format!("D:P(A;;0x00100083;;;{owner})S:(ML;;NW;;;ME)"))?;
        let wide_name = wide(name);
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide_name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                Some(&descriptor.attributes()),
            )
        };
        if pipe.is_invalid() {
            return Err(unsafe { GetLastError() }.0);
        }
        Ok(Self {
            pipe: Handle(pipe),
            owner,
            stop: Arc::new(event()?),
        })
    }

    pub fn stopper(&self) -> Stopper {
        Stopper(self.stop.clone())
    }

    /// Answers one client at a time until stopped: `answer` is given the
    /// request and the asking process. A client that is refused, sends too
    /// much or too slowly is disconnected unanswered. Fails only when the
    /// pipe does.
    pub fn serve(
        &self,
        max_request: usize,
        mut answer: impl FnMut(&[u8], Client) -> Vec<u8>,
    ) -> Result<()> {
        let (pipe, stop) = (self.pipe.0, self.stop.0);
        loop {
            if unsafe { WaitForSingleObject(stop, 0) } == WAIT_OBJECT_0 {
                return Ok(());
            }
            let connected = event()?;
            let mut ov = OVERLAPPED {
                hEvent: connected.0,
                ..Default::default()
            };
            let r = unsafe { ConnectNamedPipe(pipe, Some(&mut ov)) };
            if !r
                .as_ref()
                .is_err_and(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult())
            {
                match wait_io(
                    pipe,
                    &mut ov,
                    r,
                    Some(stop),
                    Instant::now() + Duration::from_secs(86400),
                ) {
                    Err(995) => return Ok(()),
                    Err(1460) => continue,
                    // The client closed between connecting and being accepted.
                    Err(109 | 232 | 233) => {
                        disconnect(pipe)?;
                        continue;
                    }
                    Err(e) => return Err(e),
                    Ok(_) => {}
                }
            }
            let _ = self.exchange(max_request, &mut answer);
            disconnect(pipe)?;
        }
    }

    fn exchange(
        &self,
        max_request: usize,
        answer: &mut impl FnMut(&[u8], Client) -> Vec<u8>,
    ) -> Result<()> {
        let (pipe, stop) = (self.pipe.0, Some(self.stop.0));
        let pid = security::authenticate(pipe, &self.owner)?;
        if session_of(pid)? != session_of(std::process::id())? {
            return Err(5);
        }
        // Read while the client waits for its answer, before its PID can pass
        // on to another process.
        let client = Client {
            pid,
            started: started(pid),
        };
        let request = read_frame(pipe, max_request, stop, Instant::now() + EXCHANGE_TIMEOUT)?;
        let reply = answer(&request, client);
        write_frame(pipe, &reply, stop, Instant::now() + EXCHANGE_TIMEOUT)?;
        // The client closes its end once it has read the reply; disconnecting
        // before then would throw away what it has not read.
        let mut end = [0];
        let _ = transfer(
            pipe,
            &mut end,
            false,
            stop,
            Instant::now() + EXCHANGE_TIMEOUT,
        );
        Ok(())
    }
}

fn disconnect(pipe: HANDLE) -> Result<()> {
    match unsafe { DisconnectNamedPipe(pipe) }.map_err(win) {
        Ok(()) | Err(233) => Ok(()),
        Err(code) => Err(code),
    }
}

/// The listening process of a verified connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub pid: u32,
    /// The executable path Windows reported for the process.
    pub image: String,
}

impl Server {
    /// Whether the server runs the executable this process runs.
    pub fn is_this_program(&self) -> bool {
        std::env::current_exe()
            .is_ok_and(|path| same_program_path(&self.image, &path.to_string_lossy()))
    }
}

/// Whether two reported program paths name the same file: the extended-length
/// prefix is not part of the name and drive paths compare case-insensitively.
pub fn same_program_path(a: &str, b: &str) -> bool {
    fn normalize(path: &str) -> String {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_lowercase()
    }
    normalize(a) == normalize(b)
}

/// The executable path of `process`, in the Win32 form `current_exe` uses.
fn process_image(process: HANDLE) -> Result<String> {
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .map_err(win)?;
    String::from_utf16(&buffer[..length as usize]).map_err(|_| 5u32)
}

/// A reply and the verified listening process that sent it.
pub struct Response {
    pub reply: Vec<u8>,
    pub server: Server,
}

/// Asks the GoodGood listening on `name`, waiting up to `wait` while it
/// answers another client and up to `timeout` for the reply. Fails with the
/// system's error code: 2 when nothing listens, 121, 231 or 1460 when it stays
/// busy or too slow, 5 when either end refuses the other, 109 when the
/// instance hangs up unanswered.
pub fn ask(
    name: &str,
    request: &[u8],
    max_reply: usize,
    wait: Duration,
    timeout: Duration,
) -> Result<Vec<u8>> {
    ask_with_server(name, request, max_reply, wait, timeout).map(|response| response.reply)
}

/// Asks like `ask` and also returns the verified listening process.
pub fn ask_with_server(
    name: &str,
    request: &[u8],
    max_reply: usize,
    wait: Duration,
    timeout: Duration,
) -> Result<Response> {
    let pipe = connect_within(name, wait)?;
    let server = verify_server(pipe.0)?;
    let deadline = Instant::now() + timeout;
    write_frame(pipe.0, request, None, deadline)?;
    let reply = read_frame(pipe.0, max_reply, None, deadline)?;
    Ok(Response { reply, server })
}

fn connect_within(name: &str, wait: Duration) -> Result<Handle> {
    let wide_name = wide(name);
    let deadline = Instant::now() + wait;
    loop {
        let result = unsafe {
            CreateFileW(
                PCWSTR(wide_name.as_ptr()),
                FILE_READ_DATA.0 | FILE_WRITE_DATA.0 | 0x100080,
                Default::default(),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        match result {
            Ok(handle) => return Ok(Handle(handle)),
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(1460);
                }
                let remaining = remaining.as_millis().min(u32::MAX as u128 - 1) as u32;
                // Nothing has been sent yet, so waiting for a listener cannot
                // repeat a request. Never reconnect after sending a request.
                unsafe { WaitNamedPipeW(PCWSTR(wide_name.as_ptr()), remaining) }
                    .ok()
                    .map_err(win)?;
            }
            Err(e) => return Err(win(e)),
        }
    }
}

/// Whether the listening process is the user's own GoodGood in this session:
/// the same user, not sandboxed, at medium integrity or above, and running
/// the same executable as this process. A process at medium integrity reads
/// the token of the user's elevated processes too; a token it cannot read,
/// or an image that is not this program's, is refused, as nothing else tells
/// who listens.
fn verify_server(pipe: HANDLE) -> Result<Server> {
    let mut pid = 0;
    unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) }.map_err(win)?;
    if session_of(pid)? != session_of(std::process::id())? {
        return Err(5);
    }
    let process =
        Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(win)?);
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.map_err(win)?;
    let token = Handle(token);
    if !security::owners_peer(token.0, &security::current_sid()?)? {
        return Err(5);
    }
    let server = Server {
        pid,
        image: process_image(process.0)?,
    };
    if server.is_this_program() {
        Ok(server)
    } else {
        Err(5)
    }
}

fn read_frame(
    pipe: HANDLE,
    limit: usize,
    stop: Option<HANDLE>,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let mut header = [0; 4];
    transfer(pipe, &mut header, false, stop, deadline)?;
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 || len > limit {
        return Err(87);
    }
    let mut data = vec![0; len];
    transfer(pipe, &mut data, false, stop, deadline)?;
    Ok(data)
}

fn write_frame(pipe: HANDLE, data: &[u8], stop: Option<HANDLE>, deadline: Instant) -> Result<()> {
    let len = u32::try_from(data.len()).map_err(|_| 87u32)?;
    if len == 0 {
        return Err(87);
    }
    let mut frame = len.to_le_bytes().to_vec();
    frame.extend_from_slice(data);
    transfer(pipe, &mut frame, true, stop, deadline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    fn test_name(tag: &str) -> String {
        format!(
            r"\\.\pipe\GoodGood.Automation.Test.{tag}.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn the_owner_is_answered_one_request_per_connection() {
        let name = test_name("answer");
        let listener = Listener::open(&name).unwrap();
        let stopper = listener.stopper();
        let server = std::thread::spawn(move || {
            listener.serve(1024, |request, client| {
                // This process, as it started.
                assert_eq!(client.pid, std::process::id());
                assert_eq!(client.started, started(std::process::id()));
                assert!(client.started.is_some());
                [b"re: ", request].concat()
            })
        });
        for request in [&b"one"[..], b"two"] {
            let reply = ask(
                &name,
                request,
                1024,
                Duration::from_secs(5),
                Duration::from_secs(5),
            )
            .unwrap();
            assert_eq!(reply, [b"re: ", request].concat());
        }
        // Too long: hung up unanswered, and the next is answered still.
        assert!(
            ask(
                &name,
                &[0; 2048],
                1024,
                Duration::from_secs(5),
                Duration::from_secs(5)
            )
            .is_err()
        );
        assert_eq!(
            ask(
                &name,
                b"three",
                1024,
                Duration::from_secs(5),
                Duration::from_secs(5)
            )
            .unwrap(),
            b"re: three"
        );
        stopper.stop();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn large_messages_cross_pipe_buffers_and_respect_limits() {
        let name = test_name("large");
        let listener = Listener::open(&name).unwrap();
        let stopper = listener.stopper();
        let server =
            std::thread::spawn(move || listener.serve(128 * 1024, |request, _| request.to_vec()));
        let request: Vec<u8> = (0..100 * 1024).map(|i| (i % 251) as u8).collect();
        let reply = ask(
            &name,
            &request,
            128 * 1024,
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(reply, request);
        // A reply larger than the client accepts is refused as malformed.
        assert_eq!(
            ask(
                &name,
                &request[..1000],
                512,
                Duration::from_secs(5),
                Duration::from_secs(5)
            ),
            Err(87)
        );
        // A request larger than the server accepts is dropped unanswered.
        assert!(
            ask(
                &name,
                &[7; 128 * 1024 + 1],
                128 * 1024,
                Duration::from_secs(5),
                Duration::from_secs(5)
            )
            .is_err()
        );
        assert_eq!(
            ask(
                &name,
                b"small",
                128 * 1024,
                Duration::from_secs(5),
                Duration::from_secs(5)
            )
            .unwrap(),
            b"small"
        );
        stopper.stop();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn empty_and_zero_length_frames_are_refused() {
        let name = test_name("malformed");
        let listener = Listener::open(&name).unwrap();
        let stopper = listener.stopper();
        let server = std::thread::spawn(move || listener.serve(64, |request, _| request.to_vec()));
        // The client refuses to send an empty request.
        assert_eq!(
            ask(
                &name,
                b"",
                64,
                Duration::from_secs(5),
                Duration::from_secs(5)
            ),
            Err(87)
        );
        assert_eq!(
            ask(
                &name,
                b"ok",
                64,
                Duration::from_secs(5),
                Duration::from_secs(5)
            )
            .unwrap(),
            b"ok"
        );
        // A raw zero-length frame is rejected by the server.
        let raw = connect_within(&name, Duration::from_secs(5)).unwrap();
        let mut header = 0u32.to_le_bytes();
        transfer(
            raw.0,
            &mut header,
            true,
            None,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        drop(raw);
        assert_eq!(
            ask(
                &name,
                b"after",
                64,
                Duration::from_secs(5),
                Duration::from_secs(5)
            )
            .unwrap(),
            b"after"
        );
        stopper.stop();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn the_name_is_claimed_once_and_nothing_answers_without_it() {
        let name = test_name("claim");
        assert_eq!(
            ask(
                &name,
                b"x",
                16,
                Duration::from_millis(100),
                Duration::from_secs(1)
            ),
            Err(2)
        );
        let listener = Listener::open(&name).unwrap();
        assert!(Listener::open(&name).is_err());
        drop(listener);
        assert_eq!(
            ask(
                &name,
                b"x",
                16,
                Duration::from_millis(100),
                Duration::from_secs(1)
            ),
            Err(2)
        );
        // The name can be claimed again once released.
        let listener = Listener::open(&name).unwrap();
        drop(listener);
    }

    #[test]
    fn the_name_tells_identifier_session_and_user_apart() {
        let name = name("dev.goodgood.taskmanager.test").unwrap();
        assert!(name.starts_with(r"\\.\pipe\GoodGood.Automation.dev.goodgood.taskmanager.test."));
        assert!(name.ends_with(&security::current_sid().unwrap()));
        assert!(name.contains(&format!(".{}.", session_of(std::process::id()).unwrap())));
        assert_ne!(name, super::name("other").unwrap());
    }

    struct Child(std::process::Child);

    impl Child {
        fn spawn() -> Self {
            Self(
                std::process::Command::new("cmd.exe")
                    .args(["/d", "/c", "pause"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .creation_flags(0x08000000)
                    .spawn()
                    .unwrap(),
            )
        }
    }

    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn the_server_must_run_the_executable_this_process_runs() {
        assert!(same_program_path(
            r"C:\Apps\GoodGood.EXE",
            r"c:\apps\goodgood.exe"
        ));
        assert!(same_program_path(
            r"\\?\C:\Apps\goodgood.exe",
            r"C:\Apps\goodgood.exe"
        ));
        assert!(!same_program_path(
            r"C:\Apps\goodgood.exe",
            r"C:\Apps\other.exe"
        ));

        let current = std::env::current_exe().unwrap();
        let process = Handle(
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, std::process::id()) }
                .unwrap(),
        );
        let image = process_image(process.0).unwrap();
        assert!(same_program_path(&image, &current.to_string_lossy()));
        assert!(
            Server {
                pid: std::process::id(),
                image,
            }
            .is_this_program()
        );
        assert!(
            !Server {
                pid: 0,
                image: r"C:\Other\goodgood.exe".into(),
            }
            .is_this_program()
        );

        let child = Child::spawn();
        let other = Handle(
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, child.0.id()) }.unwrap(),
        );
        let image = process_image(other.0).unwrap();
        assert!(!same_program_path(&image, &current.to_string_lossy()));
        assert!(
            !Server {
                pid: child.0.id(),
                image,
            }
            .is_this_program()
        );
    }

    #[test]
    fn a_server_running_another_executable_is_refused() {
        const ENV: &str = "GOODGOOD_TEST_USER_PIPE_OTHER_SERVER";
        if let Ok(name) = std::env::var(ENV) {
            let listener = Listener::open(&name).unwrap();
            println!("READY");
            let _ = listener.serve(1024, |request, _| request.to_vec());
            return;
        }
        let current = std::env::current_exe().unwrap();
        let copied = std::env::temp_dir().join(format!(
            "goodgood-user-pipe-other-{}-{}.exe",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::copy(&current, &copied).unwrap();
        let name = test_name("other-image");
        let mut child = match std::process::Command::new(&copied)
            .args([
                "--exact",
                "user_pipe::tests::a_server_running_another_executable_is_refused",
                "--nocapture",
            ])
            .env(ENV, &name)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&copied);
                panic!("helper server could not start: {error}");
            }
        };
        let stdout = child.stdout.take().unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(|line| line.ok())
            {
                if line.trim() == "READY" {
                    let _ = ready_tx.send(());
                    break;
                }
            }
        });
        let ready = ready_rx.recv_timeout(Duration::from_secs(15)).is_ok();
        let result = if ready {
            ask(
                &name,
                b"ping",
                1024,
                Duration::from_secs(5),
                Duration::from_secs(5),
            )
        } else {
            Err(0)
        };
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        let _ = std::fs::remove_file(&copied);
        assert!(ready, "helper server from another executable did not start");
        assert_eq!(result, Err(5));
    }

    #[test]
    fn different_names_listen_independently() {
        let first = test_name("independent-a");
        let second = test_name("independent-b");
        assert_ne!(first, second);
        let a = Listener::open(&first).unwrap();
        let b = Listener::open(&second).unwrap();
        let stop_a = a.stopper();
        let stop_b = b.stopper();
        let server_a = std::thread::spawn(move || a.serve(64, |_, _| b"a".to_vec()));
        let server_b = std::thread::spawn(move || b.serve(64, |_, _| b"b".to_vec()));
        let query = |name: &str| {
            ask(
                name,
                b"q",
                64,
                Duration::from_secs(5),
                Duration::from_secs(5),
            )
            .unwrap()
        };
        assert_eq!(query(&first), b"a");
        assert_eq!(query(&second), b"b");
        stop_a.stop();
        stop_b.stop();
        server_a.join().unwrap().unwrap();
        server_b.join().unwrap().unwrap();
    }

    #[test]
    fn busy_stop_and_timeout_report_error_codes() {
        // Idle stop wakes the listener immediately.
        let idle_name = test_name("idle-stop");
        let idle = Listener::open(&idle_name).unwrap();
        let idle_stop = idle.stopper();
        let idle_server = std::thread::spawn(move || idle.serve(64, |_, _| b"x".to_vec()));
        std::thread::sleep(Duration::from_millis(50));
        let began = Instant::now();
        idle_stop.stop();
        idle_server.join().unwrap().unwrap();
        assert!(began.elapsed() < Duration::from_secs(2));

        let name = test_name("busy");
        let listener = Listener::open(&name).unwrap();
        let stopper = listener.stopper();
        let server = std::thread::spawn(move || {
            listener.serve(64, |_, _| {
                std::thread::sleep(Duration::from_millis(300));
                b"slow".to_vec()
            })
        });
        // Hold the only instance with a silent client.
        let held = connect_within(&name, Duration::from_secs(5)).unwrap();
        assert_eq!(
            ask(
                &name,
                b"q",
                64,
                Duration::from_millis(100),
                Duration::from_secs(1)
            ),
            Err(121)
        );
        assert_eq!(
            ask(&name, b"q", 64, Duration::ZERO, Duration::from_secs(1)),
            Err(1460)
        );
        // Stopping wakes the server from reading the silent client.
        let began = Instant::now();
        stopper.stop();
        server.join().unwrap().unwrap();
        assert!(began.elapsed() < Duration::from_secs(2));
        drop(held);

        // An answer slower than the client's timeout ends with 1460.
        let slow_name = test_name("slow-answer");
        let listener = Listener::open(&slow_name).unwrap();
        let slow_stop = listener.stopper();
        let server = std::thread::spawn(move || {
            listener.serve(64, |request, _| {
                std::thread::sleep(Duration::from_millis(400));
                request.to_vec()
            })
        });
        let began = Instant::now();
        assert_eq!(
            ask(
                &slow_name,
                b"q",
                64,
                Duration::from_secs(1),
                Duration::from_millis(100)
            ),
            Err(1460)
        );
        assert!(began.elapsed() < Duration::from_secs(2));
        slow_stop.stop();
        server.join().unwrap().unwrap();
    }
}
