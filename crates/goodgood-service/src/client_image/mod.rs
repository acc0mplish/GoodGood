//! Verify that a process connecting to the privileged pipe runs an allowed
//! GoodGood executable. The service image is the reference build: a client
//! must run the same build, either exactly or, in a development build, a copy
//! signed by the same development session.

#[cfg(debug_assertions)]
mod development;

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::os::windows::io::FromRawHandle;
use std::sync::{Arc, Mutex, OnceLock};

use sha2::{Digest, Sha256};
use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessImageFileMapping};
use windows::Win32::Foundation::{
    CompareObjectHandles, HANDLE, OBJ_DONT_REPARSE, UNICODE_STRING, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_NORMAL, FILE_EXECUTE, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE,
    FILE_SHARE_READ, SYNCHRONIZE,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_NAME_NATIVE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::PWSTR;

use crate::util::{Handle, Result, io, win};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageError {
    NotLocal,
    Code(u32),
}

impl ImageError {
    fn code(self) -> u32 {
        match self {
            Self::NotLocal => 5,
            Self::Code(code) => code,
        }
    }
}

/// Use the native image name, never a path supplied in the request. Avoid
/// DOS-device translation, network access, streams and directory traversal.
fn local_image(name: &str) -> bool {
    let Some((volume, path)) = name
        .strip_prefix(r"\Device\HarddiskVolume")
        .and_then(|name| name.split_once('\\'))
    else {
        return false;
    };
    !volume.is_empty()
        && volume.bytes().all(|c| c.is_ascii_digit())
        && !path.contains([':', '/', '\0'])
        && path
            .split('\\')
            .all(|part| !matches!(part, "" | "." | ".."))
        && path
            .as_bytes()
            .last_chunk::<4>()
            .is_some_and(|s| s.eq_ignore_ascii_case(b".exe"))
}

/// A native image path on a local volume can be opened and pinned; other
/// paths, such as a mapped network share, may change after verification.
fn local_only(name: &str) -> std::result::Result<(), ImageError> {
    if local_image(name) {
        Ok(())
    } else {
        Err(ImageError::NotLocal)
    }
}

/// Maps the result of opening the mapped image to the client verdict. A
/// client running from a network volume is refused like a different image, so
/// the service sends the mismatch reply and the host classifies it as
/// `CLIENT_MISMATCH`. Other failures fail closed without that reply.
fn refusal<T>(result: std::result::Result<T, ImageError>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ImageError::NotLocal) => Ok(None),
        Err(ImageError::Code(code)) => Err(code),
    }
}

/// ProcessImageFileMapping (44) compares an input file handle with the
/// executable backing the process. A replaced image must never authenticate
/// on the strength of the replacement's bytes.
fn mapped(process: HANDLE, mut file: HANDLE) -> bool {
    unsafe {
        NtQueryInformationProcess(
            process,
            ProcessImageFileMapping,
            (&raw mut file).cast(),
            size_of::<HANDLE>() as u32,
            std::ptr::null_mut(),
        )
        .0 == 0
    }
}

/// Opens the executable the process actually maps at its native image path
/// without following a reparse point, and verifies the handle backs it.
fn image(process: HANDLE) -> std::result::Result<File, ImageError> {
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_NATIVE,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(|error| ImageError::Code(win(error)))?;
    let bytes = u16::try_from(len * 2).map_err(|_| ImageError::Code(5))?;
    let name = String::from_utf16(&buffer[..len as usize]).map_err(|_| ImageError::Code(5))?;
    local_only(&name)?;
    let mut name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: PWSTR(buffer.as_mut_ptr()),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        ObjectName: &mut name,
        Attributes: OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut handle = HANDLE::default();
    let mut iosb = IO_STATUS_BLOCK::default();
    // No write sharing. The same handle is checked and read, and released
    // immediately after hashing so upgrades need not wait for client exit.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | FILE_EXECUTE | SYNCHRONIZE,
            &attrs,
            &mut iosb,
            None,
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
            None,
            0,
        )
    };
    if status.0 != 0 {
        return Err(ImageError::Code(5));
    }
    let file = unsafe { File::from_raw_handle(handle.0) };
    if !mapped(process, handle) {
        return Err(ImageError::Code(5));
    }
    Ok(file)
}

fn digest(mut file: impl Read) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(io)?;
        if read == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buffer[..read]);
    }
}

fn image_matches(
    len: u64,
    digest: Option<[u8; 32]>,
    expected_len: u64,
    expected_digest: [u8; 32],
) -> bool {
    len == expected_len && digest == Some(expected_digest)
}

enum Build {
    Exact {
        len: u64,
        digest: [u8; 32],
    },
    #[cfg(debug_assertions)]
    Watcher(development::Session),
}

impl Build {
    fn current() -> Result<Self> {
        Self::from_service(image(unsafe { GetCurrentProcess() }).map_err(ImageError::code)?)
    }

    fn from_service(mut file: File) -> Result<Self> {
        // The installed image is the trust anchor. Never take a key from
        // the connecting client, its environment or the working directory.
        #[cfg(debug_assertions)]
        if let Some(session) = development::Session::installed(&mut file)? {
            return Ok(Self::Watcher(session));
        }
        let len = file.metadata().map_err(io)?.len();
        Ok(Self::Exact {
            len,
            digest: digest(file)?,
        })
    }

    fn matches(&self, file: File) -> Result<bool> {
        match self {
            Self::Exact {
                len,
                digest: expected,
            } => {
                let file_len = file.metadata().map_err(io)?.len();
                let actual = if file_len == *len {
                    Some(digest(file)?)
                } else {
                    None
                };
                Ok(image_matches(file_len, actual, *len, *expected))
            }
            #[cfg(debug_assertions)]
            Self::Watcher(session) => session.matches(file),
        }
    }

    fn matches_process(&self, process: HANDLE) -> Result<bool> {
        let Some(file) = refusal(image(process))? else {
            return Ok(false);
        };
        self.matches(file)
    }
}

struct Entry {
    pid: u32,
    process: Handle,
    verified: OnceLock<Result<bool>>,
}

fn alive(process: HANDLE) -> bool {
    unsafe { WaitForSingleObject(process, 0) == WAIT_TIMEOUT }
}

/// Shared by all workers for one service lifetime. Only the image check is
/// cached, per running process instance: file metadata can be made to look
/// unchanged by in-place edits, while a running process maps one image file
/// for its whole lifetime. Each connection still authenticates both tokens
/// independently.
pub(crate) struct Clients {
    build: Build,
    entries: Mutex<VecDeque<Arc<Entry>>>,
    #[cfg(test)]
    checks: std::sync::atomic::AtomicUsize,
}

impl Clients {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            build: Build::current()?,
            entries: Mutex::default(),
            #[cfg(test)]
            checks: Default::default(),
        })
    }

    fn entry(&self, pid: u32, process: Handle) -> Arc<Entry> {
        const LIMIT: usize = 32;
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        // Drop entries of processes that already ended so their process
        // objects are not kept alive by this service.
        entries.retain(|e| alive(e.process.0));
        if let Some(index) = entries.iter().position(|e| {
            e.pid == pid && unsafe { CompareObjectHandles(e.process.0, process.0).as_bool() }
        }) {
            let entry = entries.remove(index).unwrap();
            entries.push_back(entry.clone());
            return entry;
        }
        if entries.len() == LIMIT {
            entries.pop_front();
        }
        let entry = Arc::new(Entry {
            pid,
            process,
            verified: OnceLock::new(),
        });
        entries.push_back(entry.clone());
        entry
    }

    /// Whether `process` maps an executable matching the service image.
    pub(crate) fn accepts(&self, pid: u32, process: Handle) -> Result<bool> {
        let entry = self.entry(pid, process);
        // Concurrent first samples of one process share one check. No I/O
        // under the cache lock.
        let verified = entry.verified.get_or_init(|| {
            #[cfg(test)]
            self.checks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.build.matches_process(entry.process.0)
        });
        if verified.is_err() {
            // Retry transient file failures on the next request.
            self.entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|e| !Arc::ptr_eq(e, &entry));
        }
        // Only an actual mismatch is a sticky compatibility failure in the
        // host. An unreadable image or an exited process fails closed.
        if !alive(entry.process.0) {
            return Err(5);
        }
        *verified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    const CHILD_ENV: &str = "GOODGOOD_CLIENT_IMAGE_CHILD";

    fn open(pid: u32) -> HANDLE {
        unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }.unwrap()
    }

    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn child() -> Child {
        Child(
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

    fn same_image_child(exe: &Path) -> Child {
        Child(
            std::process::Command::new(exe)
                .args([
                    "--exact",
                    "client_image::tests::blocking_child",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD_ENV, "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        )
    }

    #[test]
    fn blocking_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        let mut byte = [0u8; 1];
        let _ = std::io::stdin().read(&mut byte);
    }

    #[test]
    fn local_paths_are_required() {
        assert!(local_image(
            r"\Device\HarddiskVolume42\My folder\GoodGood x64.EXE"
        ));
        for name in [
            r"\Device\Mup\server\share\goodgood.exe",
            r"\Device\HarddiskVolumeX\goodgood.exe",
            r"\Device\HarddiskVolume1\..\goodgood.exe",
            r"\Device\HarddiskVolume1\goodgood.exe:stream.exe",
            r"\Device\HarddiskVolume1\\goodgood.exe",
            r"C:\goodgood.exe",
        ] {
            assert!(!local_image(name), "{name}");
        }
    }

    #[test]
    fn a_network_image_path_is_refused_like_a_different_image() {
        let network = r"\Device\Mup\server\share\goodgood.exe";
        assert_eq!(local_only(network), Err(ImageError::NotLocal));
        assert_eq!(refusal(local_only(network)), Ok(None));
        let local = r"\Device\HarddiskVolume1\GoodGood\goodgood.exe";
        assert_eq!(refusal(local_only(local)), Ok(Some(())));
        assert_eq!(refusal::<()>(Err(ImageError::Code(5))), Err(5));
    }

    #[test]
    fn image_decision_checks_both_length_and_digest() {
        let expected = [7u8; 32];
        assert!(image_matches(10, Some(expected), 10, expected));
        assert!(!image_matches(10, Some([8u8; 32]), 10, expected));
        assert!(!image_matches(11, Some(expected), 10, expected));
        assert!(!image_matches(10, None, 10, expected));
    }

    #[test]
    fn the_mapped_image_and_exact_bytes_are_required() {
        let process = unsafe { GetCurrentProcess() };
        let file = image(process).unwrap();
        let own = HANDLE(file.as_raw_handle());
        assert!(mapped(process, own));
        let other = child();
        let other_handle = HANDLE(other.0.as_raw_handle());
        assert!(!mapped(other_handle, own));
        let mut build = Build::from_service(file).unwrap();
        assert!(build.matches_process(process).unwrap());
        match &mut build {
            Build::Exact { digest, .. } => digest[31] ^= 1,
            #[cfg(debug_assertions)]
            Build::Watcher(_) => panic!("unexpected signature on the test binary"),
        }
        assert!(!build.matches_process(process).unwrap());
    }

    #[test]
    fn one_check_per_process_instance_and_never_pid_alone() {
        let clients = Clients::new().unwrap();
        let pid = std::process::id();
        let barrier = std::sync::Barrier::new(8);
        let start = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let handle = open(pid);
                    barrier.wait();
                    assert!(clients.accepts(pid, Handle(handle)).unwrap());
                });
            }
        });
        let first = start.elapsed();
        let start = Instant::now();
        for _ in 0..100 {
            assert!(clients.accepts(pid, Handle(open(pid))).unwrap());
        }
        println!(
            "first wave={first:?}, 100 warm process checks={:?}",
            start.elapsed()
        );
        assert_eq!(clients.checks.load(Ordering::Relaxed), 1);

        let mut other = child();
        let foreign = open(other.0.id());
        // The same numeric PID alone is not enough: a different process
        // object is checked again, and its foreign image is rejected.
        assert!(!clients.accepts(pid, Handle(foreign)).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 2);
        other.0.kill().unwrap();
        other.0.wait().unwrap();
        // The ended process's entry is dropped on the next connection.
        assert!(clients.accepts(pid, Handle(open(pid))).unwrap());
        assert_eq!(clients.entries.lock().unwrap().len(), 1);
        assert_eq!(clients.checks.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn another_process_running_the_same_image_is_checked_again() {
        let clients = Clients::new().unwrap();
        let own = std::process::id();
        assert!(clients.accepts(own, Handle(open(own))).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 1);

        let child = same_image_child(&std::env::current_exe().unwrap());
        let pid = child.0.id();
        assert!(clients.accepts(pid, Handle(open(pid))).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 2);
        drop(child);
        assert!(clients.accepts(own, Handle(open(own))).unwrap());
        assert_eq!(clients.entries.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_same_size_same_time_in_place_replacement_is_checked_for_a_new_process() {
        let root =
            std::env::temp_dir().join(format!("goodgood-image-{}", crate::taskmgr::id().unwrap()));
        fs::create_dir(&root).unwrap();
        let copy = root.join("goodgood-copy.exe");
        fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
        let original = fs::metadata(&copy).unwrap();
        let len = original.len();
        let modified = original.modified().unwrap();
        let clients = Clients::new().unwrap();

        let first = same_image_child(&copy);
        let pid = first.0.id();
        assert!(clients.accepts(pid, Handle(open(pid))).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 1);
        drop(first);

        // Change the copy in place: same file number, same length, and the
        // original modification time restored.
        {
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&copy)
                .unwrap();
            let mut header = [0u8; 0x100];
            file.read_exact(&mut header).unwrap();
            let e_lfanew = u32::from_le_bytes(header[0x3C..0x40].try_into().unwrap()) as usize;
            let offset = if e_lfanew > 0x48 { e_lfanew - 8 } else { 0x40 };
            file.seek(SeekFrom::Start(offset as u64)).unwrap();
            let mut byte = [0u8; 1];
            file.read_exact(&mut byte).unwrap();
            byte[0] ^= 1;
            file.seek(SeekFrom::Start(offset as u64)).unwrap();
            file.write_all(&byte).unwrap();
            file.sync_all().unwrap();
            file.set_modified(modified).unwrap();
        }
        let changed = fs::metadata(&copy).unwrap();
        assert_eq!(changed.len(), len);
        assert_eq!(changed.modified().unwrap(), modified);

        let second = same_image_child(&copy);
        let pid = second.0.id();
        assert!(!clients.accepts(pid, Handle(open(pid))).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 2);
        drop(second);
        fs::remove_file(&copy).unwrap();
        fs::remove_dir(&root).unwrap();
    }
}
