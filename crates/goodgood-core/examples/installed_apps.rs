//! The installed-app list a rule's program box offers, with its cost.
//! `cargo run -p goodgood-core --example installed_apps --release`
//!
//! Prints counts, timings and how many entries point at a file that exists.
//! Program names appear only with `--names` (the first twenty, or the number
//! after it); folders and paths are never printed, so the output can be shared.
//! `--query <text>` shows what the box would list for that text, and
//! `--folder <path>` times the search of a folder (its programs' names only).

use goodgood_core::installed_apps::{self, Source};
use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let names = args.iter().position(|a| a == "--names").map(|at| {
        args.get(at + 1)
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(20)
    });
    let query = args
        .iter()
        .position(|a| a == "--query")
        .and_then(|at| args.get(at + 1))
        .cloned();

    if let Some(folder) = args
        .iter()
        .position(|a| a == "--folder")
        .and_then(|at| args.get(at + 1))
    {
        let started = Instant::now();
        let found = installed_apps::list_in_folder(Path::new(folder));
        println!(
            "folder scan: {} programs{} in {:?}",
            found.apps.len(),
            if found.truncated { " (truncated)" } else { "" },
            started.elapsed()
        );
        for app in found.apps.iter().take(names.unwrap_or(5)) {
            println!("  {} | {}", app.name, app.exe);
        }
        return;
    }
    for run in ["cold", "warm"] {
        let started = Instant::now();
        let (listed, times) = installed_apps::list_installed_timed();
        println!(
            "{run}: {} programs in {:?} (uninstall {:?}, app paths {:?}, shortcuts {:?}, \
             install folders {:?} for {} entries, descriptions+merge {:?})",
            listed.apps.len(),
            started.elapsed(),
            times.uninstall,
            times.app_paths,
            times.shortcuts,
            times.install_folders,
            times.folders_searched,
            times.descriptions
        );
        println!(
            "  before merging: uninstall icons {}, app paths {}, shortcuts {}, install folders {}",
            times.raw[0], times.raw[1], times.raw[2], times.raw[3]
        );
        if run == "cold" {
            report(&listed, names, query.as_deref());
        }
    }
}

fn report(listed: &installed_apps::InstalledApps, names: Option<usize>, query: Option<&str>) {
    let apps = &listed.apps;
    println!("failed flag: {}", listed.failed);
    for source in [
        Source::Shortcut,
        Source::Uninstall,
        Source::AppPaths,
        Source::Folder,
    ] {
        let count = apps.iter().filter(|app| app.source == source).count();
        println!("  best source {source:?}: {count}");
    }
    let with_folder = apps.iter().filter(|a| a.folder.is_some()).count();
    let existing = apps
        .iter()
        .filter(|a| {
            a.folder
                .as_deref()
                .is_some_and(|folder| Path::new(folder).join(&a.exe).is_file())
        })
        .count();
    let bare = apps.iter().filter(|a| a.is_bare()).count();
    println!(
        "  with a folder: {with_folder}, the file exists: {existing} ({}%), \
         named only by its file: {bare}",
        existing * 100 / with_folder.max(1)
    );
    let distinct = apps
        .iter()
        .map(|a| a.exe.to_lowercase())
        .collect::<std::collections::HashSet<_>>()
        .len();
    println!("  distinct executables: {distinct} of {}", apps.len());
    if let Some(count) = names {
        println!("first {count}:");
        for app in apps.iter().take(count) {
            println!("  {} | {} | {:?}", app.name, app.exe, app.source);
        }
    }
    if let Some(query) = query {
        let started = Instant::now();
        let hits = installed_apps::search(apps, query, 50);
        println!(
            "query {query:?}: {} hits in {:?}",
            hits.len(),
            started.elapsed()
        );
        for index in hits.iter().take(names.unwrap_or(8)) {
            let app = &apps[*index];
            println!("  {} | {} | {:?}", app.name, app.exe, app.source);
        }
    }
}
