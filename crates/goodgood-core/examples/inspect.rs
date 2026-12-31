//! The process inspection's accuracy and cost on this machine.
//! `cargo run -p goodgood-core --example inspect --release -- --self`
//!
//! Targets: `--self`, `--pid <n>`, or `--name <image.exe>` (every running
//! instance, numbered; no PID, user or path is printed). `--kind` picks
//! `threads`, `handles`, `modules` or `memory` (default: all four) and
//! `--runs <n>` repeats each read to show its time. `--check` compares what was
//! read with other ways of reading the same process: `NtGetNextThread` for the
//! thread count, `GetProcessHandleCount` for the handle count and
//! `EnumProcessModulesEx` for the modules (that one opens the process for
//! `PROCESS_VM_READ`, which the inspection itself never does; it is only the
//! reference here). `--names` also prints the module file names and the
//! names threads gave themselves.

use goodgood_core::inspect::{Access, Body, inspect, model};
use std::collections::BTreeMap;
use std::time::Instant;
use windows::Win32::Foundation::{CloseHandle, HANDLE, NTSTATUS};
use windows::Win32::System::ProcessStatus::{EnumProcessModulesEx, LIST_MODULES_ALL};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetExitCodeThread, GetProcessHandleCount, OpenProcess,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtGetNextThread(
        process: HANDLE,
        thread: HANDLE,
        access: u32,
        attributes: u32,
        flags: u32,
        new: *mut HANDLE,
    ) -> NTSTATUS;
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let kinds: Vec<String> = match value("--kind") {
        Some(kind) => vec![kind],
        None => ["threads", "handles", "modules", "memory"]
            .map(String::from)
            .to_vec(),
    };
    let runs: usize = value("--runs").and_then(|n| n.parse().ok()).unwrap_or(1);
    let names = has("--names");
    let check = has("--check");
    // Makes this process large first: blocked threads and event handles, to
    // see the row limits and the time a big process takes.
    let _stress = value("--stress").map(|spec| {
        let mut parts = spec.split(',').map(|n| n.parse::<usize>().unwrap_or(0));
        stress(parts.next().unwrap_or(0), parts.next().unwrap_or(0))
    });

    let mut targets: Vec<(u32, i64)> = Vec::new();
    if has("--self") {
        let pid = unsafe { GetCurrentProcessId() };
        targets.push((pid, 0));
    }
    if let Some(pid) = value("--pid").and_then(|n| n.parse().ok()) {
        targets.push((pid, 0));
    }
    if let Some(image) = value("--name") {
        let found = goodgood_core::process::find(&image);
        println!("{} instance(s) running", found.len());
        targets.extend(found.iter().map(|f| (f.pid, f.create_time)));
    }
    if targets.is_empty() {
        println!(
            "usage: --self | --pid <n> | --name <image.exe> [--kind k] [--runs n] [--check] [--names]"
        );
        return;
    }
    for (number, (pid, create_time)) in targets.into_iter().enumerate() {
        println!("== target {number}");
        for kind in &kinds {
            run(pid, create_time, kind, runs, names, check);
        }
    }
}

fn run(pid: u32, create_time: i64, kind: &str, runs: usize, names: bool, check: bool) {
    let mut times = Vec::new();
    let mut reply = None;
    for _ in 0..runs.max(1) {
        let started = Instant::now();
        let read = inspect(pid, create_time, kind);
        times.push(started.elapsed().as_secs_f64() * 1000.);
        reply = Some(read);
    }
    let reply = reply.unwrap();
    times.sort_by(f64::total_cmp);
    println!(
        "{kind:8} access={:?} partial={} truncated={:?} inspect={}ms (wall min {:.1} / median {:.1} / max {:.1} ms over {} run(s))",
        reply.access,
        reply.partial,
        reply.truncated.map(|t| t.rows),
        reply.elapsed_ms,
        times[0],
        times[times.len() / 2],
        times[times.len() - 1],
        times.len()
    );
    if reply.access != Access::Ok {
        return;
    }
    match &reply.body {
        Body::Threads { rows } => threads(rows, names, check, pid),
        Body::Handles {
            total,
            by_type,
            rows,
        } => {
            println!("         {total} handles, {} listed", rows.len());
            let top: Vec<String> = by_type
                .iter()
                .take(6)
                .map(|t| format!("{}={}", t.type_name, t.count))
                .collect();
            println!("         top types: {}", top.join(", "));
            println!("         {} types in all", by_type.len());
            if check {
                match reference_handle_count(pid) {
                    Some(count) => println!(
                        "         check: GetProcessHandleCount={count} (difference {:+})",
                        *total as i64 - count as i64
                    ),
                    None => println!("         check: GetProcessHandleCount unavailable"),
                }
            }
        }
        Body::Modules { rows } => {
            let with_path = rows.iter().filter(|m| m.path.is_some()).count();
            let with_version = rows.iter().filter(|m| m.version.is_some()).count();
            let with_description = rows.iter().filter(|m| m.description.is_some()).count();
            println!(
                "         {} modules ({with_path} with a path, {with_description} with a description, {with_version} with a version)",
                rows.len()
            );
            if names {
                for module in rows {
                    println!(
                        "           {}",
                        module.name.as_deref().unwrap_or("(unnamed)")
                    );
                }
            }
            if pid == unsafe { GetCurrentProcessId() } {
                for library in ["ntdll.dll", "kernel32.dll", "kernelbase.dll"] {
                    let listed = rows.iter().any(|m| {
                        m.name
                            .as_deref()
                            .is_some_and(|name| name.eq_ignore_ascii_case(library))
                    });
                    println!(
                        "         known library {library}: {}",
                        if listed { "listed" } else { "MISSING" }
                    );
                }
            }
            if check {
                match reference_modules(pid) {
                    Some(reference) => {
                        let derived: std::collections::BTreeSet<u64> =
                            rows.iter().map(|m| m.base).collect();
                        let missing = reference.difference(&derived).count();
                        let extra = derived.difference(&reference).count();
                        println!(
                            "         check: EnumProcessModulesEx={} modules; in the reference but not derived: {missing}; derived but not in the reference: {extra}",
                            reference.len()
                        );
                        if names {
                            for module in rows.iter().filter(|m| !reference.contains(&m.base)) {
                                println!(
                                    "           not in the loader list: {}",
                                    module.name.as_deref().unwrap_or("(unnamed)")
                                );
                            }
                        }
                    }
                    None => {
                        println!("         check: EnumProcessModulesEx unavailable (open refused)")
                    }
                }
            }
        }
        Body::Memory {
            totals,
            allocations,
        } => {
            let mib = |bytes: u64| bytes as f64 / (1024. * 1024.);
            println!(
                "         {} allocations; committed MiB image {:.1} / mapped {:.1} / private {:.1}; reserved MiB image {:.1} / mapped {:.1} / private {:.1}",
                allocations.len(),
                mib(totals.image.committed),
                mib(totals.mapped.committed),
                mib(totals.private.committed),
                mib(totals.image.reserved),
                mib(totals.mapped.reserved),
                mib(totals.private.reserved)
            );
            let with_path = allocations.iter().filter(|a| a.path.is_some()).count();
            println!(
                "         {} images, {} mapped views, {} private ({with_path} with a file)",
                totals.image.allocations, totals.mapped.allocations, totals.private.allocations
            );
        }
        Body::Environment { rows } => {
            println!("         {} environment variables", rows.len());
            if names {
                for row in rows {
                    println!("           {}", row.key);
                }
            }
        }
        Body::Connections { rows, complete } => {
            println!(
                "         {} sockets{}",
                rows.len(),
                if *complete { "" } else { " (incomplete)" }
            );
            if names {
                for row in rows {
                    println!(
                        "           {} {}:{} -> {} {}",
                        row.protocol,
                        row.local_address,
                        row.local_port,
                        row.remote_address.as_deref().unwrap_or("-"),
                        row.remote_port
                            .map(|port| port.to_string())
                            .unwrap_or_else(|| "-".into())
                    );
                }
            }
        }
        Body::None => {}
    }
}

fn threads(rows: &[model::ThreadRow], names: bool, check: bool, pid: u32) {
    let mut states: BTreeMap<String, usize> = BTreeMap::new();
    for row in rows {
        *states.entry(format!("{:?}", row.state)).or_default() += 1;
    }
    let named = rows.iter().filter(|t| t.name.is_some()).count();
    let started = rows.iter().filter(|t| t.start_address.is_some()).count();
    let located = rows.iter().filter(|t| t.start_module.is_some()).count();
    println!(
        "         {} threads ({named} named, {started} with a start address, {located} with a start module); states {states:?}",
        rows.len()
    );
    if names {
        for row in rows.iter().filter(|t| t.name.is_some()).take(20) {
            println!(
                "           {} {}+{:#x}",
                row.name.as_deref().unwrap_or_default(),
                row.start_module.as_deref().unwrap_or("?"),
                row.start_offset.unwrap_or(0)
            );
        }
    }
    if check {
        match reference_thread_count(pid) {
            Some((found, alive)) => println!(
                "         check: NtGetNextThread found {found}, {alive} still running (difference to running {:+})",
                rows.len() as i64 - alive as i64
            ),
            None => println!("         check: NtGetNextThread unavailable (open refused)"),
        }
    }
}

/// Counts a process's threads by walking `NtGetNextThread`, an interface
/// that does not use the system process list the inspection reads. Returns
/// the threads the walk found and, of those, the ones still running (the
/// walk also finds a thread that has exited but is still referenced).
fn reference_thread_count(pid: u32) -> Option<(usize, usize)> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) }.ok()?;
    let (mut found, mut alive) = (0usize, 0usize);
    let mut previous = HANDLE::default();
    loop {
        let mut next = HANDLE::default();
        // THREAD_QUERY_LIMITED_INFORMATION.
        let status = unsafe { NtGetNextThread(process, previous, 0x800, 0, 0, &mut next) };
        if !previous.is_invalid() {
            let _ = unsafe { CloseHandle(previous) };
        }
        if status.0 < 0 {
            break;
        }
        found += 1;
        let mut code = 0u32;
        // 259 is STILL_ACTIVE.
        if unsafe { GetExitCodeThread(next, &mut code) }.is_ok() && code == 259 {
            alive += 1;
        }
        previous = next;
    }
    let _ = unsafe { CloseHandle(process) };
    Some((found, alive))
}

fn reference_handle_count(pid: u32) -> Option<u32> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) }.ok()?;
    let mut count = 0u32;
    let ok = unsafe { GetProcessHandleCount(process, &mut count) }.is_ok();
    let _ = unsafe { CloseHandle(process) };
    ok.then_some(count)
}

fn reference_modules(pid: u32) -> Option<std::collections::BTreeSet<u64>> {
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) }.ok()?;
    let mut modules = vec![windows::Win32::Foundation::HMODULE::default(); 8192];
    let mut needed = 0u32;
    let ok = unsafe {
        EnumProcessModulesEx(
            process,
            modules.as_mut_ptr(),
            (modules.len() * std::mem::size_of::<windows::Win32::Foundation::HMODULE>()) as u32,
            &mut needed,
            LIST_MODULES_ALL,
        )
    }
    .is_ok();
    let _ = unsafe { CloseHandle(process) };
    if !ok {
        return None;
    }
    let count = needed as usize / std::mem::size_of::<windows::Win32::Foundation::HMODULE>();
    Some(
        modules
            .iter()
            .take(count.min(modules.len()))
            .map(|m| m.0 as usize as u64)
            .collect(),
    )
}

/// Starts `threads` threads that wait until the returned guard drops, and
/// opens `handles` events.
fn stress(threads: usize, handles: usize) -> impl Drop {
    use windows::Win32::System::Threading::CreateEventW;
    struct Guard(
        Option<std::sync::mpsc::Sender<()>>,
        Vec<std::thread::JoinHandle<()>>,
        Vec<HANDLE>,
    );
    impl Drop for Guard {
        fn drop(&mut self) {
            drop(self.0.take());
            for worker in self.1.drain(..) {
                let _ = worker.join();
            }
            for event in self.2.drain(..) {
                let _ = unsafe { CloseHandle(event) };
            }
        }
    }
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
    let workers = (0..threads)
        .filter_map(|_| {
            let wait = wait.clone();
            std::thread::Builder::new()
                .stack_size(64 * 1024)
                .spawn(move || {
                    // One thread holds the lock while it waits; the rest wait on the lock.
                    let _ = wait.lock().map(|wait| wait.recv());
                })
                .ok()
        })
        .collect::<Vec<_>>();
    let events = (0..handles)
        .filter_map(|_| unsafe { CreateEventW(None, false, false, None) }.ok())
        .collect::<Vec<_>>();
    println!(
        "stress: {} threads started, {} events opened",
        workers.len(),
        events.len()
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    Guard(Some(release), workers, events)
}
