//! On-demand logical size scan of one volume's folder tree.
//!
//! The scan is read-only, never follows reparse points or symbolic links, and
//! reports unreadable folders instead of counting them as empty. Only the
//! largest files of each directory are kept for navigation; directory totals
//! include every regular file below them.

use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// Largest files kept for each directory, sorted by size when the directory
/// is closed.
pub const KEPT_FILES: usize = 200;
/// Largest child directories returned in one listing.
pub const LIST_LIMIT: usize = 200;

/// Cumulative counts while a scan is running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanProgress {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub denied: u64,
    pub reparse: u64,
}

/// Totals after a finished scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSummary {
    pub bytes: u64,
    pub files: u64,
    pub dirs: u64,
    pub denied: u64,
    pub reparse: u64,
}

/// Why a scan did not return a folder tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanError {
    Cancelled,
    InvalidVolume,
    RootUnavailable,
}

/// One child folder in a listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub denied: bool,
    pub reparse: bool,
}

/// One file kept in a listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
}

/// What one directory of a finished scan shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderListing {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub denied: bool,
    pub reparse: bool,
    pub dirs: Vec<FolderEntry>,
    pub files: Vec<FileEntry>,
    /// Child directories beyond `LIST_LIMIT`.
    pub omitted_dirs: u64,
    /// Files in this directory not kept in `files`.
    pub omitted_files: u64,
    /// All regular files directly in this directory.
    pub file_count: u64,
}

#[derive(Debug)]
struct DirNode {
    name: String,
    children: Vec<usize>,
    files: Vec<FileEntry>,
    file_count: u64,
    size: u64,
    denied: bool,
    reparse: bool,
}

/// The scanned directory tree, kept in memory only while its dialog is open.
#[derive(Debug)]
pub struct FolderTree {
    dirs: Vec<DirNode>,
    summary: FolderSummary,
}

impl FolderTree {
    /// Totals of the scan.
    pub fn summary(&self) -> FolderSummary {
        self.summary
    }

    /// The root directory's id; always 0.
    pub fn root_id(&self) -> u64 {
        0
    }

    /// One directory's largest children, sorted by size then name.
    pub fn listing(&self, id: u64) -> Option<FolderListing> {
        let node = self.dirs.get(usize::try_from(id).ok()?)?;
        let dirs = node
            .children
            .iter()
            .take(LIST_LIMIT)
            .map(|&child| {
                let entry = &self.dirs[child];
                FolderEntry {
                    id: child as u64,
                    name: entry.name.clone(),
                    size: entry.size,
                    denied: entry.denied,
                    reparse: entry.reparse,
                }
            })
            .collect::<Vec<_>>();
        let files = node.files.clone();
        Some(FolderListing {
            id,
            name: node.name.clone(),
            size: node.size,
            denied: node.denied,
            reparse: node.reparse,
            omitted_dirs: node.children.len().saturating_sub(dirs.len()) as u64,
            omitted_files: node.file_count.saturating_sub(files.len() as u64),
            file_count: node.file_count,
            dirs,
            files,
        })
    }
}

/// Whether `meta` is a reparse point or symbolic link that must not be
/// followed. Called on `symlink_metadata`, so links keep their own metadata.
fn is_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn finalize(dirs: &mut [DirNode], node: usize) {
    let children = &dirs[node].children;
    // Sorting needs the children's final sizes, available once the scan has
    // left this directory.
    let mut order = children.clone();
    order.sort_by(|&a, &b| {
        dirs[b]
            .size
            .cmp(&dirs[a].size)
            .then_with(|| {
                dirs[a]
                    .name
                    .to_lowercase()
                    .cmp(&dirs[b].name.to_lowercase())
            })
            .then_with(|| dirs[a].name.cmp(&dirs[b].name))
    });
    dirs[node].children = order;
    dirs[node].files.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Inserts `file` into the directory's largest-files list, keeping `KEPT_FILES`.
fn keep_file(files: &mut Vec<FileEntry>, file: FileEntry) {
    if files.len() < KEPT_FILES {
        files.push(file);
        return;
    }
    let Some((smallest, _)) = files
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.size.cmp(&b.size).then_with(|| b.name.cmp(&a.name)))
    else {
        return;
    };
    if file.size > files[smallest].size {
        files[smallest] = file;
    }
}

/// Scans the volume root `C:` without following links or crossing volumes.
pub fn scan_volume(
    letter: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<FolderTree, ScanError> {
    let upper = letter.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    if bytes.len() != 2 || !bytes[0].is_ascii_uppercase() || bytes[1] != b':' {
        return Err(ScanError::InvalidVolume);
    }
    let root = PathBuf::from(format!("{upper}\\"));
    scan_root(&root, &format!("{upper}\\"), cancel, progress)
}

/// Scans an arbitrary directory root, used by tests as well as volume scans.
/// `name` is the root's shown name.
pub fn scan_root(
    root: &Path,
    name: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<FolderTree, ScanError> {
    scan_root_with(root, name, cancel, progress, &|_| false)
}

fn scan_root_with(
    root: &Path,
    name: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ScanProgress),
    deny: &dyn Fn(&Path) -> bool,
) -> Result<FolderTree, ScanError> {
    let root_meta = fs::symlink_metadata(root).map_err(|_| ScanError::RootUnavailable)?;
    if !root_meta.is_dir() {
        return Err(ScanError::RootUnavailable);
    }
    let root_entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            let dirs = vec![DirNode {
                name: name.to_owned(),
                children: Vec::new(),
                files: Vec::new(),
                file_count: 0,
                size: 0,
                denied: true,
                reparse: false,
            }];
            progress(ScanProgress {
                denied: 1,
                ..Default::default()
            });
            return Ok(FolderTree {
                dirs,
                summary: FolderSummary {
                    denied: 1,
                    ..Default::default()
                },
            });
        }
        Err(_) => return Err(ScanError::RootUnavailable),
    };

    let mut dirs = vec![DirNode {
        name: name.to_owned(),
        children: Vec::new(),
        files: Vec::new(),
        file_count: 0,
        size: 0,
        denied: false,
        reparse: false,
    }];
    let mut summary = FolderSummary::default();
    let mut bytes_seen = 0u64;
    let mut stack = vec![(0usize, root_entries)];

    while let Some((node, entries)) = stack.last_mut() {
        if cancel.load(Ordering::Acquire) {
            return Err(ScanError::Cancelled);
        }
        let node = *node;
        let next = entries.next();
        let entry = match next {
            None => {
                let finished = stack.pop().map(|(node, _)| node).unwrap_or(0);
                finalize(&mut dirs, finished);
                if let Some((parent, _)) = stack.last() {
                    dirs[*parent].size = dirs[*parent].size.saturating_add(dirs[finished].size);
                }
                if stack.is_empty() {
                    break;
                }
                continue;
            }
            Some(Ok(entry)) => entry,
            Some(Err(error)) => {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    summary.denied = summary.denied.saturating_add(1);
                }
                progress(ScanProgress {
                    bytes: bytes_seen,
                    files: summary.files,
                    dirs: summary.dirs,
                    denied: summary.denied,
                    reparse: summary.reparse,
                });
                continue;
            }
        };
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(error) => {
                // A vanished entry is ordinary; an unreadable one is counted
                // instead of disappearing silently.
                if error.kind() != std::io::ErrorKind::NotFound {
                    summary.denied = summary.denied.saturating_add(1);
                }
                continue;
            }
        };
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let file_type = meta.file_type();
        if file_type.is_dir() {
            let reparse = is_reparse(&meta);
            let id = dirs.len();
            dirs.push(DirNode {
                name: file_name,
                children: Vec::new(),
                files: Vec::new(),
                file_count: 0,
                size: 0,
                denied: false,
                reparse,
            });
            dirs[node].children.push(id);
            summary.dirs = summary.dirs.saturating_add(1);
            if reparse {
                summary.reparse = summary.reparse.saturating_add(1);
            } else {
                let path = entry.path();
                let opened = if deny(&path) {
                    Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                } else {
                    fs::read_dir(&path)
                };
                if let Ok(children) = opened {
                    stack.push((id, children));
                } else {
                    // The folder is kept and marked, so the listing says why its
                    // size is unknown instead of presenting it as empty.
                    dirs[id].denied = true;
                    summary.denied = summary.denied.saturating_add(1);
                }
            }
        } else if file_type.is_file() {
            if is_reparse(&meta) {
                summary.reparse = summary.reparse.saturating_add(1);
            } else {
                let size = meta.len();
                dirs[node].file_count = dirs[node].file_count.saturating_add(1);
                dirs[node].size = dirs[node].size.saturating_add(size);
                summary.files = summary.files.saturating_add(1);
                bytes_seen = bytes_seen.saturating_add(size);
                keep_file(
                    &mut dirs[node].files,
                    FileEntry {
                        name: file_name,
                        size,
                    },
                );
            }
        } else if is_reparse(&meta) {
            summary.reparse = summary.reparse.saturating_add(1);
        }
        progress(ScanProgress {
            bytes: bytes_seen,
            files: summary.files,
            dirs: summary.dirs,
            denied: summary.denied,
            reparse: summary.reparse,
        });
    }
    progress(ScanProgress {
        bytes: bytes_seen,
        files: summary.files,
        dirs: summary.dirs,
        denied: summary.denied,
        reparse: summary.reparse,
    });
    summary.bytes = dirs[0].size;
    Ok(FolderTree { dirs, summary })
}

#[cfg(test)]
mod tests {
    use super::{
        FolderTree, KEPT_FILES, LIST_LIMIT, ScanError, ScanProgress, scan_root, scan_volume,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn temp(tag: &str) -> Temp {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "goodgood-disk-usage-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
    fn write(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn scan_totals_nested_sizes_and_zero_byte_items() {
        let t = temp("totals");
        write(&t.0.join("small.txt"), 3);
        write(&t.0.join("empty.txt"), 0);
        write(&t.0.join("alpha").join("one.bin"), 100);
        write(&t.0.join("alpha").join("zero"), 0);
        write(&t.0.join("alpha").join("deep").join("two.bin"), 50);
        write(&t.0.join("beta").join("three.bin"), 25);
        fs::create_dir(t.0.join("empty-dir")).unwrap();
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let tree = scan_root(&t.0, "root", &cancel, &mut |p| seen.push(p)).unwrap();
        assert_eq!(tree.summary().bytes, 178);
        assert_eq!(tree.summary().files, 6);
        assert_eq!(tree.summary().dirs, 4);
        let root = tree.listing(tree.root_id()).unwrap();
        assert_eq!(root.size, 178);
        let names = root
            .dirs
            .iter()
            .map(|entry| (entry.name.as_str(), entry.size))
            .collect::<Vec<_>>();
        assert_eq!(names, [("alpha", 150), ("beta", 25), ("empty-dir", 0)]);
        assert_eq!(
            root.files
                .iter()
                .map(|file| (file.name.as_str(), file.size))
                .collect::<Vec<_>>(),
            [("small.txt", 3), ("empty.txt", 0)]
        );
        let alpha = tree.listing(root.dirs[0].id).unwrap();
        assert_eq!(alpha.size, 150);
        assert_eq!(alpha.files.len(), 2);
        assert_eq!(
            alpha
                .files
                .iter()
                .map(|file| (file.name.as_str(), file.size))
                .collect::<Vec<_>>(),
            [("one.bin", 100), ("zero", 0)]
        );
        assert_eq!(alpha.dirs[0].name, "deep");
        // Progress is reported with the final counts too.
        assert_eq!(
            seen.last().copied().unwrap(),
            ScanProgress {
                bytes: 178,
                files: 6,
                dirs: 4,
                denied: 0,
                reparse: 0,
            }
        );
    }

    #[test]
    fn scan_keeps_the_largest_files_and_omits_the_rest() {
        let t = temp("largest");
        for index in 0..(KEPT_FILES + 5) {
            write(&t.0.join(format!("f{index:03}.bin")), index + 1);
        }
        let cancel = AtomicBool::new(false);
        let tree = scan_root(&t.0, "root", &cancel, &mut |_| {}).unwrap();
        let listing = tree.listing(0).unwrap();
        assert_eq!(listing.file_count as usize, KEPT_FILES + 5);
        assert_eq!(listing.files.len(), KEPT_FILES);
        assert_eq!(listing.omitted_files, 5);
        assert_eq!(listing.files[0].size, (KEPT_FILES + 5) as u64);
        assert!(listing.files.iter().all(|file| file.size >= 6));
        assert_eq!(
            listing.files.iter().map(|file| file.size).sum::<u64>() + (1..=5).sum::<u64>(),
            tree.summary().bytes
        );
        assert_eq!(tree.summary().files as usize, KEPT_FILES + 5);
    }

    #[test]
    fn children_are_sorted_by_size_and_listing_is_limited() {
        let t = temp("limit");
        for index in 0..(LIST_LIMIT + 3) {
            fs::create_dir(t.0.join(format!("d{index:03}"))).unwrap();
        }
        fs::create_dir(t.0.join("big")).unwrap();
        write(&t.0.join("big").join("payload.bin"), 10_000);
        let cancel = AtomicBool::new(false);
        let tree = scan_root(&t.0, "root", &cancel, &mut |_| {}).unwrap();
        let listing = tree.listing(0).unwrap();
        assert_eq!(listing.dirs.len(), LIST_LIMIT);
        assert_eq!(listing.omitted_dirs, 4);
        assert_eq!(listing.dirs[0].name, "big");
        assert_eq!(listing.dirs[0].size, 10_000);
        let big = tree.listing(listing.dirs[0].id).unwrap();
        assert_eq!(big.size, 10_000);
        assert_eq!(big.files[0].name, "payload.bin");
    }

    #[test]
    fn a_denied_or_reparse_folder_is_kept_marked_without_double_counting() {
        let mut tree = FolderTree {
            dirs: vec![
                super::DirNode {
                    name: "root".into(),
                    children: vec![1, 2],
                    files: Vec::new(),
                    file_count: 0,
                    size: 7,
                    denied: false,
                    reparse: false,
                },
                super::DirNode {
                    name: "locked".into(),
                    children: Vec::new(),
                    files: Vec::new(),
                    file_count: 0,
                    size: 0,
                    denied: true,
                    reparse: false,
                },
                super::DirNode {
                    name: "junction".into(),
                    children: Vec::new(),
                    files: Vec::new(),
                    file_count: 0,
                    size: 0,
                    denied: false,
                    reparse: true,
                },
            ],
            summary: super::FolderSummary {
                bytes: 7,
                denied: 1,
                reparse: 1,
                ..Default::default()
            },
        };
        super::finalize(&mut tree.dirs, 0);
        let root = tree.listing(0).unwrap();
        let locked_entry = root
            .dirs
            .iter()
            .find(|entry| entry.name == "locked")
            .unwrap();
        assert!(locked_entry.denied);
        assert!(!locked_entry.reparse);
        assert_eq!(locked_entry.size, 0);
        let junction = root
            .dirs
            .iter()
            .find(|entry| entry.name == "junction")
            .unwrap();
        assert!(junction.reparse);
        assert!(!junction.denied);
        assert_eq!(junction.size, 0);
        let locked = tree.listing(locked_entry.id).unwrap();
        assert!(locked.denied);
        assert!(locked.dirs.is_empty() && locked.files.is_empty());
        assert_eq!(tree.summary().denied, 1);
        assert_eq!(tree.summary().reparse, 1);
    }

    #[test]
    fn unreadable_folders_are_counted_marked_and_not_included_in_totals() {
        let t = temp("denied");
        write(&t.0.join("ok.bin"), 10);
        write(&t.0.join("blocked").join("hidden.bin"), 1000);
        write(&t.0.join("blocked").join("nested").join("more.bin"), 100);
        let cancel = AtomicBool::new(false);
        let blocked = t.0.join("blocked");
        let tree = super::scan_root_with(&t.0, "root", &cancel, &mut |_| {}, &|path| {
            path == blocked.as_path()
        })
        .unwrap();
        assert_eq!(tree.summary().bytes, 10);
        assert_eq!(tree.summary().files, 1);
        assert_eq!(tree.summary().dirs, 1);
        assert_eq!(tree.summary().denied, 1);
        let root = tree.listing(0).unwrap();
        let folder = root
            .dirs
            .iter()
            .find(|entry| entry.name == "blocked")
            .unwrap();
        assert!(folder.denied);
        assert_eq!(folder.size, 0);
        let listing = tree.listing(folder.id).unwrap();
        assert!(listing.denied);
        assert!(listing.dirs.is_empty() && listing.files.is_empty());
    }

    #[test]
    fn cancel_stops_the_scan_and_invalid_roots_are_reported() {
        let t = temp("cancel");
        for index in 0..64 {
            write(&t.0.join(format!("f{index}.bin")), 1);
        }
        let cancel = AtomicBool::new(true);
        assert_eq!(
            scan_root(&t.0, "root", &cancel, &mut |_| {}).unwrap_err(),
            ScanError::Cancelled
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let trigger = cancel.clone();
        let result = scan_root(&t.0, "root", &cancel, &mut |_| {
            trigger.store(true, Ordering::Release);
        });
        assert_eq!(result.unwrap_err(), ScanError::Cancelled);
        assert_eq!(
            scan_volume("CC:", &AtomicBool::new(false), &mut |_| {}).err(),
            Some(ScanError::InvalidVolume)
        );
        assert_eq!(
            scan_volume("1:", &AtomicBool::new(false), &mut |_| {}).err(),
            Some(ScanError::InvalidVolume)
        );
        assert_eq!(
            scan_root(
                &t.0.join("missing"),
                "missing",
                &AtomicBool::new(false),
                &mut |_| {}
            )
            .unwrap_err(),
            ScanError::RootUnavailable
        );
    }
}
