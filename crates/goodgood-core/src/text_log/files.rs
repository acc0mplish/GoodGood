//! Known installation logs under the Windows folder.
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Known {
    Cbs,
    Dism,
    SetupAct,
    SetupErr,
    SetupApi,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Ready { size: u64, modified: i64 },
    Denied,
    Missing,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub known: Known,
    pub path: PathBuf,
    pub access: Access,
}
const FILES: [(Known, &[&str]); 5] = [
    (Known::Cbs, &["Logs", "CBS", "CBS.log"]),
    (Known::Dism, &["Logs", "DISM", "dism.log"]),
    (Known::SetupAct, &["Panther", "setupact.log"]),
    (Known::SetupErr, &["Panther", "setuperr.log"]),
    (Known::SetupApi, &["INF", "setupapi.dev.log"]),
];
impl Known {
    pub fn key(self) -> &'static str {
        match self {
            Known::Cbs => "cbs",
            Known::Dism => "dism",
            Known::SetupAct => "setupAct",
            Known::SetupErr => "setupErr",
            Known::SetupApi => "setupApi",
        }
    }
}
fn access(path: &Path) -> Access {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => return Access::Denied,
        Err(_) => return Access::Missing,
    };
    let Ok(meta) = file.metadata() else {
        return Access::Missing;
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|delta| i64::try_from(delta.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    Access::Ready {
        size: meta.len(),
        modified,
    }
}
pub fn list(windows: &Path) -> Vec<Entry> {
    if !windows.is_absolute() {
        return Vec::new();
    }
    FILES
        .iter()
        .map(|&(known, parts)| {
            let mut path = windows.to_path_buf();
            for &part in parts {
                path.push(part);
            }
            let access = access(&path);
            Entry {
                known,
                path,
                access,
            }
        })
        .collect()
}
pub fn windows_dir() -> Option<PathBuf> {
    let mut buffer = vec![0u16; 260];
    // SAFETY: buffer is writable and sized for the path returned by the API.
    let mut len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
    if len >= buffer.len() && len < 32_768 {
        buffer.resize(len + 1, 0);
        // SAFETY: buffer was resized for the length reported by the first call.
        len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
    }
    let wide = buffer.get(..len)?;
    if wide.is_empty() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(wide)))
}
#[cfg(test)]
mod tests {
    use super::{
        Access,
        Known::{self, Cbs, Dism, SetupAct, SetupApi, SetupErr},
        list, windows_dir,
    };
    use std::fs;
    use std::path::{Path, PathBuf};
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("gg-tf-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Dir(path)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn lists_known_files_in_order() {
        let root = Dir::new("files");
        fs::create_dir_all(root.0.join("Logs/CBS")).unwrap();
        fs::write(root.0.join("Logs/CBS/CBS.log"), b"abc").unwrap();
        let entries = list(&root.0);
        let known: Vec<Known> = entries.iter().map(|entry| entry.known).collect();
        let order = [Cbs, Dism, SetupAct, SetupErr, SetupApi];
        assert_eq!(known, order);
        assert_eq!(entries[0].path, root.0.join("Logs/CBS/CBS.log"));
        assert!(matches!(entries[0].access, Access::Ready { size: 3, .. }));
        for entry in entries.iter().skip(1) {
            assert_eq!(entry.access, Access::Missing);
        }
        let keys: Vec<&str> = order.iter().map(|known| known.key()).collect();
        assert_eq!(keys, ["cbs", "dism", "setupAct", "setupErr", "setupApi"]);
    }
    #[test]
    fn relative_windows_folder_lists_nothing() {
        assert!(list(Path::new("relative")).is_empty());
        assert!(list(Path::new("")).is_empty());
    }
    #[test]
    fn windows_dir_is_absolute() {
        let dir = windows_dir().unwrap();
        assert!(dir.is_absolute());
    }
}
