//! Photographs the Windows windows of the given items, to see that they are
//! found on this Windows. Opens them on the desktop it is started on.
//!
//! `cargo run -p goodgood-core --example screens -- <folder> W-44 W-41 …`
//!
//! The pictures can show names of accounts and shares: keep them to yourself.

use std::time::Instant;

use goodgood_core::audit::screens::{Progress, take};

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let folder = std::path::PathBuf::from(args.next().expect("a folder"));
    std::fs::create_dir_all(&folder)?;
    let items: Vec<String> = args.collect();
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    let started = Instant::now();
    let taken = take(&items, true, &Progress::new());
    for (index, shot) in taken.shots.iter().enumerate() {
        let name = format!("{}-{index}.png", shot.item);
        std::fs::write(folder.join(&name), shot.png())?;
        println!("{} {} names={}", shot.item, shot.label, shot.names);
    }
    for (item, miss) in &taken.missed {
        println!("{item} missed: {}", miss.code());
    }
    println!("{:.1} s", started.elapsed().as_secs_f32());
    Ok(())
}
