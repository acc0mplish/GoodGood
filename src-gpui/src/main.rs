// A GUI-subsystem program in every build: a debug build started from Explorer
// would otherwise open a console window. The dev launcher passes its own
// standard handles to the child, and panics and startup diagnostics go to the
// log file, so nothing needs the console.
#![windows_subsystem = "windows"]

fn main() -> anyhow::Result<()> {
    goodgood_native::run()
}
