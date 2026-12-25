//! Where the replaced values are kept until they are put back.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::PCWSTR;

use super::{Error, Setting};

pub const SCHEMA: u32 = 1;

/// No record comes near this; a larger file is not one of ours.
const LIMIT: usize = 256 * 1024;
const LOCK: &str = "lock";

const ERROR_INVALID_DATA: u32 = 13;
const ERROR_FILE_TOO_LARGE: u32 = 223;

/// The changes of one item, written before the first of them is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub schema: u32,
    /// Increases with every record; undoing goes backwards.
    pub sequence: u64,
    pub item: String,
    /// Unix ms.
    pub at: i64,
    pub state: State,
    pub values: Vec<Saved>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Saved, and perhaps partly written: the process may have ended here.
    Started,
    Applied,
    /// Applying failed and what was written was put back.
    Reverted,
    RolledBack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Saved {
    /// A `targets` id.
    pub target: String,
    pub before: Setting,
    pub after: Setting,
}

pub trait Store {
    /// All records, oldest first. A damaged record is an error, not skipped.
    fn records(&self) -> Result<Vec<Record>, Error>;
    /// Writes a record durably, replacing the one with its sequence.
    fn put(&self, record: &Record) -> Result<(), Error>;
}

/// One JSON file per record, named by its sequence, in a folder the caller has
/// prepared and protected. Holding it locks out every other process that would
/// change settings at the same time.
pub struct Directory {
    path: PathBuf,
    _lock: File,
}

impl Directory {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let folder = fs::symlink_metadata(path).map_err(|e| failed("store folder", &e))?;
        let attributes = folder.file_attributes();
        if attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
            || attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return Err(Error::new("store folder", ERROR_INVALID_DATA));
        }
        let lock = open_plain(
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0),
            &path.join(LOCK),
            "store lock",
        )?;
        Ok(Self {
            path: path.to_path_buf(),
            _lock: lock,
        })
    }

    fn read(&self, name: &str) -> Result<Record, Error> {
        const OPERATION: &str = "record read";
        let sequence = name
            .strip_suffix(".json")
            .filter(|stem| stem.len() == 20 && stem.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|stem| stem.parse::<u64>().ok())
            .ok_or(Error::new(OPERATION, ERROR_INVALID_DATA))?;
        let file = open_plain(
            OpenOptions::new().read(true),
            &self.path.join(name),
            OPERATION,
        )?;
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| failed(OPERATION, &e))?;
        if bytes.len() > LIMIT {
            return Err(Error::new(OPERATION, ERROR_FILE_TOO_LARGE));
        }
        serde_json::from_slice::<Record>(&bytes)
            .ok()
            .filter(|record| record.schema == SCHEMA && record.sequence == sequence)
            .ok_or(Error::new(OPERATION, ERROR_INVALID_DATA))
    }
}

impl Store for Directory {
    fn records(&self) -> Result<Vec<Record>, Error> {
        let failed = |e| failed("record list", &e);
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.path).map_err(failed)? {
            let name = entry.map_err(failed)?.file_name();
            let name = name.to_string_lossy();
            // The lock, and a write that never replaced its record.
            if name.ends_with(".json") {
                records.push(self.read(&name)?);
            }
        }
        records.sort_by_key(|record| record.sequence);
        Ok(records)
    }

    fn put(&self, record: &Record) -> Result<(), Error> {
        const OPERATION: &str = "record write";
        let bytes =
            serde_json::to_vec(record).map_err(|_| Error::new(OPERATION, ERROR_INVALID_DATA))?;
        // What could not be read back must not be taken as saved.
        if bytes.len() > LIMIT {
            return Err(Error::new(OPERATION, ERROR_FILE_TOO_LARGE));
        }
        let name = format!("{:020}.json", record.sequence);
        let temporary = self.path.join(format!("{name}.tmp"));
        match fs::remove_file(&temporary) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(OPERATION, &e)),
            _ => {}
        }
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&temporary)
            // `sync_all` is FlushFileBuffers.
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .map_err(|e| failed(OPERATION, &e))
            .and_then(|()| replace(&temporary, &self.path.join(name)));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }
}

/// Opens a file that is nothing but itself: no link to follow, and no second
/// name through which it could be changed from elsewhere.
fn open_plain(
    options: &mut OpenOptions,
    path: &Path,
    operation: &'static str,
) -> Result<File, Error> {
    let file = options
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|e| failed(operation, &e))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| Error::new(operation, win32(&e)))?;
    let other = FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0;
    if info.dwFileAttributes & other != 0 || info.nNumberOfLinks != 1 {
        return Err(Error::new(operation, ERROR_INVALID_DATA));
    }
    Ok(file)
}

fn replace(from: &Path, to: &Path) -> Result<(), Error> {
    let wide =
        |path: &Path| -> Vec<u16> { OsString::from(path).encode_wide().chain(Some(0)).collect() };
    let (from, to) = (wide(from), wide(to));
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| Error::new("record replace", win32(&e)))
}

fn failed(operation: &'static str, error: &io::Error) -> Error {
    Error::new(
        operation,
        error
            .raw_os_error()
            .map_or(ERROR_INVALID_DATA, |code| code as u32),
    )
}

fn win32(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        code & 0xffff
    } else {
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, removed however the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "goodgood-remedy-store-{tag}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn record(&self, sequence: u64) -> PathBuf {
            self.0.join(format!("{sequence:020}.json"))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record(sequence: u64, state: State) -> Record {
        Record {
            schema: SCHEMA,
            sequence,
            item: "W-13".into(),
            at: 1,
            state,
            values: vec![Saved {
                target: "lsa.limitBlankPasswordUse".into(),
                before: Setting::Missing,
                after: Setting::Number(1),
            }],
        }
    }

    #[test]
    fn records_come_back_in_order_and_a_second_write_replaces_the_first() {
        let folder = Folder::new("order");
        let store = Directory::open(&folder.0).unwrap();
        for sequence in [10, 2] {
            store.put(&record(sequence, State::Started)).unwrap();
        }
        store.put(&record(2, State::Applied)).unwrap();
        assert_eq!(
            store.records().unwrap(),
            [record(2, State::Applied), record(10, State::Started)]
        );
    }

    #[test]
    fn only_one_holds_the_store_at_a_time() {
        let folder = Folder::new("lock");
        let first = Directory::open(&folder.0).unwrap();
        assert!(Directory::open(&folder.0).is_err());
        drop(first);
        assert!(Directory::open(&folder.0).is_ok());
    }

    /// A process that ended while writing leaves its temporary file behind:
    /// the record it would have replaced is still the truth.
    #[test]
    fn an_unfinished_write_is_ignored_and_does_not_stop_the_next() {
        let folder = Folder::new("unfinished");
        let store = Directory::open(&folder.0).unwrap();
        store.put(&record(1, State::Started)).unwrap();
        let temporary = folder.0.join(format!("{:020}.json.tmp", 1));
        fs::write(&temporary, b"{\"sche").unwrap();
        assert_eq!(store.records().unwrap(), [record(1, State::Started)]);
        store.put(&record(1, State::Applied)).unwrap();
        assert_eq!(store.records().unwrap(), [record(1, State::Applied)]);
        assert!(!temporary.exists());
    }

    #[test]
    fn a_damaged_or_foreign_record_is_an_error_and_is_not_skipped() {
        let folder = Folder::new("damaged");
        let store = Directory::open(&folder.0).unwrap();
        let good = serde_json::to_string(&record(1, State::Applied)).unwrap();
        for damaged in [
            String::new(),
            good[..good.len() / 2].to_string(),
            good.replacen('{', "{\"extra\":1,", 1),
            good.replace("\"schema\":1", "\"schema\":2"),
            // Another record's content under this name.
            good.replace("\"sequence\":1", "\"sequence\":7"),
            format!("{good}{}", " ".repeat(LIMIT)),
        ] {
            fs::write(folder.record(1), damaged).unwrap();
            assert!(store.records().is_err());
        }
        fs::write(folder.record(1), &good).unwrap();
        assert!(store.records().is_ok());
        fs::write(folder.0.join("1.json"), &good).unwrap();
        assert!(store.records().is_err());
    }

    #[test]
    fn a_record_with_a_second_name_is_refused() {
        let folder = Folder::new("link");
        let store = Directory::open(&folder.0).unwrap();
        store.put(&record(1, State::Applied)).unwrap();
        fs::hard_link(folder.record(1), folder.0.join("elsewhere")).unwrap();
        assert!(store.records().is_err());
    }

    #[test]
    fn a_record_too_large_to_read_back_is_not_saved() {
        let folder = Folder::new("large");
        let store = Directory::open(&folder.0).unwrap();
        let mut large = record(1, State::Started);
        large.values[0].before = Setting::Text("x".repeat(LIMIT));
        assert_eq!(store.put(&large).unwrap_err().code, ERROR_FILE_TOO_LARGE);
        assert!(store.records().unwrap().is_empty());
        assert!(!folder.record(1).exists());
    }
}
