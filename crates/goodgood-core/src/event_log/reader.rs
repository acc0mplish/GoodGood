//! Reads events newest first, a batch at a time.

use super::{Audit, Event, Failure, Level, Source};
use crate::util::{ticks_to_unix_ms, wide};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_EVT_CHANNEL_NOT_FOUND, ERROR_EVT_INVALID_QUERY,
    ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
    WIN32_ERROR,
};
use windows::Win32::System::EventLog::*;
use windows::core::PCWSTR;

/// The most events kept for one list.
pub const MOST: usize = 50_000;
/// Events asked for at once; some channels refuse large batches.
const BATCH: usize = 256;
/// UTF-16 units of an event's values kept for searching.
const MOST_DATA: usize = 600;

/// How a read ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub count: usize,
    /// Older events were left unread because the limit was reached.
    pub more: bool,
    pub cancelled: bool,
    /// The error that stopped the read early; what came before it is kept.
    pub stopped: Option<u32>,
}

/// Closes the wrapped event handle on drop.
pub(super) struct Handle(pub EVT_HANDLE);

// Event handles are process-wide; each is used by one thread at a time.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // The handle came from an Evt function and is closed once.
        let _ = unsafe { EvtClose(self.0) };
    }
}

pub(super) fn code(error: &windows::core::Error) -> u32 {
    WIN32_ERROR::from_error(error).map_or(error.code().0 as u32, |code| code.0)
}

pub(super) fn failure(error: &windows::core::Error) -> Failure {
    match WIN32_ERROR(code(error)) {
        ERROR_ACCESS_DENIED => Failure::Denied,
        ERROR_EVT_CHANNEL_NOT_FOUND | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {
            Failure::Missing
        }
        ERROR_EVT_INVALID_QUERY => Failure::Query,
        other => Failure::Other(other.0),
    }
}

/// Opens `query` on `source`, newest event first unless `oldest` is set.
pub(super) fn open(source: &Source, query: &str, oldest: bool) -> Result<Handle, Failure> {
    let (path, kind) = match source {
        Source::Channel(name) => (wide(name), EvtQueryChannelPath),
        Source::File(path) => (wide(&path.to_string_lossy()), EvtQueryFilePath),
    };
    let query = wide(query);
    let direction = if oldest {
        EvtQueryForwardDirection
    } else {
        EvtQueryReverseDirection
    };
    // Both strings are NUL-terminated and outlive the call.
    unsafe {
        EvtQuery(
            None,
            PCWSTR(path.as_ptr()),
            PCWSTR(query.as_ptr()),
            kind.0 | direction.0,
        )
    }
    .map(Handle)
    .map_err(|error| failure(&error))
}

/// The next events of a result set; empty at its end.
pub(super) fn next(results: &Handle, size: &mut usize) -> Result<Vec<Handle>, u32> {
    loop {
        let mut raw = vec![0isize; (*size).max(1)];
        let mut returned = 0u32;
        // `raw` holds as many handles as its length says.
        match unsafe { EvtNext(results.0, &mut raw, u32::MAX, 0, &mut returned) } {
            Ok(()) => {
                raw.truncate(returned as usize);
                return Ok(raw.into_iter().map(|h| Handle(EVT_HANDLE(h))).collect());
            }
            Err(error) if code(&error) == ERROR_NO_MORE_ITEMS.0 => return Ok(Vec::new()),
            // A batch too large for the channel fails whole; a smaller one works.
            Err(_) if *size > 1 => *size /= 4,
            Err(error) => return Err(code(&error)),
        }
    }
}

/// Renders the values a context selects into a reusable buffer.
pub(super) struct Renderer {
    context: Handle,
    buffer: Vec<u64>,
}

impl Renderer {
    pub fn new(kind: EVT_RENDER_CONTEXT_FLAGS) -> Result<Self, Failure> {
        // No value paths are passed, as these two contexts require.
        let context =
            unsafe { EvtCreateRenderContext(None, kind.0) }.map_err(|error| failure(&error))?;
        Ok(Self {
            context: Handle(context),
            buffer: vec![0; 512],
        })
    }

    pub fn values(&mut self, event: &Handle) -> Option<&[EVT_VARIANT]> {
        let mut used = 0u32;
        let mut count = 0u32;
        for _ in 0..2 {
            // The buffer is writable, 8-byte aligned as the variants need, and
            // its size in bytes is passed in.
            let result = unsafe {
                EvtRender(
                    Some(self.context.0),
                    event.0,
                    EvtRenderEventValues.0,
                    (self.buffer.len() * 8) as u32,
                    Some(self.buffer.as_mut_ptr().cast()),
                    &mut used,
                    &mut count,
                )
            };
            match result {
                // Windows wrote `count` variants at the start of the buffer; the
                // strings they point to are in the same buffer.
                Ok(()) => {
                    return Some(unsafe {
                        std::slice::from_raw_parts(self.buffer.as_ptr().cast(), count as usize)
                    });
                }
                Err(error) if code(&error) == ERROR_INSUFFICIENT_BUFFER.0 => {
                    self.buffer.resize((used as usize).div_ceil(8), 0);
                }
                Err(_) => return None,
            }
        }
        None
    }
}

fn kind(value: &EVT_VARIANT) -> i32 {
    value.Type as i32
}

/// The text of a string value.
fn text(value: &EVT_VARIANT) -> Option<&[u16]> {
    if kind(value) != EvtVarTypeString.0 {
        return None;
    }
    // The type says the string member is set, and it is NUL-terminated.
    unsafe {
        let pointer = &value.Anonymous.StringVal;
        (!pointer.is_null()).then(|| pointer.as_wide())
    }
}

/// An unsigned value of any width, hexadecimal ones included.
#[allow(non_upper_case_globals)]
fn number(value: &EVT_VARIANT) -> Option<u64> {
    let kind = EVT_VARIANT_TYPE(kind(value));
    // Each member is read only when the type names it.
    unsafe {
        Some(match kind {
            EvtVarTypeByte => value.Anonymous.ByteVal.into(),
            EvtVarTypeUInt16 => value.Anonymous.UInt16Val.into(),
            EvtVarTypeUInt32 | EvtVarTypeHexInt32 => value.Anonymous.UInt32Val.into(),
            EvtVarTypeUInt64 | EvtVarTypeHexInt64 | EvtVarTypeFileTime => value.Anonymous.UInt64Val,
            _ => return None,
        })
    }
}

enum Part<'a> {
    Text(&'a [u16]),
    Number { value: u64, hex: bool },
    Empty,
}

/// Turns one decoded value, apart from Windows' variant, into its part.
fn part<'a>(text: Option<&'a [u16]>, number: Option<u64>, hex: bool) -> Part<'a> {
    if let Some(units) = text {
        Part::Text(units)
    } else if let Some(value) = number {
        Part::Number { value, hex }
    } else {
        Part::Empty
    }
}

/// Joins one part per value into lines, cut to a bounded length.
fn join_data<'a>(parts: impl Iterator<Item = Part<'a>>) -> Box<str> {
    let mut out = String::new();
    let mut room = MOST_DATA;
    for (index, part) in parts.enumerate() {
        // Empty values keep their line: a line's place says which value it is.
        if index > 0 {
            if room == 0 {
                break;
            }
            out.push('\n');
            room -= 1;
        }
        match part {
            Part::Text(units) => {
                let take = units.len().min(room);
                let shown = units.get(..take).unwrap_or_default();
                out.extend(
                    char::decode_utf16(shown.iter().copied())
                        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                        .map(|c| if c == '\n' { ' ' } else { c }),
                );
                room -= take;
            }
            Part::Number { value, hex } => {
                let formatted = if hex {
                    format!("{value:#x}")
                } else {
                    value.to_string()
                };
                let take = formatted.chars().count().min(room);
                out.extend(formatted.chars().take(take));
                room -= take;
            }
            Part::Empty => {}
        }
        if room == 0 {
            break;
        }
    }
    out.into_boxed_str()
}

/// An event's values, one per line, cut to a bounded length.
fn data(values: &[EVT_VARIANT]) -> Box<str> {
    join_data(values.iter().map(|value| {
        let hex = [EvtVarTypeHexInt32.0, EvtVarTypeHexInt64.0].contains(&kind(value));
        part(text(value), number(value), hex)
    }))
}

const AUDIT_SUCCESS: u64 = 0x0020_0000_0000_0000;
const AUDIT_FAILURE: u64 = 0x0010_0000_0000_0000;

fn level(value: u64) -> Level {
    match value {
        1 => Level::Critical,
        2 => Level::Error,
        3 => Level::Warning,
        5 => Level::Verbose,
        _ => Level::Information,
    }
}

/// Turns event handles into `Event`s, sharing repeated names.
pub(super) struct Decoder {
    system: Renderer,
    user: Renderer,
    names: HashMap<Vec<u16>, Arc<str>>,
}

impl Decoder {
    pub fn new() -> Result<Self, Failure> {
        Ok(Self {
            system: Renderer::new(EvtRenderContextSystem)?,
            user: Renderer::new(EvtRenderContextUser)?,
            names: HashMap::new(),
        })
    }

    pub fn event(&mut self, handle: &Handle) -> Option<Event> {
        let names = &mut self.names;
        let mut name = |value: Option<&EVT_VARIANT>| -> Arc<str> {
            let units = value.and_then(text).unwrap_or_default();
            if let Some(name) = names.get(units) {
                return name.clone();
            }
            let shared: Arc<str> = String::from_utf16_lossy(units).into();
            names.insert(units.to_vec(), shared.clone());
            shared
        };
        let values = self.system.values(handle)?;
        let at = |id: EVT_SYSTEM_PROPERTY_ID| values.get(id.0 as usize);
        let value = |id| at(id).and_then(number).unwrap_or_default();
        let keywords = value(EvtSystemKeywords);
        let audit = if keywords & AUDIT_FAILURE != 0 {
            Some(Audit::Failure)
        } else if keywords & AUDIT_SUCCESS != 0 {
            Some(Audit::Success)
        } else {
            None
        };
        let mut event = Event {
            record: value(EvtSystemEventRecordId),
            time: ticks_to_unix_ms(value(EvtSystemTimeCreated) as i64),
            id: value(EvtSystemEventID) as u16,
            level: level(value(EvtSystemLevel)),
            audit,
            channel: name(at(EvtSystemChannel)),
            provider: name(at(EvtSystemProviderName)),
            data: Box::default(),
            file: None,
        };
        event.data = self.user.values(handle).map(data).unwrap_or_default();
        Some(event)
    }
}

/// Reads up to `limit` events that match `query`, handing over each batch.
pub fn read(
    source: &Source,
    query: &str,
    limit: usize,
    cancel: &AtomicBool,
    mut batch: impl FnMut(Vec<Event>),
) -> Result<Outcome, Failure> {
    let results = open(source, query, false)?;
    let mut decoder = Decoder::new()?;
    let mut outcome = Outcome::default();
    let file = match source {
        Source::File(path) => Some(Arc::new(path.clone())),
        Source::Channel(_) => None,
    };
    // A screenful first, so that the list appears at once.
    let mut size = 64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            break;
        }
        let handles = match next(&results, &mut size) {
            Ok(handles) if handles.is_empty() => break,
            Ok(handles) => handles,
            // Nothing was read at all: that is a failure, not an empty log.
            Err(code) if outcome.count == 0 => return Err(Failure::Other(code)),
            Err(code) => {
                outcome.stopped = Some(code);
                break;
            }
        };
        let room = limit - outcome.count;
        let events: Vec<Event> = handles
            .iter()
            .take(room)
            .filter_map(|handle| {
                let mut event = decoder.event(handle)?;
                event.file = file.clone();
                Some(event)
            })
            .collect();
        outcome.count += events.len();
        batch(events);
        if handles.len() > room {
            outcome.more = true;
            break;
        }
        if size == 64 {
            size = BATCH;
        }
    }
    Ok(outcome)
}

/// When the oldest event still in the log was written; `None` for an empty log.
pub fn oldest(source: &Source) -> Result<Option<i64>, Failure> {
    let results = open(source, "*", true)?;
    let handles = next(&results, &mut 1).map_err(Failure::Other)?;
    let Some(handle) = handles.first() else {
        return Ok(None);
    };
    let mut system = Renderer::new(EvtRenderContextSystem)?;
    Ok(system
        .values(handle)
        .and_then(|values| values.get(EvtSystemTimeCreated.0 as usize))
        .and_then(number)
        .map(|ticks| ticks_to_unix_ms(ticks as i64)))
}

#[cfg(test)]
mod tests {
    use super::{MOST_DATA, Outcome, Part, join_data, oldest, part, read};
    use crate::event_log::{Event, Failure, Filter, Level, Source, filter::xpath};
    use std::sync::atomic::AtomicBool;

    fn collect(query: &str, limit: usize) -> (Outcome, Vec<Event>) {
        let mut events = Vec::new();
        let outcome = read(
            &Source::Channel("System".into()),
            query,
            limit,
            &AtomicBool::new(false),
            |batch| events.extend(batch),
        )
        .expect("the System log is readable by every user");
        (outcome, events)
    }

    #[test]
    fn events_come_newest_first_up_to_the_limit() {
        let (outcome, events) = collect("*", 100);
        assert_eq!(outcome.count, events.len());
        assert!(events.len() <= 100);
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].record > pair[1].record)
        );
        assert!(events.iter().all(|event| &*event.channel == "System"));
        assert!(
            events
                .iter()
                .all(|event| event.time > 0 && !event.provider.is_empty())
        );
        let (outcome, events) = collect("*", 1);
        assert_eq!((outcome.count, events.len()), (1, 1));
    }

    #[test]
    fn a_query_narrows_the_events() {
        let (_, events) = collect("*[System[(Level=2)]]", 50);
        assert!(
            events
                .iter()
                .all(|e| e.level == crate::event_log::Level::Error)
        );
    }

    /// Windows and `Filter::admits` must agree on what a filter lets through.
    #[test]
    fn windows_accepts_a_whole_filter_and_agrees_with_it() {
        let (_, all) = collect("*", 2_000);
        let Some(some) = all.iter().find(|event| event.audit.is_none()) else {
            return;
        };
        let filter = Filter {
            levels: vec![Level::Critical, Level::Error, Level::Warning, some.level],
            ids: vec![(some.id, some.id), (1, 5_000)],
            without_ids: vec![7],
            providers: vec![
                some.provider.to_string(),
                "EventLog".into(),
                "a & <b>".into(),
            ],
            without_providers: vec!["it's".into()],
            from: all.last().map(|event| event.time),
            to: Some(some.time),
            ..Filter::default()
        };
        let (_, found) = collect(&xpath(&filter).unwrap(), 2_000);
        let kept: Vec<_> = all
            .into_iter()
            .filter(|event| filter.admits(event) && filter.admits_kind(event))
            .collect();
        assert!(!kept.is_empty());
        // Events of the first millisecond may be older than the ones read.
        assert_eq!(found[..kept.len()], kept);
    }

    #[test]
    fn data_keeps_empty_lines_breaks_lines_and_cuts_length() {
        let line = "a\nb".encode_utf16().collect::<Vec<_>>();
        let empty: [u16; 0] = [];
        let last = "c".encode_utf16().collect::<Vec<_>>();
        let parts = [Part::Text(&line), Part::Text(&empty), Part::Text(&last)];
        assert_eq!(join_data(parts.into_iter()).as_ref(), "a b\n\nc");

        let long_text = "x".repeat(MOST_DATA + 10);
        let long = long_text.encode_utf16().collect::<Vec<_>>();
        let after = "after".encode_utf16().collect::<Vec<_>>();
        let cut = [Part::Text(&long), Part::Text(&after)];
        let out = join_data(cut.into_iter());
        assert_eq!(out.chars().count(), MOST_DATA);
        assert!(out.chars().all(|c| c == 'x'));
    }

    #[test]
    fn empty_values_and_empty_strings_keep_their_lines() {
        let empty: [u16; 0] = [];
        let parts = [
            part(Some(&empty), None, false),
            part(None, None, false),
            part(Some(&empty), None, false),
        ];
        assert_eq!(join_data(parts.into_iter()).as_ref(), "\n\n");
    }

    #[test]
    fn many_numbers_stay_within_the_length() {
        let parts = (0..MOST_DATA + 10).map(|_| part(None, Some(u64::MAX), false));
        let out = join_data(parts);
        assert_eq!(out.len(), MOST_DATA);
        assert!(out.bytes().all(|b| b.is_ascii_digit() || b == b'\n'));
    }

    #[test]
    fn a_cancelled_read_returns_no_events() {
        let mut called = false;
        let outcome = read(
            &Source::Channel("System".into()),
            "*",
            10,
            &AtomicBool::new(true),
            |_| called = true,
        );
        assert!(outcome.is_ok_and(|outcome| outcome.cancelled) && !called);
    }

    #[test]
    fn missing_logs_and_bad_queries_are_told_apart() {
        let read = |source: Source, query| read(&source, query, 1, &AtomicBool::new(false), |_| {});
        let missing = Source::Channel("GoodGood-No-Such-Channel".into());
        assert_eq!(read(missing, "*"), Err(Failure::Missing));
        let file = Source::File("C:\\goodgood-no-such-file.evtx".into());
        assert_eq!(read(file, "*"), Err(Failure::Missing));
        let system = Source::Channel("System".into());
        assert_eq!(read(system, "*[System[("), Err(Failure::Query));
    }

    #[test]
    fn the_oldest_event_is_no_newer_than_the_newest() {
        let newest = collect("*", 1).1.first().map(|event| event.time);
        let oldest = oldest(&Source::Channel("System".into())).unwrap();
        assert!(oldest <= newest);
    }

    /// The time and count of a whole log, to compare with `wevtutil`.
    #[test]
    #[ignore = "measures this machine's logs"]
    fn measure() {
        for name in ["System", "Application"] {
            let start = std::time::Instant::now();
            let mut first = None;
            let mut bytes = 0;
            let mut newest = None;
            let outcome = read(
                &Source::Channel(name.into()),
                "*",
                super::MOST,
                &AtomicBool::new(false),
                |batch| {
                    first.get_or_insert_with(|| start.elapsed());
                    newest = newest.or(batch.first().map(|event| event.record));
                    bytes += batch
                        .iter()
                        .map(|e| e.data.len() + size_of::<Event>())
                        .sum::<usize>();
                },
            );
            println!(
                "{name}: {outcome:?} newest {newest:?} first {first:?} all {:?} {bytes} bytes",
                start.elapsed()
            );
        }
    }
}
