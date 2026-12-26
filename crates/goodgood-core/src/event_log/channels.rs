//! The logs of this computer, and saving one to a file.

use super::reader::{Handle, code, failure};
use super::{Failure, Source};
use crate::util::{from_wide, wide};
use std::path::Path;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS};
use windows::Win32::System::EventLog::*;
use windows::core::PCWSTR;

/// Every log that can be read newest first, by name. Debug and analytic logs
/// cannot be, and are left out.
pub fn channels() -> Result<Vec<String>, Failure> {
    // No session: this computer.
    let list = unsafe { EvtOpenChannelEnum(None, 0) }.map_err(|error| failure(&error))?;
    let list = Handle(list);
    let mut out = Vec::new();
    let mut buffer = vec![0u16; 512];
    loop {
        let mut used = 0u32;
        // The buffer is writable and its length goes with it.
        match unsafe { EvtNextChannelPath(list.0, Some(&mut buffer), &mut used) } {
            Ok(()) => {
                let name = from_wide(&buffer);
                if readable(&name) {
                    out.push(name);
                }
            }
            Err(error) if code(&error) == ERROR_INSUFFICIENT_BUFFER.0 => {
                buffer.resize((used as usize).max(buffer.len() + 1), 0);
            }
            Err(error) if code(&error) == ERROR_NO_MORE_ITEMS.0 => break,
            Err(error) => return Err(failure(&error)),
        }
    }
    out.sort_by_key(|name| name.to_lowercase());
    Ok(out)
}

fn readable(name: &str) -> bool {
    let name = wide(name);
    // The name is NUL-terminated and outlives the call.
    let Ok(config) = (unsafe { EvtOpenChannelConfig(None, PCWSTR(name.as_ptr()), 0) }) else {
        return false;
    };
    let config = Handle(config);
    let mut value = EVT_VARIANT::default();
    let mut used = 0u32;
    // The type is a number, so one variant is all the room it takes.
    let read = unsafe {
        EvtGetChannelConfigProperty(
            config.0,
            EvtChannelConfigType,
            0,
            size_of::<EVT_VARIANT>() as u32,
            Some(&mut value),
            &mut used,
        )
    };
    // The property is documented as a 32-bit unsigned value.
    read.is_ok()
        && [EvtChannelTypeAdmin.0, EvtChannelTypeOperational.0]
            .contains(&(unsafe { value.Anonymous.UInt32Val } as i32))
}

/// Saves the events of `source` that match `query` to a new `.evtx` file.
pub fn export(source: &Source, query: &str, target: &Path) -> Result<(), Failure> {
    let (path, kind) = match source {
        Source::Channel(name) => (wide(name), EvtExportLogChannelPath),
        Source::File(path) => (wide(&path.to_string_lossy()), EvtExportLogFilePath),
    };
    let query = wide(query);
    let target = wide(&target.to_string_lossy());
    // The strings are NUL-terminated and outlive the call.
    unsafe {
        EvtExportLog(
            None,
            PCWSTR(path.as_ptr()),
            PCWSTR(query.as_ptr()),
            PCWSTR(target.as_ptr()),
            kind.0,
        )
    }
    .map_err(|error| failure(&error))
}

#[cfg(test)]
mod tests {
    use super::{channels, export};
    use crate::event_log::detail::{Details, Key};
    use crate::event_log::{Event, Failure, Source, reader::read};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn every_listed_log_can_be_read_newest_first() {
        let all = channels().unwrap();
        for name in ["Application", "System"] {
            assert!(all.iter().any(|other| other == name));
        }
        for name in all {
            let read = super::super::reader::open(&Source::Channel(name.clone()), "*", false);
            assert!(
                matches!(read, Ok(_) | Err(Failure::Denied | Failure::Missing)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_saved_file_reads_back_the_same_events() {
        let file = std::env::temp_dir().join(format!("goodgood-evtx-{}.evtx", std::process::id()));
        let system = Source::Channel("System".into());
        let query = "*[System[(Level=2 or Level=3)]]";
        export(&system, query, &file).unwrap();
        let list = |source: &Source| {
            let mut events: Vec<Event> = Vec::new();
            read(source, query, 500, &AtomicBool::new(false), |batch| {
                events.extend(batch);
            })
            .unwrap();
            events
        };
        let saved = Source::File(file.clone());
        let read_back = list(&saved);
        let records = |events: &[Event]| events.iter().map(|e| e.time).collect::<Vec<_>>();
        let same = records(&read_back) == records(&list(&system));
        let found = read_back.first().map(|event| {
            Details::default()
                .read(&Key::of(&saved, event), false)
                .is_ok()
        });
        let _ = std::fs::remove_file(&file);
        assert!(same && found != Some(false));
    }
}
