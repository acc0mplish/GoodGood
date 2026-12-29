//! Whether the executable a process runs is still on disk and whether it
//! lives in a temporary directory.
//!
//! Only local paths are looked at: network (UNC) paths are skipped so an
//! unresponsive share never holds up sampling. Existence is checked on a
//! background thread, one path at a time, and kept for a short while; the
//! sampling thread only asks about paths and reads the latest answer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long an answer is trusted before the background thread checks again.
const RECHECK: Duration = Duration::from_secs(10);
const MOST_WAITING: usize = 1024;
const MOST: usize = 4096;

type Looks = dyn Fn(&str) -> Option<bool> + Send + Sync;

#[derive(Default)]
struct Files {
    /// Path (lowercase) to (when checked, whether it exists). None is unknown.
    known: HashMap<Box<str>, (Instant, Option<bool>)>,
    waiting: HashSet<Box<str>>,
    queue: VecDeque<Box<str>>,
    closed: bool,
}

struct Shared {
    files: Mutex<Files>,
    wake: Condvar,
    looks: Box<Looks>,
}

/// The executable files seen, checked off the sampling thread.
pub struct ImageStore {
    shared: Arc<Shared>,
    active: bool,
}

impl ImageStore {
    /// A store that checks local paths with the file system.
    pub fn new() -> Arc<Self> {
        Self::with(Box::new(check_on_disk), true)
    }

    /// A store that never looks at the disk, for fixtures.
    pub fn inactive() -> Arc<Self> {
        Self::with(Box::new(|_| None), false)
    }

    fn with(looks: Box<Looks>, active: bool) -> Arc<Self> {
        let shared = Arc::new(Shared {
            files: Mutex::new(Files::default()),
            wake: Condvar::new(),
            looks,
        });
        if active {
            let worker = shared.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("goodgood-image-state".into())
                .spawn(move || worker.work())
            {
                crate::diagnostics::warn(
                    "image state worker creation",
                    crate::diagnostics::io(&error),
                );
            }
        }
        Arc::new(Self { shared, active })
    }

    /// Whether the file at `path` is on disk; None while it has not been
    /// checked yet, for a UNC path, or when it cannot be told. Asking queues
    /// a check when needed, and returns a stale answer until the new one is in.
    pub fn get_or_request(&self, path: &str) -> Option<bool> {
        if !self.active || path.is_empty() || is_unc_path(path) {
            return None;
        }
        let key: Box<str> = path.to_lowercase().into();
        let mut files = self.shared.lock();
        if let Some((checked, value)) = files.known.get(&key) {
            if checked.elapsed() < RECHECK {
                return *value;
            }
            let value = *value;
            self.queue(&mut files, key, path);
            return value;
        }
        self.queue(&mut files, key, path);
        None
    }

    fn queue(&self, files: &mut Files, key: Box<str>, path: &str) {
        if files.waiting.len() < MOST_WAITING && !files.waiting.contains(&key) {
            files.waiting.insert(key);
            files.queue.push_back(path.into());
            self.shared.wake.notify_one();
        }
    }

    /// Checks a path now on the calling thread.
    pub fn check(&self, path: &str) -> Option<bool> {
        if is_unc_path(path) {
            return None;
        }
        (self.shared.looks)(path)
    }
}

impl Drop for ImageStore {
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
            let answer = (self.looks)(&path);
            let mut files = self.lock();
            let key: Box<str> = path.to_lowercase().into();
            files.known.insert(key.clone(), (Instant::now(), answer));
            files.waiting.remove(&key);
            if files.known.len() > MOST {
                let over = files.known.len() - MOST;
                let mut checked: Vec<(Instant, Box<str>)> = files
                    .known
                    .iter()
                    .map(|(path, (at, _))| (*at, path.clone()))
                    .collect();
                checked.sort_by_key(|(at, _)| *at);
                for (_, path) in checked.into_iter().take(over) {
                    files.known.remove(&path);
                }
            }
        }
    }
}

/// Whether `path` is a network (UNC) path, which is not looked at.
pub fn is_unc_path(path: &str) -> bool {
    let trimmed = path.trim();
    let slash = trimmed.replace('/', "\\");
    if let Some(rest) = slash.strip_prefix("\\\\?\\") {
        return rest.to_ascii_lowercase().starts_with("unc\\");
    }
    if slash.starts_with("\\\\.\\") {
        return false;
    }
    slash.starts_with("\\\\")
}

/// The directories whose files count as temporary: the user's temp directory
/// and the Windows directory's Temp folder.
fn temp_roots() -> Vec<String> {
    let mut roots = Vec::new();
    let user = std::env::temp_dir();
    if !user.as_os_str().is_empty() {
        roots.push(user.to_string_lossy().into_owned());
    }
    if let Ok(system_root) = std::env::var("SystemRoot")
        && !system_root.trim().is_empty()
    {
        roots.push(format!(
            "{}\\Temp",
            system_root.trim_end_matches(['\\', '/'])
        ));
    }
    roots
}

fn normalized(path: &str) -> String {
    let mut path = path.trim().replace('/', "\\");
    if let Some(rest) = path.strip_prefix("\\??\\") {
        path = rest.to_owned();
    } else if let Some(rest) = path.strip_prefix("\\\\?\\")
        && !rest.to_ascii_lowercase().starts_with("unc\\")
    {
        path = rest.to_owned();
    }
    path.to_lowercase()
}

/// Whether `path` is inside one of `roots`. Pure so the matching rules are
/// tested without a file system.
pub fn path_in_roots(path: &str, roots: &[String]) -> bool {
    let path = normalized(path);
    if path.is_empty() {
        return false;
    }
    roots.iter().any(|root| {
        let root = normalized(root);
        let root = root.trim_end_matches('\\');
        if root.is_empty() {
            return false;
        }
        path.strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('\\'))
    })
}

/// Whether a process's image path is inside the machine's temporary
/// directories.
pub fn in_temp_path(path: &str) -> bool {
    !is_unc_path(path) && path_in_roots(path, &temp_roots())
}

fn local_path(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = path.strip_prefix("\\??\\") {
        std::borrow::Cow::Owned(rest.to_owned())
    } else {
        std::borrow::Cow::Borrowed(path)
    }
}

/// Whether the file at `path` exists on disk: Some(true) or Some(false) for a
/// local path that can be told, None for a UNC path or an unreadable one.
pub fn check_on_disk(path: &str) -> Option<bool> {
    if path.is_empty() || is_unc_path(path) {
        return None;
    }
    let path = local_path(path);
    match std::fs::metadata(path.as_ref()) {
        Ok(_) => Some(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ImageStore, check_on_disk, in_temp_path, is_unc_path, path_in_roots, temp_roots};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[test]
    fn unc_paths_are_skipped_and_local_prefixes_are_not_network_paths() {
        assert!(is_unc_path(r"\\server\share\app.exe"));
        assert!(is_unc_path("//server/share/app.exe"));
        assert!(is_unc_path(r"\\?\UNC\server\share\app.exe"));
        assert!(!is_unc_path(r"\\?\C:\Windows\app.exe"));
        assert!(!is_unc_path(r"\\.\pipe\thing"));
        assert!(!is_unc_path(r"C:\Windows\app.exe"));
        assert!(!is_unc_path(r"\??\C:\Windows\app.exe"));
    }

    #[test]
    fn temp_matching_respects_directory_boundaries_and_case() {
        let roots = vec![
            r"C:\Users\Me\AppData\Local\Temp".into(),
            r"C:\Windows\Temp".into(),
        ];
        assert!(path_in_roots(
            r"C:\Users\Me\AppData\Local\Temp\build\a.exe",
            &roots
        ));
        assert!(path_in_roots(
            r"c:/users/me/appdata/local/temp/a.exe",
            &roots
        ));
        assert!(path_in_roots(r"\\?\C:\Windows\Temp\x.exe", &roots));
        assert!(!path_in_roots(
            r"C:\Users\Me\AppData\Local\Temp2\a.exe",
            &roots
        ));
        assert!(!path_in_roots(r"C:\Users\Me\AppData\Local\Temp", &roots));
        assert!(!path_in_roots(r"C:\Program Files\a.exe", &roots));
        assert!(!path_in_roots(r"\\server\Temp\a.exe", &roots));
        assert!(!in_temp_path(r"\\server\Temp\a.exe"));
        // The system's temp roots include a Temp folder under SystemRoot.
        let roots = temp_roots();
        if let Ok(system_root) = std::env::var("SystemRoot")
            && !system_root.trim().is_empty()
        {
            let path = format!(
                r"{}\Temp\example.exe",
                system_root.trim_end_matches(['\\', '/'])
            );
            assert!(path_in_roots(&path, &roots));
        }
    }

    #[test]
    fn a_local_file_is_found_while_present_and_missing_after_removal() {
        let folder = std::env::temp_dir().join(format!("goodgood-image-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("probe.exe");
        std::fs::write(&file, b"x").unwrap();
        let path = file.to_string_lossy().into_owned();
        assert_eq!(check_on_disk(&path), Some(true));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(check_on_disk(&path), Some(false));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(check_on_disk(r"\\server\share\probe.exe"), None);
    }

    #[test]
    fn the_background_worker_answers_a_queued_path() {
        let seen: Arc<Mutex<HashMap<String, Option<bool>>>> = Arc::default();
        let record = seen.clone();
        let shared = Arc::new(Mutex::new(HashMap::new()));
        let lookup = shared.clone();
        let store = ImageStore::with(
            Box::new(move |path: &str| {
                let answer = record.lock().unwrap().get(path).copied().flatten();
                lookup.lock().unwrap().insert(path.to_owned(), ());
                answer
            }),
            true,
        );
        seen.lock()
            .unwrap()
            .insert(r"C:\gone\app.exe".into(), Some(false));
        assert_eq!(store.get_or_request(r"C:\gone\app.exe"), None);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut answer = None;
        while Instant::now() < deadline {
            answer = store.get_or_request(r"C:\gone\app.exe");
            if answer.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(answer, Some(false));
        assert!(shared.lock().unwrap().contains_key(r"C:\gone\app.exe"));
        assert_eq!(store.get_or_request(r"\\server\share\a.exe"), None);
    }
}
