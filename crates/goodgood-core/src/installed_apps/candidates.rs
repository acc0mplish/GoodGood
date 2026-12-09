//! The pure half of the installed-app list: how a registry value, shortcut
//! target or running process becomes an executable file name, which
//! executables are noise (uninstallers, updaters), how the sources merge into
//! one entry per executable and how a typed query ranks them.
//!
//! Nothing here reads the machine, so every rule can be tested with plain
//! strings; `super` is the thin layer that feeds it.
use serde::{Deserialize, Serialize};

/// The most entries a merged list keeps. A machine with a few hundred
/// programs stays far below it; the cap bounds a machine that does not.
pub const MAX_APPS: usize = 4000;

/// Where a candidate came from, best (most trustworthy display name) first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// A Start menu shortcut: the name the user sees in the Start menu.
    Shortcut,
    /// An Uninstall entry: the name shown in Installed apps.
    Uninstall,
    /// An `App Paths` registration: the executable is certain, the name is not.
    AppPaths,
    /// A file found in a folder, either an install location or one chosen by
    /// the user.
    Folder,
    /// A process that is running now.
    Running,
}

/// One program a rule can name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCandidate {
    /// What the program is called to the user.
    pub name: String,
    /// The executable's file name, the only thing a rule keeps (`chrome.exe`).
    pub exe: String,
    /// The folder the executable was seen in. Shown in the list to tell
    /// programs apart; never saved and never logged.
    pub folder: Option<String>,
    pub source: Source,
}

impl Source {
    /// Where a list shows entries from this source: what the user sees in
    /// the Start menu and in Installed apps first, then registrations and
    /// files that were only found, then programs that merely run.
    fn tier(self) -> u8 {
        match self {
            Self::Shortcut | Self::Uninstall => 0,
            Self::AppPaths | Self::Folder => 1,
            Self::Running => 2,
        }
    }
}

impl AppCandidate {
    /// The display name an executable gets when nothing better is known.
    pub fn stem(exe: &str) -> String {
        exe.get(..exe.len().saturating_sub(4))
            .filter(|_| ends_with_exe(exe))
            .unwrap_or(exe)
            .to_owned()
    }

    /// Whether the name is only the executable's own, so a better one would help.
    pub fn is_bare(&self) -> bool {
        self.name.eq_ignore_ascii_case(&Self::stem(&self.exe))
            || self.name.eq_ignore_ascii_case(&self.exe)
    }
}

fn ends_with_exe(text: &str) -> bool {
    text.len() >= 4
        && text.is_char_boundary(text.len() - 4)
        && text[text.len() - 4..].eq_ignore_ascii_case(".exe")
}

/// The executable a command-like value names: a quoted path, a path followed
/// by arguments, or a path followed by an icon index (`"C:\a\b.exe",0`,
/// `C:\a\b.exe,-3`, `C:\Program Files\a\b.exe /silent`). None when the value
/// names anything but an `.exe`.
pub fn executable_path(raw: &str) -> Option<String> {
    let raw = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if raw.is_empty() {
        return None;
    }
    let path = if let Some(rest) = raw.strip_prefix('"') {
        rest.split('"').next()?.trim()
    } else {
        // Through the first ".exe" that ends a token: an unquoted path may
        // hold spaces, so the first space cannot be the end.
        let lower = raw.to_ascii_lowercase();
        let mut from = 0;
        let mut end = None;
        while let Some(at) = lower[from..].find(".exe") {
            let stop = from + at + 4;
            match raw[stop..].chars().next() {
                None => {
                    end = Some(stop);
                    break;
                }
                Some(c) if c.is_whitespace() || c == ',' || c == '"' => {
                    end = Some(stop);
                    break;
                }
                Some(_) => from = stop,
            }
        }
        &raw[..end?]
    };
    (ends_with_exe(path) && path.len() > 4).then(|| path.to_owned())
}

/// The executable file name at the end of a path or of a command-like value,
/// or a bare file name. None for anything that is not a valid `.exe` name.
pub fn exe_file_name(value: &str) -> Option<String> {
    let path = executable_path(value)?;
    let name = path.rsplit(['\\', '/']).next()?.trim();
    let valid = name.chars().count() <= 255
        && ends_with_exe(name)
        && !AppCandidate::stem(name).trim_matches(['.', ' ']).is_empty()
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'));
    valid.then(|| name.to_owned())
}

/// The folder part of a path, when it has one.
pub fn folder_of(path: &str) -> Option<String> {
    let (folder, _) = path.rsplit_once(['\\', '/'])?;
    (!folder.is_empty()).then(|| folder.to_owned())
}

/// The longest name a list shows; what follows is cut.
const NAME_LIMIT: usize = 120;

/// A name as a list shows it: control characters and runs of whitespace become
/// one space, and an absurd length is cut. File descriptions and shortcut
/// names are written by whoever made the program and are not always tidy.
pub fn clean_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(NAME_LIMIT));
    for word in name.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.chars()
        .take(NAME_LIMIT)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The last `parts` components of a folder path, to tell programs of the same
/// name apart in a list without showing the whole path: `Chrome\Application`
/// for `C:\Program Files\Google\Chrome\Application`.
pub fn folder_tail(folder: &str, parts: usize) -> String {
    let components: Vec<&str> = folder
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    // A drive letter alone is not a name; it stays only when it is all there is.
    let start = components.len().saturating_sub(parts);
    let start = if start == 0 && components.len() > parts {
        1
    } else {
        start
    };
    components[start..].join("\\")
}

/// Whether an executable is an uninstaller, installer or updater rather than
/// the program itself. `strict` is for sources that list every executable of a
/// folder, where such helpers are common; a shortcut or registration the
/// vendor made on purpose only has to avoid the uninstallers.
pub fn is_setup_like(file_name: &str, strict: bool) -> bool {
    let stem = AppCandidate::stem(file_name).to_lowercase();
    if stem.starts_with("unins")
        || stem.contains("uninstall")
        || stem.contains("deinstall")
        || stem == "msiexec"
    {
        return true;
    }
    strict
        && [
            "setup",
            "install",
            "update",
            "upgrade",
            "crashpad",
            "crashreport",
            "crashsender",
            "bugreport",
            "vcredist",
            "vc_redist",
        ]
        .iter()
        .any(|word| stem.contains(word))
}

/// Executables that stand in for another program: a shortcut to one of these
/// does not name a program of its own.
fn is_launcher(file_name: &str) -> bool {
    ["msiexec.exe", "rundll32.exe", "dllhost.exe"]
        .iter()
        .any(|launcher| file_name.eq_ignore_ascii_case(launcher))
}

/// Programs that run what they are given: a shortcut to one with arguments is
/// named for what it opens, not for the program, and a rule on the program
/// would reach everything else it runs.
fn is_host(file_name: &str) -> bool {
    [
        "explorer.exe",
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "wscript.exe",
        "cscript.exe",
        "mshta.exe",
        "control.exe",
        "conhost.exe",
        "python.exe",
        "pythonw.exe",
        "java.exe",
        "javaw.exe",
        "node.exe",
    ]
    .iter()
    .any(|host| file_name.eq_ignore_ascii_case(host))
}

/// Whether a Start menu shortcut is named like an uninstaller. The words are
/// matched against names that vendors wrote in each language; they are never shown.
pub fn uninstall_shortcut_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "uninstall",
        "uninst",
        "deinstall",
        "desinstal",
        "désinstal",
        "удалить",
        "удаление",
        "アンインストール",
        "제거", // i18n-ignore: matching token, not shown
        "삭제", // i18n-ignore: matching token, not shown
        "卸载", // i18n-ignore: matching token, not shown
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// A Start menu shortcut's candidate. `name` is the shortcut's file name
/// without `.lnk`; `target` and `arguments` are what it runs.
pub fn shortcut_candidate(name: &str, target: &str, arguments: &str) -> Option<AppCandidate> {
    let exe = exe_file_name(target)?;
    let name = clean_name(name);
    let name = name.as_str();
    if name.is_empty()
        || is_setup_like(&exe, false)
        || is_launcher(&exe)
        || (is_host(&exe) && !arguments.trim().is_empty())
        || uninstall_shortcut_name(name)
    {
        return None;
    }
    Some(AppCandidate {
        name: name.to_owned(),
        folder: folder_of(target.trim_matches('"')),
        exe,
        source: Source::Shortcut,
    })
}

/// A running process, by the image name and path the sample reports and the
/// description of its file (or its packaged app's name) when it has one.
pub fn running_candidate(
    image: &str,
    path: Option<&str>,
    description: Option<&str>,
) -> Option<AppCandidate> {
    let exe = exe_file_name(image)?;
    let name = description
        .map(clean_name)
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| AppCandidate::stem(&exe));
    Some(AppCandidate {
        name,
        folder: path.and_then(folder_of),
        exe,
        source: Source::Running,
    })
}

/// An `App Paths` registration. `key` is the subkey name, which is the file
/// name; `default` the key's default value, normally the full path.
pub fn app_paths_candidate(key: &str, default: Option<&str>) -> Option<AppCandidate> {
    let path = default.and_then(executable_path);
    // The path names the file as it is on disk; the key is what Windows is
    // asked for. They agree except for case and for a missing extension.
    let exe = path
        .as_deref()
        .and_then(exe_file_name)
        .or_else(|| exe_file_name(key))?;
    // Registrations are made for ShellExecute, not for people: helpers and
    // installers are in them as often as programs.
    if is_setup_like(&exe, true) || is_launcher(&exe) {
        return None;
    }
    Some(AppCandidate {
        name: AppCandidate::stem(&exe),
        folder: path.as_deref().and_then(folder_of),
        exe,
        source: Source::AppPaths,
    })
}

/// Whether a path is inside a place installers keep their own copies, which an
/// Uninstall entry's icon may point to instead of the program.
fn in_installer_cache(path: &str) -> bool {
    let lower = path.to_lowercase().replace('/', "\\");
    [
        "\\package cache\\",
        "\\windows\\installer\\",
        "\\temp\\",
        "\\installer\\{",
    ]
    .iter()
    .any(|place| lower.contains(place))
}

/// What an Uninstall entry holds that matters here.
#[derive(Debug, Default, Clone)]
pub struct UninstallEntry {
    pub display_name: String,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
    /// `SystemComponent`: hidden from Installed apps.
    pub system_component: bool,
    /// `ParentKeyName`: an update of another entry.
    pub has_parent: bool,
}

/// What an Uninstall entry leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallPlan {
    pub display_name: String,
    /// The executable its `DisplayIcon` names, when that is a program.
    pub exe: Option<AppCandidate>,
    /// Where to look for programs when it names none.
    pub folder: Option<String>,
}

/// Names Windows hides from Installed apps: updates and hotfixes.
fn looks_like_update(display_name: &str) -> bool {
    let lower = display_name.to_lowercase();
    lower.starts_with("update for ")
        || lower.starts_with("security update for ")
        || lower.starts_with("hotfix for ")
        || lower.starts_with("cumulative update")
        || lower.contains("(kb")
}

/// Folders too broad to list programs from: the roots programs are installed
/// under, not a program's own folder.
pub fn broad_folder(folder: &str) -> bool {
    let folder = folder.trim().trim_end_matches(['\\', '/']);
    let parts: Vec<&str> = folder
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    match parts.as_slice() {
        [] | [_] => true,
        [_, last] => [
            "windows",
            "program files",
            "program files (x86)",
            "programdata",
            "users",
        ]
        .iter()
        .any(|root| last.eq_ignore_ascii_case(root)),
        _ => parts.last().is_some_and(|last| {
            ["system32", "syswow64"]
                .iter()
                .any(|d| last.eq_ignore_ascii_case(d))
        }),
    }
}

/// What to do with an Uninstall entry, or None when it is not a program the
/// user would name: no name, hidden, or an update.
pub fn uninstall_plan(entry: &UninstallEntry) -> Option<UninstallPlan> {
    let display_name = clean_name(&entry.display_name);
    let display_name = display_name.as_str();
    if display_name.is_empty()
        || entry.system_component
        || entry.has_parent
        || looks_like_update(display_name)
    {
        return None;
    }
    let from_icon = entry
        .display_icon
        .as_deref()
        .and_then(executable_path)
        .and_then(|path| {
            let exe = exe_file_name(&path)?;
            (!is_setup_like(&exe, true) && !is_launcher(&exe) && !in_installer_cache(&path)).then(
                || AppCandidate {
                    name: display_name.to_owned(),
                    folder: folder_of(&path),
                    exe,
                    source: Source::Uninstall,
                },
            )
        });
    let folder = entry
        .install_location
        .as_deref()
        .map(|f| f.trim().trim_matches('"').trim_end_matches(['\\', '/']))
        .filter(|f| !f.is_empty() && !broad_folder(f))
        .map(str::to_owned);
    Some(UninstallPlan {
        display_name: display_name.to_owned(),
        exe: from_icon,
        folder,
    })
}

/// Letters and digits only, lowercase: the form names are compared in.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Per install folder, the most executables taken when several are named
/// something like the program.
const NAMED_PER_FOLDER: usize = 3;

/// The programs in the top level of a program's install folder, which the
/// entry could not name itself. `file_names` are the files found there. The
/// file named as the entry is named wins (`Foo Bar` and `foobar.exe`); else
/// files whose names contain, or are part of, the entry's; else the only
/// executable there is. A folder of unrelated executables yields none, since
/// any of them would be a guess. Setup-like files never count.
pub fn install_folder_candidates(
    display_name: &str,
    folder: &str,
    file_names: &[String],
) -> Vec<AppCandidate> {
    let wanted = squash(display_name);
    let mut programs: Vec<(String, String)> = Vec::new();
    for file in file_names {
        let Some(exe) = exe_file_name(file) else {
            continue;
        };
        if is_setup_like(&exe, true) || is_launcher(&exe) {
            continue;
        }
        if programs
            .iter()
            .any(|(seen, _)| seen.eq_ignore_ascii_case(&exe))
        {
            continue;
        }
        let stem = squash(&AppCandidate::stem(&exe));
        programs.push((exe, stem));
    }
    let exact: Vec<&str> = programs
        .iter()
        .filter(|(_, stem)| !wanted.is_empty() && *stem == wanted)
        .map(|(exe, _)| exe.as_str())
        .collect();
    // A short form of the name (`code` for `Visual Studio Code`), or the name
    // with something added (`PawnIOUtil` for `PawnIO`).
    let related = || -> Vec<&str> {
        programs
            .iter()
            .filter(|(_, stem)| {
                !wanted.is_empty()
                    && stem.chars().count() >= 3
                    && wanted.chars().count() >= 3
                    && (wanted.contains(stem.as_str()) || stem.contains(wanted.as_str()))
            })
            .map(|(exe, _)| exe.as_str())
            .take(NAMED_PER_FOLDER)
            .collect()
    };
    let chosen: Vec<&str> = if !exact.is_empty() {
        exact
    } else {
        let related = related();
        if !related.is_empty() {
            related
        } else if programs.len() == 1 {
            vec![programs[0].0.as_str()]
        } else {
            Vec::new()
        }
    };
    chosen
        .into_iter()
        .map(|exe| AppCandidate {
            name: display_name.to_owned(),
            exe: exe.to_owned(),
            folder: Some(folder.to_owned()),
            source: Source::Uninstall,
        })
        .collect()
}

/// The programs of a folder the user chose: every executable that is not
/// setup-like, once per name, named by the caller's description of the file
/// where there is one.
pub fn folder_candidates(
    folder: &str,
    files: impl IntoIterator<Item = (String, String)>,
    limit: usize,
) -> Vec<AppCandidate> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (dir, file) in files {
        let Some(exe) = exe_file_name(&file) else {
            continue;
        };
        if is_setup_like(&exe, true) || !seen.insert(exe.to_lowercase()) {
            continue;
        }
        out.push(AppCandidate {
            name: AppCandidate::stem(&exe),
            exe,
            folder: Some(if dir.is_empty() {
                folder.to_owned()
            } else {
                dir
            }),
            source: Source::Folder,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// One entry per executable (compared without regard to case): the name from
/// the best source that has one, the folder of the first entry that has one.
/// Sorted by name within the tiers of `Source::tier`: programs the user knows
/// first, programs seen only as running processes last.
pub fn merge(candidates: impl IntoIterator<Item = AppCandidate>) -> Vec<AppCandidate> {
    let mut by_exe: std::collections::HashMap<String, AppCandidate> =
        std::collections::HashMap::new();
    for candidate in candidates {
        let key = candidate.exe.to_lowercase();
        match by_exe.get_mut(&key) {
            None => {
                by_exe.insert(key, candidate);
            }
            Some(kept) => {
                // A name beats the bare executable name whatever its source;
                // among real names the better source wins.
                let better_name = (kept.is_bare() && !candidate.is_bare())
                    || (kept.is_bare() == candidate.is_bare() && candidate.source < kept.source);
                if kept.folder.is_none() && candidate.folder.is_some() {
                    kept.folder = candidate.folder.clone();
                }
                if better_name {
                    kept.name = candidate.name;
                    if candidate.folder.is_some() {
                        kept.folder = candidate.folder;
                    }
                }
                if candidate.source < kept.source {
                    kept.source = candidate.source;
                }
            }
        }
    }
    let mut merged: Vec<AppCandidate> = by_exe.into_values().collect();
    merged.sort_by_cached_key(|app| {
        (
            app.source.tier(),
            app.name.to_lowercase(),
            app.exe.to_lowercase(),
        )
    });
    merged.truncate(MAX_APPS);
    merged
}

/// How well a query matches an entry; lower is better, None for no match.
fn score(app: &AppCandidate, query: &str, words: &[&str]) -> Option<u8> {
    let name = app.name.to_lowercase();
    let exe = app.exe.to_lowercase();
    let stem = AppCandidate::stem(&exe);
    let haystack = format!("{name}\n{exe}");
    if !words.iter().all(|word| haystack.contains(word)) {
        return None;
    }
    Some(if exe == query || stem == query || name == query {
        0
    } else if name.starts_with(query) || exe.starts_with(query) {
        1
    } else if name.match_indices(query).any(|(at, _)| {
        name[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    }) {
        2
    } else if name.contains(query) || exe.contains(query) {
        3
    } else {
        4
    })
}

/// The entries a query selects, best first and at most `limit` of them, as
/// indexes into `apps`. Every word of the query has to be in the name or the
/// file name; an empty query selects the first entries as they are.
pub fn search(apps: &[AppCandidate], query: &str, limit: usize) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..apps.len().min(limit)).collect();
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<(u8, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| Some((score(app, &query, &words)?, index)))
        .collect();
    hits.sort();
    hits.into_iter()
        .take(limit)
        .map(|(_, index)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        AppCandidate, Source, UninstallEntry, app_paths_candidate, broad_folder, clean_name,
        exe_file_name, executable_path, folder_candidates, folder_tail, install_folder_candidates,
        is_setup_like, merge, running_candidate, search, shortcut_candidate, uninstall_plan,
    };

    fn app(name: &str, exe: &str, source: Source) -> AppCandidate {
        AppCandidate {
            name: name.into(),
            exe: exe.into(),
            folder: None,
            source,
        }
    }

    #[test]
    fn a_path_is_reduced_to_its_executable() {
        let cases = [
            (r"C:\Apps\Foo\foo.exe", Some(r"C:\Apps\Foo\foo.exe")),
            (r#""C:\Apps\Foo\foo.exe""#, Some(r"C:\Apps\Foo\foo.exe")),
            (
                r#""C:\Program Files\Foo\foo.exe" --flag"#,
                Some(r"C:\Program Files\Foo\foo.exe"),
            ),
            (
                r"C:\Program Files\Foo\foo.exe /silent",
                Some(r"C:\Program Files\Foo\foo.exe"),
            ),
            (r"C:\Apps\Foo\foo.EXE,0", Some(r"C:\Apps\Foo\foo.EXE")),
            (
                r#""C:\Apps\Foo\foo.exe",-103"#,
                Some(r"C:\Apps\Foo\foo.exe"),
            ),
            (r"  C:\Apps\foo.exe  ", Some(r"C:\Apps\foo.exe")),
            (r"C:\Apps\Foo\foo.ico", None),
            (r"C:\Apps\Foo\foo.dll,-5", None),
            (r"C:\Apps\Foo\foo.exe.config", None),
            (r"C:\Apps\Foo", None),
            (r#""""#, None),
            ("", None),
            (".exe", None),
        ];
        for (raw, expected) in cases {
            assert_eq!(executable_path(raw).as_deref(), expected, "{raw}");
        }
    }

    #[test]
    fn a_file_name_comes_from_the_last_path_component() {
        assert_eq!(
            exe_file_name(r"C:\a b\Chrome.exe,0").as_deref(),
            Some("Chrome.exe")
        );
        assert_eq!(
            exe_file_name("C:/a/b/tool.EXE").as_deref(),
            Some("tool.EXE")
        );
        assert_eq!(exe_file_name("chrome.exe").as_deref(), Some("chrome.exe"));
        assert_eq!(
            exe_file_name(r"\\server\share\x.exe").as_deref(),
            Some("x.exe")
        );
        // Not executables, or not file names.
        assert_eq!(exe_file_name("chrome"), None);
        assert_eq!(exe_file_name(r"C:\a\b\"), None);
        assert_eq!(exe_file_name("a:b.exe"), None);
        assert_eq!(exe_file_name("a*.exe"), None);
        assert_eq!(exe_file_name("..exe"), None);
        assert_eq!(exe_file_name(&format!("{}.exe", "x".repeat(300))), None);
        // Names are not cut inside a multi-byte character.
        assert_eq!(exe_file_name("한글앱.exe").as_deref(), Some("한글앱.exe"));
        assert_eq!(exe_file_name("한글.exé"), None);
    }

    #[test]
    fn setup_helpers_are_told_from_programs() {
        for name in [
            "unins000.exe",
            "Uninstall.exe",
            "uninst.exe",
            "msiexec.exe",
            "Deinstall-Foo.exe",
        ] {
            assert!(is_setup_like(name, false), "{name}");
        }
        for name in [
            "setup.exe",
            "FooSetup.exe",
            "installer.exe",
            "GoogleUpdate.exe",
            "Updater.EXE",
            "crashpad_handler.exe",
            "vc_redist.x64.exe",
        ] {
            assert!(is_setup_like(name, true), "{name}");
            // A vendor's own shortcut or registration may be for these.
            assert!(!is_setup_like(name, false), "{name}");
        }
        for name in [
            "chrome.exe",
            "notepad.exe",
            "Code.exe",
            "한글.exe",
            "unity.exe",
        ] {
            assert!(!is_setup_like(name, true), "{name}");
        }
    }

    #[test]
    fn shortcuts_name_programs_and_skip_uninstallers() {
        let chrome = shortcut_candidate(
            "Google Chrome",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "",
        )
        .expect("a program");
        assert_eq!(chrome.exe, "chrome.exe");
        assert_eq!(chrome.name, "Google Chrome");
        assert_eq!(
            chrome.folder.as_deref(),
            Some(r"C:\Program Files\Google\Chrome\Application")
        );
        assert_eq!(chrome.source, Source::Shortcut);
        // Setup-like targets, launchers, uninstall names and non-programs.
        assert!(shortcut_candidate("Foo", r"C:\Foo\unins000.exe", "").is_none());
        assert!(shortcut_candidate("Remove Foo", r"C:\Windows\System32\msiexec.exe", "").is_none());
        assert!(shortcut_candidate("Uninstall Foo", r"C:\Foo\foo.exe", "").is_none());
        assert!(shortcut_candidate("Foo 제거", r"C:\Foo\foo.exe", "").is_none());
        assert!(shortcut_candidate("Foo Website", "https://foo.example", "").is_none());
        assert!(shortcut_candidate("Docs", r"C:\Foo\docs.pdf", "").is_none());
        assert!(shortcut_candidate("  ", r"C:\Foo\foo.exe", "").is_none());
        // A vendor's shortcut to its updater is the vendor's call.
        assert!(shortcut_candidate("Foo Updater", r"C:\Foo\updater.exe", "").is_some());
    }

    #[test]
    fn a_shortcut_to_a_host_with_arguments_names_what_it_opens() {
        let cmd = r"C:\Windows\System32\cmd.exe";
        assert!(shortcut_candidate("Developer Prompt", cmd, "/k init.bat").is_none());
        assert!(
            shortcut_candidate("Docs folder", r"C:\Windows\explorer.exe", r"C:\Docs").is_none()
        );
        assert!(shortcut_candidate("IDLE", r"C:\Py\pythonw.exe", "-m idlelib").is_none());
        // Without arguments the shortcut is the program itself.
        assert!(shortcut_candidate("Command Prompt", cmd, "  ").is_some());
        // Other programs take arguments as a matter of course.
        assert!(shortcut_candidate("Foo Safe Mode", r"C:\Foo\foo.exe", "--safe").is_some());
    }

    #[test]
    fn app_paths_prefers_the_file_name_on_disk() {
        let found = app_paths_candidate(
            "chrome.exe",
            Some(r#""C:\Program Files\Google\Chrome.EXE""#),
        )
        .expect("registered");
        assert_eq!(found.exe, "Chrome.EXE");
        assert_eq!(found.name, "Chrome");
        assert_eq!(found.source, Source::AppPaths);
        // Without a usable path, the key is the file name.
        let found = app_paths_candidate("winword.exe", None).expect("by key");
        assert_eq!(found.exe, "winword.exe");
        assert!(found.folder.is_none());
        assert_eq!(
            app_paths_candidate("x.exe", Some(r"C:\a\b.dll")).map(|c| c.exe),
            Some("x.exe".into())
        );
        assert!(app_paths_candidate("unins000.exe", None).is_none());
        // Registrations list helpers as often as programs.
        assert!(app_paths_candidate("install.exe", None).is_none());
        assert!(app_paths_candidate("FooUpdate.exe", None).is_none());
        assert!(app_paths_candidate("notanexe", None).is_none());
    }

    #[test]
    fn uninstall_entries_that_are_not_programs_are_dropped() {
        let entry = |name: &str| UninstallEntry {
            display_name: name.into(),
            ..UninstallEntry::default()
        };
        assert!(uninstall_plan(&entry("")).is_none());
        assert!(uninstall_plan(&entry("Security Update for Windows (KB5000001)")).is_none());
        assert!(uninstall_plan(&entry("Update for Foo")).is_none());
        assert!(
            uninstall_plan(&UninstallEntry {
                system_component: true,
                ..entry("Foo")
            })
            .is_none()
        );
        assert!(
            uninstall_plan(&UninstallEntry {
                has_parent: true,
                ..entry("Foo patch")
            })
            .is_none()
        );
        assert!(uninstall_plan(&entry("Foo")).is_some());
    }

    #[test]
    fn an_uninstall_entry_leads_to_the_icon_program_or_the_install_folder() {
        let plan = uninstall_plan(&UninstallEntry {
            display_name: " Foo Bar ".into(),
            display_icon: Some(r#""C:\Apps\Foo\foobar.exe",0"#.into()),
            install_location: Some(r"C:\Apps\Foo\".into()),
            ..UninstallEntry::default()
        })
        .expect("a program");
        let exe = plan.exe.expect("from the icon");
        assert_eq!(
            (exe.exe.as_str(), exe.name.as_str()),
            ("foobar.exe", "Foo Bar")
        );
        assert_eq!(exe.source, Source::Uninstall);
        assert_eq!(plan.folder.as_deref(), Some(r"C:\Apps\Foo"));

        // An icon that is a library, an icon file or an uninstaller names no
        // program; the install folder remains.
        for icon in [
            r"C:\Apps\Foo\foo.ico",
            r"C:\Apps\Foo\unins000.exe,0",
            r"C:\Windows\System32\msiexec.exe",
            r"%SystemRoot%\Installer\{GUID}\icon.ico",
        ] {
            let plan = uninstall_plan(&UninstallEntry {
                display_name: "Foo".into(),
                display_icon: Some(icon.into()),
                install_location: Some(r"C:\Apps\Foo".into()),
                ..UninstallEntry::default()
            })
            .expect("kept");
            assert!(plan.exe.is_none(), "{icon}");
            assert_eq!(plan.folder.as_deref(), Some(r"C:\Apps\Foo"));
        }
    }

    #[test]
    fn an_icon_in_an_installer_cache_is_not_the_program() {
        for icon in [
            r"C:\ProgramData\Package Cache\{GUID}\foo-1.2.3-amd64.exe",
            r"C:\Windows\Installer\{GUID}\foo.exe",
            r"C:\Users\me\AppData\Local\Temp\{GUID}\foo.exe",
        ] {
            let plan = uninstall_plan(&UninstallEntry {
                display_name: "Foo".into(),
                display_icon: Some(icon.into()),
                install_location: Some(r"C:\Apps\Foo".into()),
                ..UninstallEntry::default()
            })
            .expect("kept");
            assert!(plan.exe.is_none(), "{icon}");
        }
    }

    #[test]
    fn install_locations_that_hold_many_programs_are_not_listed() {
        for folder in [
            r"C:\",
            r"C:",
            r"C:\Program Files",
            r"C:\Program Files (x86)\",
            r"c:\windows",
            r"C:\Windows\System32",
            r"D:\Users",
            "",
        ] {
            assert!(broad_folder(folder), "{folder}");
        }
        for folder in [
            r"C:\Program Files\Foo",
            r"D:\Games",
            r"C:\Users\me\AppData\Local\Foo",
        ] {
            assert!(!broad_folder(folder), "{folder}");
        }
        let plan = uninstall_plan(&UninstallEntry {
            display_name: "Foo".into(),
            install_location: Some(r"C:\Program Files".into()),
            ..UninstallEntry::default()
        })
        .expect("kept");
        assert!(plan.folder.is_none());
    }

    #[test]
    fn an_install_folder_yields_the_program_named_like_the_entry() {
        let names = |display: &str, files: &[&str]| -> Vec<String> {
            let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
            install_folder_candidates(display, r"C:\Apps\Foo", &files)
                .into_iter()
                .map(|c| c.exe)
                .collect()
        };
        let noise = [
            "unins000.exe",
            "crashpad_handler.exe",
            "readme.txt",
            "other.exe",
        ];
        // The file named as the entry is, whatever else is there.
        let mut files = vec!["foobar.exe", "FooBar_helper.exe"];
        files.extend(noise);
        assert_eq!(names("Foo Bar", &files), ["foobar.exe"]);
        // Without it, files whose names are related to the entry's.
        let mut files = vec!["PawnIOUtil.exe", "code.exe"];
        files.extend(noise);
        assert_eq!(names("PawnIO", &files), ["PawnIOUtil.exe"]);
        assert_eq!(names("Visual Studio Code", &files), ["code.exe"]);
        // An unrelated executable is a guess, unless it is the only one.
        assert!(names("Zed", &["a.exe", "b.exe", "setup.exe"]).is_empty());
        assert_eq!(
            names("Zed", &["editor.exe", "setup.exe", "EDITOR.exe"]),
            ["editor.exe"]
        );
        assert!(names("Zed", &[]).is_empty());
        assert!(names("", &["a.exe", "b.exe"]).is_empty());
        // Entries come out named as the Uninstall entry is.
        let found = install_folder_candidates("Foo Bar", r"C:\Apps\Foo", &["foobar.exe".into()]);
        assert!(
            found
                .iter()
                .all(|c| c.name == "Foo Bar" && c.source == Source::Uninstall)
        );
        assert_eq!(found[0].folder.as_deref(), Some(r"C:\Apps\Foo"));
    }

    #[test]
    fn a_chosen_folder_lists_each_program_once_up_to_the_limit() {
        let files = [
            ("C:\\T".to_string(), "tool.exe".to_string()),
            ("C:\\T\\bin".to_string(), "TOOL.exe".to_string()),
            ("C:\\T\\bin".to_string(), "other.exe".to_string()),
            ("C:\\T\\bin".to_string(), "unins000.exe".to_string()),
            ("C:\\T\\bin".to_string(), "notes.txt".to_string()),
            ("".to_string(), "last.exe".to_string()),
        ];
        let found = folder_candidates("C:\\T", files.clone(), 10);
        let exes: Vec<&str> = found.iter().map(|c| c.exe.as_str()).collect();
        assert_eq!(exes, ["tool.exe", "other.exe", "last.exe"]);
        assert_eq!(found[1].folder.as_deref(), Some("C:\\T\\bin"));
        // A file without a folder of its own takes the chosen one.
        assert_eq!(found[2].folder.as_deref(), Some("C:\\T"));
        assert!(found.iter().all(|c| c.source == Source::Folder));
        assert_eq!(folder_candidates("C:\\T", files, 2).len(), 2);
    }

    #[test]
    fn duplicates_merge_into_the_best_named_entry() {
        let mut from_paths = app("chrome", "Chrome.exe", Source::AppPaths);
        from_paths.folder = Some(r"C:\Chrome".into());
        let merged = merge([
            app("chrome", "chrome.exe", Source::Running),
            from_paths,
            app("Google Chrome", "CHROME.EXE", Source::Shortcut),
            app("Chrome Browser", "chrome.exe", Source::Uninstall),
            app("Notepad", "notepad.exe", Source::Running),
        ]);
        assert_eq!(merged.len(), 2);
        let chrome = merged
            .iter()
            .find(|a| a.exe.eq_ignore_ascii_case("chrome.exe"))
            .unwrap();
        assert_eq!(chrome.name, "Google Chrome");
        assert_eq!(chrome.source, Source::Shortcut);
        assert_eq!(chrome.folder.as_deref(), Some(r"C:\Chrome"));
        // Seen only as a process: last.
        assert_eq!(merged[1].exe, "notepad.exe");
    }

    #[test]
    fn a_real_name_beats_a_bare_one_from_a_better_source() {
        // The shortcut's name is the file's own; the entry's is a real name.
        let merged = merge([
            app("foo", "foo.exe", Source::Shortcut),
            app("Foo Studio", "foo.exe", Source::Uninstall),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "Foo Studio");
        assert_eq!(merged[0].source, Source::Shortcut);
    }

    #[test]
    fn the_merged_list_is_sorted_and_capped() {
        let merged = merge([
            app("beta", "b.exe", Source::Shortcut),
            app("Alpha", "a.exe", Source::Shortcut),
            app("zzz", "z.exe", Source::Running),
            app("Aardvark", "aard.exe", Source::AppPaths),
            app("Gamma", "g.exe", Source::Uninstall),
        ]);
        let names: Vec<&str> = merged.iter().map(|a| a.name.as_str()).collect();
        // What the user knows, then what was only registered, then what runs.
        assert_eq!(names, ["Alpha", "beta", "Gamma", "Aardvark", "zzz"]);
        let many = (0..super::MAX_APPS + 50)
            .map(|i| app(&format!("app{i}"), &format!("app{i}.exe"), Source::Shortcut));
        assert_eq!(merge(many).len(), super::MAX_APPS);
    }

    #[test]
    fn a_query_ranks_names_before_loose_matches() {
        let apps = merge([
            app("Google Chrome", "chrome.exe", Source::Shortcut),
            app(
                "Chrome Remote Desktop",
                "remoting_host.exe",
                Source::Shortcut,
            ),
            app("Archive Tool", "archchromeapp.exe", Source::Shortcut),
            app("Microsoft Edge", "msedge.exe", Source::Shortcut),
            app("Rich Chrome Extras", "extras.exe", Source::Shortcut),
        ]);
        let names = |query: &str, limit: usize| -> Vec<String> {
            search(&apps, query, limit)
                .into_iter()
                .map(|index| apps[index].name.clone())
                .collect()
        };
        // The exact file name first, then names that start with the query,
        // then a word inside a name, then anything that contains it.
        assert_eq!(
            names("chrome", 10),
            [
                "Google Chrome",
                "Chrome Remote Desktop",
                "Rich Chrome Extras",
                "Archive Tool",
            ]
        );
        assert_eq!(names("chrome.exe", 10), ["Google Chrome"]);
        assert_eq!(names("CHROME", 1), ["Google Chrome"]);
        // Every word has to be there, in any order.
        assert_eq!(names("edge microsoft", 10), ["Microsoft Edge"]);
        assert!(names("firefox", 10).is_empty());
        // An empty query shows the list as it is, cut at the limit.
        assert_eq!(names("  ", 2).len(), 2);
        assert_eq!(search(&apps, "", 100).len(), apps.len());
        assert!(search(&[], "x", 5).is_empty());
    }

    #[test]
    fn names_are_tidied_for_a_list() {
        assert_eq!(clean_name("  Foo \t Bar\r\n"), "Foo Bar");
        assert_eq!(clean_name("A\u{0}B"), "A B");
        assert_eq!(clean_name("\n\t "), "");
        assert_eq!(clean_name("한글 이름"), "한글 이름");
        assert_eq!(clean_name(&"x".repeat(500)).chars().count(), 120);
        let found = shortcut_candidate("  Foo\nBar ", r"C:\Foo\foo.exe", "").expect("a program");
        assert_eq!(found.name, "Foo Bar");
        let found =
            running_candidate("a.exe", None, Some("Line one\nline two")).expect("a program");
        assert_eq!(found.name, "Line one line two");
    }

    #[test]
    fn a_folder_is_shown_by_its_last_components() {
        assert_eq!(
            folder_tail(r"C:\Program Files\Google\Chrome\Application", 2),
            r"Chrome\Application"
        );
        assert_eq!(folder_tail(r"C:\Tools\Foo\", 2), r"Tools\Foo");
        assert_eq!(folder_tail("C:/a/b", 1), "b");
        assert_eq!(folder_tail(r"C:\Foo", 2), r"C:\Foo");
        assert_eq!(folder_tail(r"C:\", 2), "C:");
        assert_eq!(folder_tail("", 2), "");
    }

    #[test]
    fn a_running_process_is_named_by_its_description() {
        let found = running_candidate(
            "Code.exe",
            Some(r"C:\Users\me\AppData\Local\Programs\Code\Code.exe"),
            Some(" Visual Studio Code "),
        )
        .expect("a program");
        assert_eq!(found.name, "Visual Studio Code");
        assert_eq!(found.exe, "Code.exe");
        assert_eq!(found.source, Source::Running);
        assert_eq!(
            found.folder.as_deref(),
            Some(r"C:\Users\me\AppData\Local\Programs\Code")
        );
        assert_eq!(
            running_candidate("a.exe", None, Some("  ")).map(|c| c.name),
            Some("a".into())
        );
        // Pseudo-processes have no executable.
        assert!(running_candidate("System", None, None).is_none());
        assert!(running_candidate("Memory Compression", None, None).is_none());
    }

    #[test]
    fn korean_names_match_without_case_folding_surprises() {
        let apps = vec![app("카카오톡", "KakaoTalk.exe", Source::Shortcut)];
        assert_eq!(search(&apps, "카카오", 5), [0]);
        assert_eq!(search(&apps, "kakao", 5), [0]);
        assert_eq!(search(&apps, "KAKAOTALK.EXE", 5), [0]);
    }
}
