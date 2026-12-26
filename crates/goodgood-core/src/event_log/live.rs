//! Follows a log and hands over each new event as it is written.

use super::reader::{Decoder, Handle, code, failure};
use super::{Event, Failure};
use crate::util::{OwnedHandle, wide};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_TIMEOUT};
use windows::Win32::System::EventLog::*;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::core::PCWSTR;

/// How often the wait looks whether it should end.
const LOOK_MS: u32 = 300;
/// Events handed over at once.
const BATCH: usize = 64;

/// Hands over the events written to `channel` from now on, newest first in each
/// batch, until `cancel` is set. Blocks its thread.
pub fn follow(
    channel: &str,
    query: &str,
    cancel: &AtomicBool,
    mut batch: impl FnMut(Vec<Event>),
) -> Result<(), Failure> {
    // An unnamed manual-reset event, closed on drop.
    let signal = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map(OwnedHandle)
        .map_err(|error| failure(&error))?;
    let channel = wide(channel);
    let query = wide(query);
    // The strings are NUL-terminated and the signal outlives the subscription,
    // which is declared after it and so dropped first.
    let results = unsafe {
        EvtSubscribe(
            None,
            Some(signal.0),
            PCWSTR(channel.as_ptr()),
            PCWSTR(query.as_ptr()),
            None,
            None,
            None,
            EvtSubscribeToFutureEvents.0,
        )
    }
    .map(Handle)
    .map_err(|error| failure(&error))?;
    let mut decoder = Decoder::new()?;
    while !cancel.load(Ordering::Relaxed) {
        // A wait on a handle this function owns; a timeout only looks again.
        unsafe { WaitForSingleObject(signal.0, LOOK_MS) };
        // Reset before reading: an event written after the last read signals
        // again.
        let _ = unsafe { ResetEvent(signal.0) };
        while !cancel.load(Ordering::Relaxed) {
            let mut raw = [0isize; BATCH];
            let mut returned = 0u32;
            // `raw` holds as many handles as its length says.
            let read = unsafe { EvtNext(results.0, &mut raw, 0, 0, &mut returned) };
            match read {
                Ok(()) => {
                    let handles: Vec<Handle> = raw[..(returned as usize).min(BATCH)]
                        .iter()
                        .map(|handle| Handle(EVT_HANDLE(*handle)))
                        .collect();
                    let events = handles.iter().rev().filter_map(|h| decoder.event(h));
                    batch(events.collect());
                }
                Err(error) if [ERROR_NO_MORE_ITEMS.0, ERROR_TIMEOUT.0].contains(&code(&error)) => {
                    break;
                }
                Err(error) => return Err(failure(&error)),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::follow;
    use crate::event_log::Failure;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_cancelled_follow_ends_and_a_missing_log_says_so() {
        assert_eq!(
            follow("System", "*", &AtomicBool::new(true), |_| {}),
            Ok(())
        );
        assert_eq!(
            follow("GoodGood-No-Such", "*", &AtomicBool::new(true), |_| {}),
            Err(Failure::Missing)
        );
    }
}
