//! Whether the program files that processes run are digitally signed.
//!
//! Checked offline, on a thread of its own and by path: a file takes
//! anything from a tenth of a millisecond (its header tells that it carries
//! no signature) to seconds (it is read through and hashed). Certificate
//! revocation is not looked up, as that would go online. What the check says
//! is shown to the user; nothing is allowed or refused by it.
//!
//! A result belongs to a file as it was (`Stamp`). It is kept in memory only,
//! under the file's path and stamp: a file whose size, timestamps or identity
//! changed is checked again.

mod verify;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// What checking a program file told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Verified by the signature in the file.
    Embedded,
    /// Verified by a catalog installed in Windows, as Windows' own files are.
    Catalog,
    /// Neither the file nor a catalog has a signature for it.
    Unsigned,
    /// The file is not what was signed.
    Modified,
    /// Signed with a certificate this computer does not trust.
    Untrusted,
    /// Signed with a certificate that has expired, without a time stamp from
    /// before.
    Expired,
    /// The signature does not verify for another reason.
    Invalid,
    /// Signed, but the certificates above the signer's are not on this
    /// computer, and are not fetched: neither trusted nor known not to be.
    Unconfirmed,
    /// Not a file that can be told about: it could not be read, it is on
    /// another computer, it is not a program, or the catalogs could not be
    /// searched for it.
    Unknown,
}

impl State {
    pub fn verified(self) -> bool {
        matches!(self, Self::Embedded | Self::Catalog)
    }

    /// There is a signature, and it does not hold.
    pub fn invalid(self) -> bool {
        matches!(
            self,
            Self::Modified | Self::Untrusted | Self::Expired | Self::Invalid
        )
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::Catalog => "catalog",
            Self::Unsigned => "unsigned",
            Self::Modified => "modified",
            Self::Untrusted => "untrusted",
            Self::Expired => "expired",
            Self::Invalid => "invalid",
            Self::Unconfirmed => "unconfirmed",
            Self::Unknown => "unknown",
        }
    }
}

/// A program file's signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub state: State,
    /// Whom the certificate names. For a signature that does not verify this
    /// is only what it claims.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<Arc<str>>,
}

impl Signature {
    pub const fn unnamed(state: State) -> Self {
        Self {
            state,
            signer: None,
        }
    }
}

/// What tells a file from its later self without reading it: writing to it
/// or putting another in its place changes one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    /// The last write and the last change of the file's record, in FILETIME
    /// ticks. Programs set the first at will, the second less easily.
    written: i64,
    changed: i64,
    /// The volume the file lives on and its index there.
    volume: u32,
    file_id: u64,
}

/// What a look at a file came to.
#[derive(Debug)]
enum Look {
    /// The file is still the one of the stamp given.
    Unchanged,
    Checked(Stamp, Signature),
    /// Nothing can be told: `State::Unknown`.
    Unreadable,
}

/// Looks at the file at a path, which may have been checked with a stamp.
type Looks = dyn Fn(&str, Option<Stamp>) -> Look + Send + Sync;

/// Files waiting to be looked at. More are asked for again with a later
/// sample.
const MOST_WAITING: usize = 1024;

/// The most results kept in memory.
const MOST: usize = 4096;

struct Known {
    stamp: Option<Stamp>,
    /// When the file was checked, in Unix ms.
    checked: i64,
    /// Since when the file is known to be the one checked. A process that
    /// started later may run another file under the same path.
    confirmed: Option<Instant>,
    signature: Arc<Signature>,
}

#[derive(Default)]
struct Files {
    /// By lowercase path.
    known: HashMap<Box<str>, Known>,
    /// The keys of the files queued or being looked at.
    waiting: HashSet<Box<str>>,
    queue: VecDeque<Box<str>>,
    /// The background thread checks what processes run.
    enabled: bool,
    running: bool,
    closed: bool,
}

struct Shared {
    files: Mutex<Files>,
    wake: Condvar,
    /// Counts the files told about, so that a sample asks again for those it
    /// waits for only when there may be an answer.
    told: AtomicU64,
    looks: Box<Looks>,
    /// Whether the thread gives way to everything else. With made-up files
    /// it need not, and on a saturated machine it would not get to run.
    aside: bool,
    /// One file is verified at a time, whichever thread asked for it.
    verify: Mutex<()>,
}

/// The signatures of the program files seen, and the thread that checks them.
pub struct SignatureStore {
    shared: Arc<Shared>,
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_millis() as i64)
}

impl SignatureStore {
    /// A store that checks files with Windows' own signature checks. Nothing
    /// is read until something is checked.
    pub fn new() -> Arc<Self> {
        Self::with(Box::new(verify::look), true)
    }

    /// A store that checks nothing, for fixtures and tests.
    pub fn inactive() -> Arc<Self> {
        Self::with(Box::new(|_, _| Look::Unreadable), false)
    }

    fn with(looks: Box<Looks>, aside: bool) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::new(Shared {
                files: Mutex::default(),
                wake: Condvar::new(),
                told: AtomicU64::new(0),
                looks,
                aside,
                verify: Mutex::new(()),
            }),
        })
    }

    /// Has the programs processes run checked in the background, or no
    /// longer: what is known stays, and `check` still answers.
    pub fn set_enabled(&self, enabled: bool) {
        let start = {
            let mut files = self.shared.lock();
            if files.enabled == enabled {
                return;
            }
            files.enabled = enabled;
            if !enabled {
                files.waiting.clear();
                files.queue.clear();
            }
            enabled && !std::mem::replace(&mut files.running, true)
        };
        if start {
            let shared = self.shared.clone();
            let started = std::thread::Builder::new()
                .name("goodgood-signatures".into())
                .spawn(move || shared.work());
            if let Err(error) = started {
                self.shared.lock().running = false;
                crate::diagnostics::warn(
                    "signature worker creation",
                    crate::diagnostics::io(&error),
                );
            }
        }
        // Those waiting for an answer ask again.
        self.shared.told.fetch_add(1, Ordering::Release);
    }

    /// Changes whenever `get_or_request` may answer more than before.
    pub fn told(&self) -> u64 {
        self.shared.told.load(Ordering::Acquire)
    }

    /// The signature of the file at `path` as a process first seen at
    /// `since` runs it; has the file looked at when that is not known.
    pub fn get_or_request(&self, path: &str, since: Instant) -> Option<Arc<Signature>> {
        let key: Box<str> = path.to_lowercase().into();
        let mut files = self.shared.lock();
        if let Some(known) = files.known.get(&key)
            && known.confirmed.is_some_and(|at| at >= since)
        {
            return Some(known.signature.clone());
        }
        if files.enabled && files.waiting.len() < MOST_WAITING && files.waiting.insert(key) {
            files.queue.push_back(path.into());
            self.shared.wake.notify_one();
        }
        None
    }

    /// Checks the file at `path` now, on this thread.
    pub fn check(&self, path: &str) -> Arc<Signature> {
        self.shared.look(path)
    }
}

impl Drop for SignatureStore {
    fn drop(&mut self) {
        let mut files = self.shared.lock();
        files.closed = true;
        self.shared.wake.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Files> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Looks at a file and keeps what that told.
    fn look(&self, path: &str) -> Arc<Signature> {
        let key: Box<str> = path.to_lowercase().into();
        let now = unix_ms();
        for _ in 0..2 {
            let held = self.lock().known.get(&key).and_then(|known| known.stamp);
            let started = Instant::now();
            let told = {
                let _serial = self.verify.lock().unwrap_or_else(|e| e.into_inner());
                let look = || (self.looks)(path, held);
                if self.aside {
                    in_background(look)
                } else {
                    look()
                }
            };
            let mut files = self.lock();
            match told {
                Look::Unchanged => {
                    let Some(known) = files.known.get_mut(&key) else {
                        // Forgotten meanwhile: looked at as a new file.
                        drop(files);
                        continue;
                    };
                    known.confirmed = Some(started);
                    let signature = known.signature.clone();
                    self.answered(&mut files, &key);
                    return signature;
                }
                Look::Checked(stamp, signature) => {
                    let signature = Arc::new(signature);
                    files.known.insert(
                        key.clone(),
                        Known {
                            stamp: Some(stamp),
                            checked: now,
                            confirmed: Some(started),
                            signature: signature.clone(),
                        },
                    );
                    files.trim();
                    self.answered(&mut files, &key);
                    return signature;
                }
                Look::Unreadable => {
                    let signature = Arc::new(Signature::unnamed(State::Unknown));
                    files.known.insert(
                        key.clone(),
                        Known {
                            stamp: None,
                            checked: now,
                            confirmed: Some(started),
                            signature: signature.clone(),
                        },
                    );
                    files.trim();
                    self.answered(&mut files, &key);
                    return signature;
                }
            }
        }
        Arc::new(Signature::unnamed(State::Unknown))
    }

    fn answered(&self, files: &mut Files, key: &str) {
        files.waiting.remove(key);
        self.told.fetch_add(1, Ordering::Release);
    }

    /// The thread: every file is looked at once, one at a time.
    fn work(&self) {
        loop {
            let path = {
                let mut files = self.lock();
                loop {
                    if files.closed {
                        return;
                    }
                    if let Some(path) = files.queue.pop_front() {
                        break path;
                    }
                    files = self.wake.wait(files).unwrap_or_else(|e| e.into_inner());
                }
            };
            self.look(&path);
        }
    }
}

impl Files {
    /// Drops the results checked longest ago once there are too many.
    fn trim(&mut self) {
        if self.known.len() <= MOST {
            return;
        }
        let mut checked: Vec<(i64, Box<str>)> = self
            .known
            .iter()
            .map(|(path, known)| (known.checked, path.clone()))
            .collect();
        checked.sort();
        let over = self.known.len() - MOST;
        for (_, path) in checked.into_iter().take(over) {
            self.known.remove(&path);
        }
    }
}

/// Runs `work` so that it gives way to everything else.
fn in_background<T>(work: impl FnOnce() -> T) -> T {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    };
    let entered =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
    let result = work();
    if entered {
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    /// A disk of made-up files: each path's stamp and state. Counts looks that
    /// read the file.
    #[derive(Default)]
    struct Disk {
        files: Mutex<HashMap<String, (Stamp, State)>>,
        reads: AtomicU64,
    }

    impl Disk {
        fn put(&self, path: &str, size: u64, state: State) {
            let stamp = Stamp {
                size,
                written: 1,
                changed: 1,
                volume: 1,
                file_id: 1,
            };
            self.files
                .lock()
                .unwrap()
                .insert(path.to_lowercase(), (stamp, state));
        }

        fn update(&self, path: &str, change: impl FnOnce(&mut Stamp)) {
            let mut files = self.files.lock().unwrap();
            let entry = files.get_mut(&path.to_lowercase()).unwrap();
            change(&mut entry.0);
        }

        fn store(self: &Arc<Self>) -> Arc<SignatureStore> {
            let disk = self.clone();
            SignatureStore::with(
                Box::new(move |path, held| {
                    let Some(&(stamp, state)) =
                        disk.files.lock().unwrap().get(&path.to_lowercase())
                    else {
                        return Look::Unreadable;
                    };
                    if held == Some(stamp) {
                        return Look::Unchanged;
                    }
                    disk.reads.fetch_add(1, Ordering::Relaxed);
                    Look::Checked(stamp, Signature::unnamed(state))
                }),
                false,
            )
        }
    }

    /// How long a test waits for the thread, which a busy machine holds up.
    const PATIENT: std::time::Duration = std::time::Duration::from_secs(60);

    /// Asks as the samples do until the thread has told.
    fn told(store: &SignatureStore, path: &str, since: Instant) -> State {
        let deadline = Instant::now() + PATIENT;
        loop {
            if let Some(signature) = store.get_or_request(path, since) {
                return signature.state;
            }
            assert!(Instant::now() < deadline, "no answer for {path}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn the_background_tells_unsigned_files_and_queues_when_disabled() {
        let disk = Arc::new(Disk::default());
        disk.put("Tool.exe", 10, State::Unsigned);
        disk.put("App.exe", 20, State::Embedded);
        let store = disk.store();
        let since = Instant::now();
        assert!(store.get_or_request("Tool.exe", since).is_none());
        assert!(store.shared.lock().waiting.is_empty(), "turned off");

        store.set_enabled(true);
        let before = store.told();
        assert_eq!(told(&store, "Tool.exe", since), State::Unsigned);
        assert!(store.told() > before);
        assert_eq!(told(&store, "missing.exe", since), State::Unknown);
        // Read through on request, without waiting for the thread's turn.
        assert_eq!(store.check("App.exe").state, State::Embedded);
        assert_eq!(told(&store, "APP.EXE", since), State::Embedded);

        store.set_enabled(false);
        let files = store.shared.lock();
        assert!(files.waiting.is_empty() && files.queue.is_empty());
    }

    #[test]
    fn a_process_started_later_waits_until_its_file_is_the_one_checked() {
        let disk = Arc::new(Disk::default());
        disk.put("app.exe", 20, State::Embedded);
        let store = disk.store();
        store.check("app.exe");
        let later = Instant::now();
        assert!(store.get_or_request("app.exe", later).is_none());
        store.set_enabled(true);
        assert_eq!(told(&store, "app.exe", later), State::Embedded);
        assert_eq!(disk.reads.load(Ordering::Relaxed), 1, "the same file");

        // Another file in its place.
        {
            let mut files = disk.files.lock().unwrap();
            let entry = files.get_mut("app.exe").unwrap();
            entry.0.size = 21;
            entry.1 = State::Unsigned;
        }
        assert_eq!(told(&store, "app.exe", Instant::now()), State::Unsigned);
    }

    #[test]
    fn the_cache_key_covers_path_size_time_and_file_id() {
        let disk = Arc::new(Disk::default());
        disk.put("app.exe", 20, State::Embedded);
        let store = disk.store();
        store.check("app.exe");
        store.check("APP.EXE");
        assert_eq!(disk.reads.load(Ordering::Relaxed), 1, "same path and stamp");

        for change in [
            (|stamp: &mut Stamp| stamp.size += 1) as fn(&mut Stamp),
            |stamp| stamp.written += 1,
            |stamp| stamp.changed += 1,
            |stamp| stamp.file_id += 1,
            |stamp| stamp.volume += 1,
        ] {
            disk.update("app.exe", change);
            store.check("app.exe");
        }
        assert_eq!(disk.reads.load(Ordering::Relaxed), 6);

        disk.put("other.exe", 20, State::Unsigned);
        store.check("other.exe");
        assert_eq!(disk.reads.load(Ordering::Relaxed), 7, "another path");
    }

    #[test]
    fn the_cache_keeps_a_bounded_number_of_results() {
        let disk = Arc::new(Disk::default());
        for i in 0..=MOST {
            disk.put(&format!("file-{i}.exe"), 10, State::Unsigned);
        }
        let store = disk.store();
        for i in 0..=MOST {
            store.check(&format!("file-{i}.exe"));
        }
        let files = store.shared.lock();
        assert!(files.known.len() <= MOST, "{} results", files.known.len());
        assert!(!files.known.contains_key("file-0.exe"));
        assert!(files.known.contains_key(&*format!("file-{MOST}.exe")));
    }

    #[test]
    fn a_state_reads_as_it_is_written() {
        for state in [
            State::Embedded,
            State::Catalog,
            State::Unsigned,
            State::Modified,
            State::Untrusted,
            State::Expired,
            State::Invalid,
            State::Unconfirmed,
            State::Unknown,
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), state.as_str());
            assert!(!(state.verified() && state.invalid()));
        }
    }
}
