//! What the containers page would read from a local Docker engine, with its cost.
//! `cargo run -p goodgood-core --example docker --release`
//!
//! Reads two rounds (the second one has the CPU and rate figures) and prints
//! the engine's status, the counts and the time each round took. Container
//! names and images appear only with `--names` (the first ten, or the number
//! after it), so the output can be shared. `--pipe <\\.\pipe\name>` reads
//! that pipe instead of looking for Docker's own.
//!
//! The example only sends GET requests, like the page. On a machine with
//! no engine on a Windows pipe (a Docker engine inside WSL has none) it
//! prints `notFound`.

use goodgood_core::docker::{ContainerView, DockerMonitor};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let names = args.iter().position(|a| a == "--names").map(|at| {
        args.get(at + 1)
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(10)
    });
    let pipe = args
        .iter()
        .position(|a| a == "--pipe")
        .and_then(|at| args.get(at + 1));
    let mut monitor = match pipe {
        Some(pipe) => DockerMonitor::with_pipe(pipe),
        None => DockerMonitor::new(),
    };
    for round in 1..=2 {
        let started = Instant::now();
        let view = monitor.read();
        println!("round {round}: {:?}", started.elapsed());
        report(&view, names);
        if round == 1 {
            std::thread::sleep(Duration::from_secs(3));
        }
    }
}

fn report(view: &ContainerView, names: Option<usize>) {
    let engine = &view.engine;
    println!(
        "  status {:?}, endpoint {:?}, os {:?}, version {:?}, api {:?}, error code {:?}",
        engine.status,
        engine.endpoint,
        engine.os_type,
        engine.version,
        engine.api_version,
        engine.error_code
    );
    let running = view
        .containers
        .iter()
        .filter(|row| row.entry.running())
        .count();
    println!(
        "  {} containers listed ({} shown, {} running), stale {}, stats partial {}",
        view.total,
        view.containers.len(),
        running,
        view.stale,
        view.stats_partial
    );
    let with = |f: fn(&goodgood_core::docker::ContainerRow) -> bool| {
        view.containers.iter().filter(|row| f(row)).count()
    };
    println!(
        "  figures: cpu {}, memory {}, network {}, block io {}, pids {}",
        with(|row| row.cpu.is_some()),
        with(|row| row.mem_usage.is_some()),
        with(|row| row.net_rx.is_some()),
        with(|row| row.blk_read.is_some()),
        with(|row| row.pids.is_some())
    );
    for row in view.containers.iter().take(names.unwrap_or(0)) {
        println!(
            "  {} | {} | {} | cpu {:?} | mem {:?}",
            row.entry.name, row.entry.image, row.entry.state, row.cpu, row.mem_usage
        );
    }
}
