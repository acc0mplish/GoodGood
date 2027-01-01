//! User and system environment variables: reading, validation, PATH checks,
//! transactional saves and backups.

use super::backup::{self, BackupEntry};
use super::{EditorError, SaveOutcome, now_ms};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW,
    RegEnumValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::util::{from_wide, wide};

const USER_KEY: &str = "Environment";
const SYSTEM_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const BACKUP_PREFIX: &str = "env";
const MAX_NAME: usize = 32_767;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    User,
    System,
}

impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Self::User => USER_KEY,
            Self::System => SYSTEM_KEY,
        }
    }

    fn root(self) -> HKEY {
        match self {
            Self::User => HKEY_CURRENT_USER,
            Self::System => HKEY_LOCAL_MACHINE,
        }
    }

    fn dir_name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
        }
    }
}

/// The registry type of a string environment value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValueKind {
    #[default]
    String,
    ExpandString,
}

impl ValueKind {
    fn registry(self) -> REG_VALUE_TYPE {
        match self {
            Self::String => REG_SZ,
            Self::ExpandString => REG_EXPAND_SZ,
        }
    }

    fn from_registry(kind: u32) -> Option<Self> {
        if kind == REG_SZ.0 {
            Some(Self::String)
        } else if kind == REG_EXPAND_SZ.0 {
            Some(Self::ExpandString)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub kind: ValueKind,
}

impl Variable {
    pub fn new(name: impl Into<String>, value: impl Into<String>, kind: ValueKind) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariableIssue {
    pub index: usize,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathFinding {
    pub index: usize,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvBackup {
    pub scope: Scope,
    pub variables: Vec<Variable>,
}

/// Storage operations of one scope, so the transaction can be tested without
/// touching the machine's registry.
pub trait VariableStore {
    fn read(&self, scope: Scope) -> Result<Vec<Variable>, u32>;
    fn set(&mut self, scope: Scope, variable: &Variable) -> Result<(), u32>;
    fn delete(&mut self, scope: Scope, name: &str) -> Result<(), u32>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Set {
        name: String,
        value: String,
        kind: ValueKind,
    },
    Delete {
        name: String,
    },
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open_key(root: HKEY, path: &str, access: u32) -> Result<Option<Key>, u32> {
    let path = wide(path);
    let mut key = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(path.as_ptr()),
            None,
            windows::Win32::System::Registry::REG_SAM_FLAGS(access),
            &mut key,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(Some(Key(key)))
    } else if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        Ok(None)
    } else {
        Err(status.0)
    }
}

fn read_registry(scope: Scope) -> Result<Vec<Variable>, u32> {
    let Some(key) = open_key(scope.root(), scope.key(), KEY_READ.0)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut name_buf = vec![0u16; 16_384];
    for index in 0.. {
        let mut name_len = name_buf.len() as u32;
        let mut kind = 0u32;
        let mut data_len = 0u32;
        let status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                None,
                Some(&mut data_len),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
            return Err(status.0);
        }
        let Some(value_kind) = ValueKind::from_registry(kind) else {
            continue;
        };
        let units = (data_len as usize).div_ceil(2).max(1);
        let mut data = vec![0u16; units];
        let mut got = data_len;
        name_len = name_buf.len() as u32;
        let status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&mut got),
            )
        };
        if status != ERROR_SUCCESS {
            if status == ERROR_MORE_DATA {
                continue;
            }
            return Err(status.0);
        }
        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let value = from_wide(&data[..(got as usize / 2).min(data.len())]);
        out.push(Variable {
            name,
            value,
            kind: value_kind,
        });
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

fn write_registry(scope: Scope, name: &str, value: &str, kind: ValueKind) -> Result<(), u32> {
    let path = wide(scope.key());
    let mut key = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            scope.root(),
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status.0);
    }
    let key = Key(key);
    let name = wide(name);
    let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe {
        std::slice::from_raw_parts(
            data.as_ptr().cast::<u8>(),
            std::mem::size_of_val(data.as_slice()),
        )
    };
    let status = unsafe {
        RegSetValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            kind.registry(),
            Some(bytes),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status.0)
    }
}

fn delete_registry(scope: Scope, name: &str) -> Result<(), u32> {
    let Some(key) = open_key(scope.root(), scope.key(), KEY_SET_VALUE.0)? else {
        return Ok(());
    };
    let name = wide(name);
    let status = unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(status.0)
    }
}

pub struct WindowsStore;

impl VariableStore for WindowsStore {
    fn read(&self, scope: Scope) -> Result<Vec<Variable>, u32> {
        read_registry(scope)
    }

    fn set(&mut self, scope: Scope, variable: &Variable) -> Result<(), u32> {
        write_registry(scope, &variable.name, &variable.value, variable.kind)
    }

    fn delete(&mut self, scope: Scope, name: &str) -> Result<(), u32> {
        delete_registry(scope, name)
    }
}

/// Reads one scope of environment variables, sorted by name.
pub fn load(scope: Scope) -> Result<Vec<Variable>, EditorError> {
    WindowsStore
        .read(scope)
        .map_err(|code| EditorError::with_os("readFailed", code))
}

/// Returns every blocking problem in a draft, by variable index.
pub fn validate_variables(variables: &[Variable]) -> Vec<VariableIssue> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for variable in variables {
        *counts.entry(variable.name.to_lowercase()).or_default() += 1;
    }
    let mut issues = Vec::new();
    for (index, variable) in variables.iter().enumerate() {
        let mut add = |code: &'static str| {
            issues.push(VariableIssue {
                index,
                code: code.into(),
            });
        };
        if variable.name.trim().is_empty() {
            add("nameRequired");
        } else {
            if variable.name.contains('=') {
                add("nameEquals");
            }
            if variable.name.contains('\0') {
                add("nameNull");
            }
            if variable.name.chars().count() > MAX_NAME {
                add("nameTooLong");
            }
        }
        if variable.value.contains('\0') {
            add("valueNull");
        }
        if !variable.name.is_empty()
            && counts
                .get(&variable.name.to_lowercase())
                .is_some_and(|count| *count > 1)
        {
            add("nameDuplicate");
        }
    }
    issues
}

/// Splits a PATH value into entries. An empty value has no entries; other
/// empty items between semicolons are kept so validation can show them.
pub fn split_path(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split(';').map(str::to_owned).collect()
    }
}

pub fn join_path(entries: &[String]) -> String {
    entries.join(";")
}

/// Expands `%VAR%` references through `lookup`. Returns the text and whether
/// any reference had no value.
pub fn expand_references(text: &str, lookup: &impl Fn(&str) -> Option<String>) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut unresolved = false;
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('%') else {
            out.push_str(&rest[start..]);
            return (out, unresolved);
        };
        let name = &tail[..end];
        if name.is_empty() || name.contains('%') {
            out.push('%');
            rest = tail;
            continue;
        }
        match lookup(name) {
            Some(value) => out.push_str(&value),
            None => {
                unresolved = true;
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    (out, unresolved)
}

/// Checks every PATH entry. All findings are warnings: they are shown next to
/// the entry and do not block saving.
pub fn analyze_path(
    entries: &[String],
    lookup: &impl Fn(&str) -> Option<String>,
    exists: &impl Fn(&str) -> bool,
) -> Vec<PathFinding> {
    let mut findings = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let mut add = |code: &'static str| {
            findings.push(PathFinding {
                index,
                code: code.into(),
            });
        };
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            add("pathEmpty");
            continue;
        }
        let mut target = trimmed;
        let mut quoted = false;
        if trimmed.starts_with('"') || trimmed.ends_with('"') {
            quoted = true;
            if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
                target = &trimmed[1..trimmed.len() - 1];
            }
        }
        if trimmed.contains('"') || quoted {
            add("pathQuoted");
        }
        let normalized = {
            let stripped = target.trim_end_matches(['\\', '/']);
            let key = if stripped.is_empty() {
                target.to_lowercase()
            } else {
                stripped.to_lowercase()
            };
            key
        };
        if let Some(first) = seen.get(&normalized) {
            let _ = first;
            add("pathDuplicate");
        } else {
            seen.insert(normalized, index);
        }
        let (expanded, unresolved) = expand_references(target, lookup);
        if unresolved {
            add("pathUnresolved");
        }
        if !unresolved && !expanded.is_empty() && !exists(&expanded) {
            add("pathMissing");
        }
    }
    findings
}

fn lookup_name(variables: &[Variable], name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    variables
        .iter()
        .find(|variable| variable.name.to_lowercase() == lower)
        .map(|variable| variable.value.clone())
}

pub fn analyze_path_with(entries: &[String], scope_variables: &[Variable]) -> Vec<PathFinding> {
    analyze_path(
        entries,
        &|name| lookup_name(scope_variables, name).or_else(|| std::env::var(name).ok()),
        &|path| {
            let path = Path::new(path);
            path.is_absolute() && path.is_dir()
        },
    )
}

fn registry_code(code: u32) -> &'static str {
    if code == 5 {
        "accessDenied"
    } else {
        "writeFailed"
    }
}

/// The changes that turn `original` into `draft`. Names compare without case;
/// a name whose case changed is removed under the old spelling first.
pub fn plan_changes(original: &[Variable], draft: &[Variable]) -> Vec<Change> {
    let mut original_by_name: HashMap<String, &Variable> = HashMap::new();
    for variable in original {
        original_by_name.insert(variable.name.to_lowercase(), variable);
    }
    let mut draft_names = HashMap::new();
    let mut changes = Vec::new();
    for variable in draft {
        let lower = variable.name.to_lowercase();
        draft_names.insert(lower.clone(), ());
        match original_by_name.get(&lower) {
            Some(previous) => {
                if previous.name != variable.name {
                    changes.push(Change::Delete {
                        name: previous.name.clone(),
                    });
                    changes.push(Change::Set {
                        name: variable.name.clone(),
                        value: variable.value.clone(),
                        kind: variable.kind,
                    });
                } else if previous.value != variable.value || previous.kind != variable.kind {
                    changes.push(Change::Set {
                        name: variable.name.clone(),
                        value: variable.value.clone(),
                        kind: variable.kind,
                    });
                }
            }
            None => changes.push(Change::Set {
                name: variable.name.clone(),
                value: variable.value.clone(),
                kind: variable.kind,
            }),
        }
    }
    for variable in original {
        if !draft_names.contains_key(&variable.name.to_lowercase()) {
            changes.push(Change::Delete {
                name: variable.name.clone(),
            });
        }
    }
    changes
}

fn rollback<S: VariableStore>(
    store: &mut S,
    scope: Scope,
    applied: &[(Change, Option<Variable>)],
) -> Option<u32> {
    let mut first_error = None;
    for (change, previous) in applied.iter().rev() {
        let result = match (change, previous) {
            (Change::Set { name: _, .. }, Some(previous)) => store.set(scope, previous),
            (Change::Set { name, .. }, None) => store.delete(scope, name),
            (Change::Delete { .. }, Some(previous)) => store.set(scope, previous),
            (Change::Delete { .. }, None) => Ok(()),
        };
        if let Err(code) = result
            && first_error.is_none()
        {
            first_error = Some(code);
        }
    }
    first_error
}

fn apply_changes<S: VariableStore>(
    store: &mut S,
    scope: Scope,
    current: &[Variable],
    changes: &[Change],
) -> Result<(), EditorError> {
    let previous: HashMap<String, Variable> = current
        .iter()
        .map(|variable| (variable.name.to_lowercase(), variable.clone()))
        .collect();
    let mut applied: Vec<(Change, Option<Variable>)> = Vec::new();
    for change in changes {
        let before = match change {
            Change::Set { name, .. } | Change::Delete { name } => {
                previous.get(&name.to_lowercase()).cloned()
            }
        };
        let result = match change {
            Change::Set { name, value, kind } => store.set(
                scope,
                &Variable {
                    name: name.clone(),
                    value: value.clone(),
                    kind: *kind,
                },
            ),
            Change::Delete { name } => store.delete(scope, name),
        };
        match result {
            Ok(()) => applied.push((change.clone(), before)),
            Err(code) => {
                let base = match change {
                    Change::Set { .. } => registry_code(code),
                    Change::Delete { .. } if code == 5 => "accessDenied",
                    Change::Delete { .. } => "deleteFailed",
                };
                let mut error = EditorError::with_os(base, code);
                if let Some(rollback_code) = rollback(store, scope, &applied) {
                    error = error.rollback_failed(rollback_code);
                }
                return Err(error);
            }
        }
    }
    Ok(())
}

fn variables_equal(a: &[Variable], b: &[Variable]) -> bool {
    let index = |list: &[Variable]| -> HashMap<String, (String, String, ValueKind)> {
        let mut map = HashMap::new();
        for variable in list {
            map.insert(
                variable.name.to_lowercase(),
                (variable.name.clone(), variable.value.clone(), variable.kind),
            );
        }
        map
    };
    index(a) == index(b)
}

pub fn backup_dir(backup_root: &Path, scope: Scope) -> PathBuf {
    backup_root.join("env").join(scope.dir_name())
}

pub fn list_backups(
    backup_root: &Path,
    scope: Scope,
) -> Result<Vec<BackupEntry<EnvBackup>>, EditorError> {
    backup::list_backups(&backup_dir(backup_root, scope), BACKUP_PREFIX)
}

pub fn read_backup_entry(
    backup_root: &Path,
    scope: Scope,
    file: &str,
) -> Result<BackupEntry<EnvBackup>, EditorError> {
    let entry = backup::read_backup::<EnvBackup>(&backup_dir(backup_root, scope), file)?;
    if entry.data.scope != scope {
        return Err(EditorError::new("invalidBackup"));
    }
    Ok(entry)
}

pub fn read_backup(backup_root: &Path, scope: Scope, file: &str) -> Result<EnvBackup, EditorError> {
    Ok(read_backup_entry(backup_root, scope, file)?.data)
}

/// Saves a draft through `store`, keeping a backup first and rolling the
/// registry changes back when one fails. `broadcast` runs after success.
pub fn save_with<S: VariableStore>(
    store: &mut S,
    scope: Scope,
    original: &[Variable],
    draft: &[Variable],
    backup_root: &Path,
    now_ms: i64,
    broadcast: impl FnOnce(),
) -> Result<SaveOutcome, EditorError> {
    if !validate_variables(draft).is_empty() {
        return Err(EditorError::new("invalidVariables"));
    }
    let changes = plan_changes(original, draft);
    if changes.is_empty() {
        return Ok(SaveOutcome::default());
    }
    let current = store
        .read(scope)
        .map_err(|code| EditorError::with_os("readFailed", code))?;
    let directory = backup_dir(backup_root, scope);
    let backup = backup::write_backup(
        &directory,
        BACKUP_PREFIX,
        &EnvBackup {
            scope,
            variables: current.clone(),
        },
        now_ms,
    )?;
    apply_changes(store, scope, &current, &changes)?;
    broadcast();
    backup::prune(&directory, BACKUP_PREFIX, now_ms);
    Ok(SaveOutcome {
        changed: true,
        backup: Some(backup),
    })
}

/// Restores one backup as the whole scope, backing up the current state first.
pub fn restore_with<S: VariableStore>(
    store: &mut S,
    scope: Scope,
    backup_root: &Path,
    file: &str,
    now_ms: i64,
    broadcast: impl FnOnce(),
) -> Result<SaveOutcome, EditorError> {
    let payload = read_backup(backup_root, scope, file)?;
    if !validate_variables(&payload.variables).is_empty() {
        return Err(EditorError::new("invalidBackup"));
    }
    let current = store
        .read(scope)
        .map_err(|code| EditorError::with_os("readFailed", code))?;
    if variables_equal(&current, &payload.variables) {
        return Ok(SaveOutcome::default());
    }
    let directory = backup_dir(backup_root, scope);
    let backup = backup::write_backup(
        &directory,
        BACKUP_PREFIX,
        &EnvBackup {
            scope,
            variables: current.clone(),
        },
        now_ms,
    )?;
    let changes = plan_changes(&current, &payload.variables);
    apply_changes(store, scope, &current, &changes)?;
    broadcast();
    backup::prune(&directory, BACKUP_PREFIX, now_ms);
    Ok(SaveOutcome {
        changed: true,
        backup: Some(backup),
    })
}

fn broadcast_environment() {
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use windows::core::w;
    let name = w!("Environment");
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            windows::Win32::Foundation::LPARAM(name.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            5_000,
            Some(&mut result),
        );
    }
}

pub fn save(
    scope: Scope,
    original: &[Variable],
    draft: &[Variable],
    backup_root: &Path,
) -> Result<SaveOutcome, EditorError> {
    let mut store = WindowsStore;
    save_with(
        &mut store,
        scope,
        original,
        draft,
        backup_root,
        now_ms(),
        broadcast_environment,
    )
}

pub fn restore(scope: Scope, backup_root: &Path, file: &str) -> Result<SaveOutcome, EditorError> {
    let mut store = WindowsStore;
    restore_with(
        &mut store,
        scope,
        backup_root,
        file,
        now_ms(),
        broadcast_environment,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Change, EnvBackup, Scope, ValueKind, Variable, VariableStore, analyze_path,
        expand_references, join_path, list_backups, plan_changes, restore_with, save_with,
        split_path, validate_variables,
    };
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "goodgood-editor-env-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct MemoryStore {
        scopes: HashMap<&'static str, HashMap<String, Variable>>,
        fail_set_at: Option<usize>,
        fail_delete_at: Option<usize>,
        sets: usize,
        deletes: usize,
    }

    impl MemoryStore {
        fn key(scope: Scope) -> &'static str {
            match scope {
                Scope::User => "user",
                Scope::System => "system",
            }
        }

        fn with(scope: Scope, variables: Vec<Variable>) -> Self {
            let mut store = Self::default();
            let map = variables
                .into_iter()
                .map(|variable| (variable.name.to_lowercase(), variable))
                .collect();
            store.scopes.insert(Self::key(scope), map);
            store
        }

        fn snapshot(&self, scope: Scope) -> Vec<Variable> {
            let mut out: Vec<Variable> = self
                .scopes
                .get(Self::key(scope))
                .into_iter()
                .flat_map(|map| map.values().cloned())
                .collect();
            out.sort_by(|a, b| a.name.cmp(&b.name));
            out
        }
    }

    impl VariableStore for MemoryStore {
        fn read(&self, scope: Scope) -> Result<Vec<Variable>, u32> {
            Ok(self.snapshot(scope))
        }

        fn set(&mut self, scope: Scope, variable: &Variable) -> Result<(), u32> {
            if self.fail_set_at == Some(self.sets) {
                self.fail_set_at = None;
                return Err(5);
            }
            self.sets += 1;
            self.scopes
                .entry(Self::key(scope))
                .or_default()
                .insert(variable.name.to_lowercase(), variable.clone());
            Ok(())
        }

        fn delete(&mut self, scope: Scope, name: &str) -> Result<(), u32> {
            if self.fail_delete_at == Some(self.deletes) {
                self.fail_delete_at = None;
                return Err(32);
            }
            self.deletes += 1;
            if let Some(map) = self.scopes.get_mut(Self::key(scope)) {
                map.remove(&name.to_lowercase());
            }
            Ok(())
        }
    }

    fn variable(name: &str, value: &str, kind: ValueKind) -> Variable {
        Variable::new(name, value, kind)
    }

    #[test]
    fn names_reject_empty_equals_duplicates_and_nulls() {
        let draft = vec![
            variable("", "a", ValueKind::String),
            variable("A=B", "b", ValueKind::String),
            variable("Path", "c", ValueKind::String),
            variable("path", "d", ValueKind::String),
            variable("BAD", "x\0y", ValueKind::String),
        ];
        let codes: Vec<(usize, String)> = validate_variables(&draft)
            .into_iter()
            .map(|issue| (issue.index, issue.code))
            .collect();
        assert!(codes.contains(&(0, "nameRequired".into())));
        assert!(codes.contains(&(1, "nameEquals".into())));
        assert!(codes.contains(&(2, "nameDuplicate".into())));
        assert!(codes.contains(&(3, "nameDuplicate".into())));
        assert!(codes.contains(&(4, "valueNull".into())));
        assert!(validate_variables(&[variable("Path", "", ValueKind::String)]).is_empty());
    }

    #[test]
    fn values_keep_their_registry_kind_and_empty_values_are_allowed() {
        let original = vec![
            variable("Path", "%SystemRoot%\\bin", ValueKind::ExpandString),
            variable("EMPTY", "", ValueKind::String),
        ];
        let draft = vec![
            variable(
                "Path",
                "%SystemRoot%\\bin;C:\\Tools",
                ValueKind::ExpandString,
            ),
            variable("EMPTY", "", ValueKind::String),
            variable("NEW", "%USERPROFILE%\\x", ValueKind::String),
        ];
        let changes = plan_changes(&original, &draft);
        assert_eq!(
            changes,
            vec![
                Change::Set {
                    name: "Path".into(),
                    value: "%SystemRoot%\\bin;C:\\Tools".into(),
                    kind: ValueKind::ExpandString,
                },
                Change::Set {
                    name: "NEW".into(),
                    value: "%USERPROFILE%\\x".into(),
                    kind: ValueKind::String,
                },
            ]
        );
        // No change in value keeps no change in type either.
        let same = plan_changes(&original, &original);
        assert!(same.is_empty());
    }

    #[test]
    fn renaming_deletes_the_old_spelling_before_setting_the_new_one() {
        let original = vec![variable("old", "1", ValueKind::String)];
        let draft = vec![variable("new", "1", ValueKind::String)];
        assert_eq!(
            plan_changes(&original, &draft),
            vec![
                Change::Set {
                    name: "new".into(),
                    value: "1".into(),
                    kind: ValueKind::String,
                },
                Change::Delete { name: "old".into() },
            ]
        );
        // Changing only the spelling removes the old spelling first so the
        // registry keeps the new case.
        let case_only = plan_changes(
            &[variable("path", "1", ValueKind::String)],
            &[variable("Path", "1", ValueKind::String)],
        );
        assert_eq!(
            case_only,
            vec![
                Change::Delete {
                    name: "path".into()
                },
                Change::Set {
                    name: "Path".into(),
                    value: "1".into(),
                    kind: ValueKind::String,
                },
            ]
        );
        assert_eq!(
            plan_changes(&original, &[]),
            vec![Change::Delete { name: "old".into() }]
        );
    }

    #[test]
    fn save_backs_up_before_writing_and_preserves_expandable_values() {
        let scratch = Scratch::new("save");
        let original = vec![variable("KEEP", "1", ValueKind::String)];
        let mut store = MemoryStore::with(Scope::User, original.clone());
        let mut broadcast = 0;
        let outcome = save_with(
            &mut store,
            Scope::User,
            &original,
            &[
                variable("KEEP", "1", ValueKind::String),
                variable("REF", "%KEEP%\\x", ValueKind::ExpandString),
            ],
            &scratch.0,
            1_700_000_000_000,
            || broadcast += 1,
        )
        .expect("save");
        assert!(outcome.changed);
        assert!(outcome.backup.is_some());
        assert_eq!(broadcast, 1);
        let saved = store.snapshot(Scope::User);
        assert_eq!(saved.len(), 2);
        assert_eq!(
            saved
                .iter()
                .find(|variable| variable.name == "REF")
                .unwrap()
                .kind,
            ValueKind::ExpandString
        );
        let backups = list_backups(&scratch.0, Scope::User).expect("list backups");
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].data.variables, original);
        // Saving the same draft again changes nothing and writes no backup.
        let again = save_with(
            &mut store,
            Scope::User,
            &saved,
            &saved,
            &scratch.0,
            1_700_000_001_000,
            || {},
        )
        .expect("unchanged save");
        assert!(!again.changed);
        assert_eq!(list_backups(&scratch.0, Scope::User).unwrap().len(), 1);
    }

    #[test]
    fn a_failed_write_is_rolled_back_to_the_previous_values() {
        let scratch = Scratch::new("rollback");
        let original = vec![
            variable("A", "1", ValueKind::String),
            variable("B", "2", ValueKind::String),
            variable("REMOVE", "3", ValueKind::String),
        ];
        let mut store = MemoryStore::with(Scope::User, original.clone());
        store.fail_set_at = Some(1);
        let draft = vec![
            variable("A", "changed", ValueKind::String),
            variable("B", "changed", ValueKind::String),
        ];
        let error = save_with(
            &mut store,
            Scope::User,
            &original,
            &draft,
            &scratch.0,
            1_700_000_000_000,
            || panic!("must not broadcast on failure"),
        )
        .unwrap_err();
        assert_eq!(error.code, "accessDenied");
        assert_eq!(error.os_code, Some(5));
        assert_eq!(error.rollback_os_code, None);
        let mut restored = store.snapshot(Scope::User);
        restored.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(restored, original);
        // The backup was kept: a failed write still leaves the earlier state.
        assert_eq!(list_backups(&scratch.0, Scope::User).unwrap().len(), 1);
    }

    #[test]
    fn a_failed_delete_is_rolled_back_and_reports_the_original_code() {
        let scratch = Scratch::new("rollback-delete");
        let original = vec![
            variable("A", "1", ValueKind::String),
            variable("REMOVE", "2", ValueKind::String),
        ];
        let mut store = MemoryStore::with(Scope::User, original.clone());
        store.fail_delete_at = Some(0);
        let draft = vec![
            variable("A", "changed", ValueKind::String),
            variable("NEW", "x", ValueKind::String),
        ];
        let error = save_with(
            &mut store,
            Scope::User,
            &original,
            &draft,
            &scratch.0,
            1_700_000_000_000,
            || {},
        )
        .unwrap_err();
        // Removed variables are deleted last; that delete failed.
        assert_eq!(error.code, "deleteFailed");
        assert_eq!(error.os_code, Some(32));
        let restored = store.snapshot(Scope::User);
        assert_eq!(restored, original);
    }

    #[test]
    fn restore_returns_to_the_backup_and_keeps_a_backup_of_the_current_state() {
        let scratch = Scratch::new("restore");
        let original = vec![
            variable("A", "1", ValueKind::String),
            variable("B", "%A%", ValueKind::ExpandString),
        ];
        let mut store = MemoryStore::with(Scope::User, original.clone());
        let outcome = save_with(
            &mut store,
            Scope::User,
            &original,
            &[variable("A", "2", ValueKind::String)],
            &scratch.0,
            1_700_000_000_000,
            || {},
        )
        .expect("save");
        let backup = outcome.backup.expect("backup file");
        assert_eq!(
            store.snapshot(Scope::User),
            vec![variable("A", "2", ValueKind::String)]
        );
        let restored = restore_with(
            &mut store,
            Scope::User,
            &scratch.0,
            &backup,
            1_700_000_010_000,
            || {},
        )
        .expect("restore");
        assert!(restored.changed);
        assert_eq!(store.snapshot(Scope::User), original);
        assert_eq!(list_backups(&scratch.0, Scope::User).unwrap().len(), 2);
        // Restoring the same backup twice changes nothing the second time.
        let unchanged = restore_with(
            &mut store,
            Scope::User,
            &scratch.0,
            &backup,
            1_700_000_020_000,
            || {},
        )
        .expect("same restore");
        assert!(!unchanged.changed);
        let other = restore_with(
            &mut store,
            Scope::System,
            &scratch.0,
            &backup,
            1_700_000_030_000,
            || {},
        )
        .unwrap_err();
        assert_eq!(other.code, "backupNotFound");
        let _ = EnvBackup {
            scope: Scope::User,
            variables: Vec::new(),
        };
    }

    #[test]
    fn path_entries_round_trip_and_report_problems() {
        assert_eq!(split_path(""), Vec::<String>::new());
        assert_eq!(split_path("C:\\a;;C:\\b;"), ["C:\\a", "", "C:\\b", ""]);
        assert_eq!(join_path(&split_path("C:\\a;C:\\b")), "C:\\a;C:\\b");

        let entries = vec![
            "C:\\Windows".into(),
            "".into(),
            "\"C:\\Tools\"".into(),
            "C:\\Windows".into(),
            "%MISSING%\\bin".into(),
            "Z:\\gone".into(),
        ];
        let findings = analyze_path(
            &entries,
            &|name| (name == "KNOWN").then(|| "C:\\Windows".into()),
            &|path| path == "C:\\Windows" || path == "C:\\Tools",
        );
        let codes: Vec<(usize, &str)> = findings
            .iter()
            .map(|finding| (finding.index, finding.code.as_str()))
            .collect();
        assert!(
            !codes
                .iter()
                .any(|(index, code)| *index == 0 && *code == "pathDuplicate")
        );
        assert!(codes.contains(&(1, "pathEmpty")));
        assert!(codes.contains(&(2, "pathQuoted")));
        assert!(codes.contains(&(3, "pathDuplicate")));
        assert!(codes.contains(&(4, "pathUnresolved")));
        assert!(codes.contains(&(5, "pathMissing")));
        assert!(
            !codes
                .iter()
                .any(|(index, code)| *index == 4 && *code == "pathMissing")
        );
    }

    #[test]
    fn expand_references_keeps_unknown_references_verbatim() {
        let lookup = |name: &str| (name == "A").then(|| "one".to_owned());
        assert_eq!(
            expand_references("%A%\\%B%", &lookup),
            ("one\\%B%".into(), true)
        );
        assert_eq!(
            expand_references("%A%\\\\x", &lookup),
            ("one\\\\x".into(), false)
        );
        assert_eq!(expand_references("100%", &lookup), ("100%".into(), false));
    }
}
