//! Read-only DriverStore package inventory from published `oem*.inf` files.
//!
//! Only files are read: the INFs' `[Version]` metadata and the package folder
//! sizes. No external tool is run and nothing in the store is changed.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_INF_BYTES: u64 = 2 * 1024 * 1024;

/// One published third-party driver package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverPackage {
    /// Published name, e.g. `oem12.inf`.
    pub inf: String,
    pub provider: Option<String>,
    pub class: Option<String>,
    /// `DriverVer` version component.
    pub version: Option<String>,
    /// `DriverVer` date component in `YYYY-MM-DD` form when parseable.
    pub date: Option<String>,
    /// Size of the driver store folder; None when the package folder could not be found.
    pub size_bytes: Option<u64>,
    /// A present device currently uses this INF.
    pub in_use: bool,
    /// Unused and a newer version of the same class/provider is installed.
    pub older_unused: bool,
    /// Unused duplicate of another package with the same class, provider and version.
    pub duplicate_unused: bool,
}

/// Summary of all published third-party driver packages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverStoreView {
    pub available: bool,
    pub packages: Vec<DriverPackage>,
    pub total_bytes: u64,
    pub older_unused_bytes: u64,
    pub older_unused_count: usize,
    pub duplicate_unused_bytes: u64,
    pub duplicate_unused_count: usize,
}

impl DriverStoreView {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            packages: Vec::new(),
            total_bytes: 0,
            older_unused_bytes: 0,
            older_unused_count: 0,
            duplicate_unused_bytes: 0,
            duplicate_unused_count: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InfMetadata {
    pub provider: Option<String>,
    pub class: Option<String>,
    pub version: Option<String>,
    pub date: Option<String>,
}

fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_be_bytes(*chunk))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn clean_value(value: &str) -> String {
    let value = value.split(';').next().unwrap_or(value).trim();
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value);
    value.trim().to_owned()
}

fn resolve_tokens(value: &str, strings: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('%') else {
            out.push('%');
            rest = tail;
            continue;
        };
        let token = tail[..end].to_ascii_lowercase();
        match strings.get(&token) {
            Some(replacement) => out.push_str(replacement),
            None => {
                out.push('%');
                out.push_str(&tail[..=end]);
            }
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn parse_date(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let parts = if raw.contains('/') {
        let mut parts = raw.split('/').map(|part| part.trim().parse::<u32>().ok());
        let month = parts.next()??;
        let day = parts.next()??;
        let year = parts.next()??;
        (year, month, day)
    } else if raw.contains('-') {
        let mut parts = raw.split('-').map(|part| part.trim().parse::<u32>().ok());
        let year = parts.next()??;
        let month = parts.next()??;
        let day = parts.next()??;
        (year, month, day)
    } else {
        return None;
    };
    let (year, month, day) = parts;
    if (1..=12).contains(&month) && (1..=31).contains(&day) && (1990..=2100).contains(&year) {
        Some(format!("{year:04}-{month:02}-{day:02}"))
    } else {
        None
    }
}

/// Reads the `[Version]` section of an INF text, resolving `[Strings]` tokens.
pub fn parse_inf(text: &str) -> InfMetadata {
    let mut section = String::new();
    let mut version: HashMap<String, String> = HashMap::new();
    let mut strings: HashMap<String, String> = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = clean_value(value);
        if section == "version" {
            version.insert(key, value);
        } else if section == "strings" {
            strings.insert(key, value);
        }
    }
    let value = |key: &str| {
        version
            .get(key)
            .map(|value| resolve_tokens(value, &strings))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let (date, driver_version) = match version.get("driverver") {
        Some(raw) => {
            let raw = resolve_tokens(raw, &strings);
            let (date, version) = raw.split_once(',').unwrap_or(("", raw.as_str()));
            (
                parse_date(date),
                Some(version.trim().to_owned()).filter(|value| !value.is_empty()),
            )
        }
        None => (None, None),
    };
    InfMetadata {
        provider: value("provider"),
        class: value("class"),
        version: driver_version,
        date,
    }
}

fn published_oem(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_prefix("oem")
        .and_then(|rest| rest.strip_suffix(".inf"))
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

#[cfg(windows)]
fn driver_store_location(path: &Path) -> Option<PathBuf> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::SetupGetInfDriverStoreLocationW;
    use windows::core::PCWSTR;
    let wide_path = crate::util::wide(&path.to_string_lossy());
    let mut needed = 0u32;
    unsafe {
        let _ = SetupGetInfDriverStoreLocationW(
            PCWSTR(wide_path.as_ptr()),
            None,
            PCWSTR::null(),
            &mut [],
            Some(&mut needed),
        );
    }
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    let ok = unsafe {
        SetupGetInfDriverStoreLocationW(
            PCWSTR(wide_path.as_ptr()),
            None,
            PCWSTR::null(),
            &mut buffer,
            Some(&mut needed),
        )
    };
    if ok.is_err() {
        return None;
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    if length == 0 {
        return None;
    }
    let location = PathBuf::from(String::from_utf16_lossy(&buffer[..length]));
    location.parent().map(Path::to_path_buf)
}

#[cfg(not(windows))]
fn driver_store_location(_path: &Path) -> Option<PathBuf> {
    None
}

fn inf_files(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("inf"))
        })
        .collect();
    files.sort();
    files
}

fn find_store_folder(root: &Path, meta: &InfMetadata) -> Option<PathBuf> {
    let same = |left: &Option<String>, right: &Option<String>| match (left, right) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        _ => false,
    };
    if meta.provider.is_none() || meta.version.is_none() {
        return None;
    }
    let repository = root
        .join("System32")
        .join("DriverStore")
        .join("FileRepository");
    let entries = fs::read_dir(repository).ok()?;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let directory = entry.path();
        for inf in inf_files(&directory) {
            let Ok(bytes) = fs::read(&inf) else {
                continue;
            };
            if bytes.len() as u64 > MAX_INF_BYTES {
                continue;
            }
            let other = parse_inf(&decode(&bytes));
            if same(&meta.provider, &other.provider)
                && same(&meta.class, &other.class)
                && same(&meta.version, &other.version)
                && meta.date == other.date
            {
                return Some(directory);
            }
        }
    }
    None
}

/// Total length of regular files under `directory`, without following links.
pub fn folder_size(directory: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total = total.saturating_add(folder_size(&entry.path()));
        } else if kind.is_file()
            && let Ok(metadata) = entry.metadata()
        {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let left = version_parts(left);
    let right = version_parts(right);
    let length = left.len().max(right.len());
    for index in 0..length {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => continue,
            ordering => return ordering,
        }
    }
    std::cmp::Ordering::Equal
}

fn newer(left: &DriverPackage, right: &DriverPackage) -> std::cmp::Ordering {
    let left_date = left.date.as_deref().unwrap_or("");
    let right_date = right.date.as_deref().unwrap_or("");
    left_date.cmp(right_date).then_with(|| {
        compare_versions(
            left.version.as_deref().unwrap_or(""),
            right.version.as_deref().unwrap_or(""),
        )
    })
}

/// Marks unused older and duplicate packages and sums the storage they take.
pub fn classify(mut packages: Vec<DriverPackage>) -> DriverStoreView {
    let mut groups: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (index, package) in packages.iter().enumerate() {
        let key = (
            package.class.as_deref().unwrap_or("").to_ascii_lowercase(),
            package
                .provider
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase(),
        );
        groups.entry(key).or_default().push(index);
    }
    for indices in groups.values() {
        for &index in indices {
            if packages[index].in_use {
                continue;
            }
            let has_newer = indices
                .iter()
                .any(|&other| other != index && newer(&packages[other], &packages[index]).is_gt());
            if has_newer {
                packages[index].older_unused = true;
                continue;
            }
            let duplicate = indices
                .iter()
                .any(|&other| other != index && newer(&packages[other], &packages[index]).is_eq());
            if duplicate {
                packages[index].duplicate_unused = true;
            }
        }
    }
    packages.sort_by(|left, right| {
        left.provider
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase()
            .cmp(&right.provider.as_deref().unwrap_or("").to_ascii_lowercase())
            .then_with(|| {
                left.class
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .cmp(&right.class.as_deref().unwrap_or("").to_ascii_lowercase())
            })
            .then_with(|| newer(right, left))
            .then_with(|| left.inf.cmp(&right.inf))
    });
    let total_bytes = packages
        .iter()
        .filter_map(|package| package.size_bytes)
        .sum();
    let older_unused: Vec<&DriverPackage> = packages
        .iter()
        .filter(|package| package.older_unused)
        .collect();
    let duplicate_unused: Vec<&DriverPackage> = packages
        .iter()
        .filter(|package| package.duplicate_unused)
        .collect();
    DriverStoreView {
        available: true,
        total_bytes,
        older_unused_count: older_unused.len(),
        older_unused_bytes: older_unused
            .iter()
            .filter_map(|package| package.size_bytes)
            .sum(),
        duplicate_unused_count: duplicate_unused.len(),
        duplicate_unused_bytes: duplicate_unused
            .iter()
            .filter_map(|package| package.size_bytes)
            .sum(),
        packages,
    }
}

fn read_error_kind(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// Enumerates published third-party driver packages and checks `active_infs`
/// (lowercase `oem*.inf` names from present devices).
pub fn read(active_infs: &HashSet<String>) -> DriverStoreView {
    let root = system_root();
    let inf_dir = root.join("INF");
    let entries = match fs::read_dir(&inf_dir) {
        Ok(entries) => entries,
        Err(error) => {
            log::info!(
                "driver store INF folder unreadable; permission={}",
                read_error_kind(&error)
            );
            return DriverStoreView::unavailable();
        }
    };
    let mut packages = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !published_oem(&name) || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.len() > MAX_INF_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        let inf_metadata = parse_inf(&decode(&bytes));
        let folder = driver_store_location(&entry.path())
            .or_else(|| find_store_folder(&root, &inf_metadata));
        let size_bytes = folder.as_deref().map(folder_size);
        packages.push(DriverPackage {
            inf: name.to_ascii_lowercase(),
            provider: inf_metadata.provider,
            class: inf_metadata.class,
            version: inf_metadata.version,
            date: inf_metadata.date,
            size_bytes,
            in_use: active_infs.contains(&name.to_ascii_lowercase()),
            older_unused: false,
            duplicate_unused: false,
        });
    }
    classify(packages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(
        inf: &str,
        provider: &str,
        class: &str,
        version: &str,
        date: &str,
        size: u64,
        in_use: bool,
    ) -> DriverPackage {
        DriverPackage {
            inf: inf.into(),
            provider: Some(provider.into()),
            class: Some(class.into()),
            version: Some(version.into()),
            date: Some(date.into()),
            size_bytes: Some(size),
            in_use,
            older_unused: false,
            duplicate_unused: false,
        }
    }

    #[test]
    fn parses_inf_version_and_resolves_strings() {
        let text = "\u{feff}; comment\n[Version]\r\nSignature=\"$Windows NT$\"\r\nClass=Display\r\nProvider=%Manufacturer%\r\nDriverVer = 06/21/2006,31.0.15.3623 ; note\r\n[Strings]\r\nManufacturer=\"Contoso\"\r\n";
        let metadata = parse_inf(text);
        assert_eq!(metadata.provider.as_deref(), Some("Contoso"));
        assert_eq!(metadata.class.as_deref(), Some("Display"));
        assert_eq!(metadata.version.as_deref(), Some("31.0.15.3623"));
        assert_eq!(metadata.date.as_deref(), Some("2006-06-21"));
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(
                "[Version]\nProvider=Acme\nDriverVer=2024-01-02,2.0\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        let metadata = parse_inf(&decode(&utf16));
        assert_eq!(metadata.provider.as_deref(), Some("Acme"));
        assert_eq!(metadata.date.as_deref(), Some("2024-01-02"));
        assert_eq!(metadata.version.as_deref(), Some("2.0"));
    }

    #[test]
    fn published_names_are_oem_infs_only() {
        assert!(published_oem("oem0.inf"));
        assert!(published_oem("OEM12.INF"));
        assert!(!published_oem("oem.inf"));
        assert!(!published_oem("oemx.inf"));
        assert!(!published_oem("display.inf"));
    }

    #[test]
    fn classifies_older_and_duplicate_unused_packages_by_class_and_provider() {
        let view = classify(vec![
            package(
                "oem1.inf",
                "Contoso",
                "Display",
                "2.0",
                "2025-01-01",
                100,
                true,
            ),
            package(
                "oem2.inf",
                "Contoso",
                "Display",
                "1.0",
                "2024-01-01",
                60,
                false,
            ),
            package(
                "oem3.inf",
                "Contoso",
                "Display",
                "2.0",
                "2025-01-01",
                80,
                false,
            ),
            package(
                "oem4.inf",
                "Other",
                "Display",
                "1.0",
                "2023-01-01",
                40,
                false,
            ),
            package("oem5.inf", "Contoso", "Net", "1.0", "2023-01-01", 20, false),
        ]);
        assert!(view.available);
        assert_eq!(view.packages.len(), 5);
        let find = |inf: &str| view.packages.iter().find(|p| p.inf == inf).unwrap();
        assert!(find("oem1.inf").in_use);
        assert!(find("oem2.inf").older_unused);
        assert!(!find("oem2.inf").duplicate_unused);
        assert!(find("oem3.inf").duplicate_unused);
        assert!(!find("oem3.inf").older_unused);
        // A different provider or class is its own family.
        assert!(!find("oem4.inf").older_unused && !find("oem4.inf").duplicate_unused);
        assert!(!find("oem5.inf").older_unused && !find("oem5.inf").duplicate_unused);
        assert_eq!(view.total_bytes, 300);
        assert_eq!(view.older_unused_count, 1);
        assert_eq!(view.older_unused_bytes, 60);
        assert_eq!(view.duplicate_unused_count, 1);
        assert_eq!(view.duplicate_unused_bytes, 80);
    }

    #[test]
    fn no_same_family_package_means_nothing_is_marked_old_or_duplicate() {
        let view = classify(vec![package(
            "oem1.inf",
            "Contoso",
            "Display",
            "1.0",
            "2024-01-01",
            10,
            false,
        )]);
        assert!(!view.packages[0].older_unused);
        assert!(!view.packages[0].duplicate_unused);
    }

    #[test]
    fn folder_size_sums_nested_regular_files() {
        let dir =
            std::env::temp_dir().join(format!("goodgood-driver-store-size-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("a.bin"), [0u8; 10]).unwrap();
        fs::write(dir.join("nested").join("b.bin"), [0u8; 25]).unwrap();
        assert_eq!(folder_size(&dir), 35);
        let _ = fs::remove_dir_all(&dir);
    }
}
