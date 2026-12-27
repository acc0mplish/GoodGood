//! Verify that a process connecting to the privileged pipe runs an allowed
//! GoodGood executable. The service image is the reference build: a client
//! must run the same build, either exactly or, in a development build, a copy
//! signed by the same development session.

#[cfg(debug_assertions)]
mod development;

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::{Arc, Mutex, OnceLock};

use sha2::{Digest, Sha256};
use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessImageFileMapping};
use windows::Win32::Foundation::{HANDLE, OBJ_DONT_REPARSE, UNICODE_STRING, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_NORMAL, FILE_EXECUTE, FILE_READ_ATTRIBUTES,
    FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, GetFileInformationByHandle, SYNCHRONIZE,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_NAME_NATIVE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::PWSTR;

use crate::util::{Result, io, win};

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

/// File identity and modification facts used as the verification cache key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    volume: u32,
    index: u64,
    len: u64,
    modified: u64,
}

impl FileStamp {
    fn from_info(info: &BY_HANDLE_FILE_INFORMATION) -> Self {
        Self {
            volume: info.dwVolumeSerialNumber,
            index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            len: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
            modified: (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
                | u64::from(info.ftLastWriteTime.dwLowDateTime),
        }
    }

    fn from_file(file: &File) -> Result<Self> {
        let handle = HANDLE(file.as_raw_handle());
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(win)?;
        Ok(Self::from_info(&info))
    }
}

/// Opens the executable the process actually maps at its native image path
/// without following a reparse point, and verifies the handle backs it.
fn image(process: HANDLE) -> Result<(File, FileStamp)> {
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
    .map_err(win)?;
    let bytes = u16::try_from(len * 2).map_err(|_| 5u32)?;
    if !local_image(&String::from_utf16(&buffer[..len as usize]).map_err(|_| 5u32)?) {
        return Err(5);
    }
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
        return Err(5);
    }
    let file = unsafe { File::from_raw_handle(handle.0) };
    if !mapped(process, handle) {
        return Err(5);
    }
    let stamp = FileStamp::from_file(&file)?;
    Ok((file, stamp))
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
        let (file, _) = image(unsafe { GetCurrentProcess() })?;
        Self::from_service(file)
    }

    fn from_service(mut file: File) -> Result<Self> {
        // The installed image is the trust anchor. Never take a key from
        // the connecting client, its environment or the working directory.
        #[cfg(debug_assertions)]
        if let Some(session) = development::Session::installed(&mut file)? {
            return Ok(Self::Watcher(session));
        }
        let stamp = FileStamp::from_file(&file)?;
        Ok(Self::Exact {
            len: stamp.len,
            digest: digest(file)?,
        })
    }

    fn matches(&self, file: File, stamp: &FileStamp) -> Result<bool> {
        match self {
            Self::Exact {
                len,
                digest: expected,
            } => {
                let actual = if stamp.len == *len {
                    Some(digest(file)?)
                } else {
                    None
                };
                Ok(image_matches(stamp.len, actual, *len, *expected))
            }
            #[cfg(debug_assertions)]
            Self::Watcher(session) => session.matches(file),
        }
    }

    #[cfg(test)]
    fn matches_process(&self, process: HANDLE) -> Result<bool> {
        let (file, stamp) = image(process)?;
        self.matches(file, &stamp)
    }
}

struct Entry {
    stamp: FileStamp,
    verified: OnceLock<Result<bool>>,
}

fn alive(process: HANDLE) -> bool {
    unsafe { WaitForSingleObject(process, 0) == WAIT_TIMEOUT }
}

/// Shared by all workers for one service lifetime. The expensive digest or
/// signature check is cached by the executable file's identity and modified
/// time. Each connection still authenticates both tokens independently.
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

    fn entry(&self, stamp: FileStamp) -> Arc<Entry> {
        const LIMIT: usize = 32;
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = entries.iter().position(|e| e.stamp == stamp) {
            let entry = entries.remove(index).unwrap();
            entries.push_back(entry.clone());
            return entry;
        }
        if entries.len() == LIMIT {
            entries.pop_front();
        }
        let entry = Arc::new(Entry {
            stamp,
            verified: OnceLock::new(),
        });
        entries.push_back(entry.clone());
        entry
    }

    /// Whether `process` maps an executable matching the service image.
    pub(crate) fn accepts(&self, process: HANDLE) -> Result<bool> {
        if !alive(process) {
            return Err(5);
        }
        let (file, stamp) = image(process)?;
        let entry = self.entry(stamp);
        // Concurrent first samples of one file share one read. No I/O under
        // the cache lock.
        let verified = entry.verified.get_or_init(|| {
            #[cfg(test)]
            self.checks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if !alive(process) {
                return Err(5);
            }
            self.build.matches(file, &stamp)
        });
        if verified.is_err() {
            // Retry transient file failures on the next request.
            self.entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|e| !Arc::ptr_eq(e, &entry));
        }
        if !alive(process) {
            return Err(5);
        }
        *verified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE,
    };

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
    fn image_decision_checks_both_length_and_digest() {
        let expected = [7u8; 32];
        assert!(image_matches(10, Some(expected), 10, expected));
        assert!(!image_matches(10, Some([8u8; 32]), 10, expected));
        assert!(!image_matches(11, Some(expected), 10, expected));
        assert!(!image_matches(10, None, 10, expected));
    }

    #[test]
    fn stamp_includes_file_identity_length_and_modification_time() {
        let base = BY_HANDLE_FILE_INFORMATION {
            dwVolumeSerialNumber: 1,
            nFileIndexHigh: 2,
            nFileIndexLow: 3,
            nFileSizeHigh: 0,
            nFileSizeLow: 4,
            ftLastWriteTime: windows::Win32::Foundation::FILETIME {
                dwLowDateTime: 5,
                dwHighDateTime: 0,
            },
            ..Default::default()
        };
        let original = FileStamp::from_info(&base);
        let mut volume = base;
        volume.dwVolumeSerialNumber = 2;
        assert_ne!(FileStamp::from_info(&volume), original);
        let mut index = base;
        index.nFileIndexLow = 9;
        assert_ne!(FileStamp::from_info(&index), original);
        let mut len = base;
        len.nFileSizeLow = 9;
        assert_ne!(FileStamp::from_info(&len), original);
        let mut modified = base;
        modified.ftLastWriteTime.dwHighDateTime = 1;
        assert_ne!(FileStamp::from_info(&modified), original);
        assert_eq!(FileStamp::from_info(&base), original);
    }

    #[test]
    fn the_mapped_image_and_exact_bytes_are_required() {
        use std::os::windows::io::AsRawHandle;
        let process = unsafe { GetCurrentProcess() };
        let (file, _) = image(process).unwrap();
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
    fn foreign_programs_are_rejected_and_checks_are_cached_by_file() {
        let clients = Clients::new().unwrap();
        let pid = std::process::id();
        let barrier = std::sync::Barrier::new(8);
        let start = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let handle = open(pid);
                    barrier.wait();
                    assert!(clients.accepts(handle).unwrap());
                });
            }
        });
        let first = start.elapsed();
        let start = Instant::now();
        for _ in 0..100 {
            assert!(clients.accepts(open(pid)).unwrap());
        }
        println!(
            "first wave={first:?}, 100 warm image checks={:?}",
            start.elapsed()
        );
        assert_eq!(clients.checks.load(Ordering::Relaxed), 1);

        let mut other = child();
        let foreign = open(other.0.id());
        assert!(!clients.accepts(foreign).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 2);
        other.0.kill().unwrap();
        other.0.wait().unwrap();
        // A held handle of an exited process is not accepted after reuse.
        assert!(clients.accepts(open(pid)).unwrap());
        assert_eq!(clients.checks.load(Ordering::Relaxed), 2);
    }
}
