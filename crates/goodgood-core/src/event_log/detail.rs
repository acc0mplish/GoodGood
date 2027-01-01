//! One event in full: its message, values and XML.

use super::reader::{Handle, code, failure, next, open};
use super::{Event, Failure, Source, xml};
use crate::util::{from_wide, wide};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use windows::Win32::Foundation::{
    ERROR_EVT_MAX_INSERTS_REACHED, ERROR_EVT_UNRESOLVED_PARAMETER_INSERT,
    ERROR_EVT_UNRESOLVED_VALUE_INSERT, ERROR_INSUFFICIENT_BUFFER,
};
use windows::Win32::System::EventLog::*;
use windows::core::PCWSTR;

/// UTF-16 units of a message or XML that are kept.
const MOST_TEXT: usize = 64 * 1024;

/// Which event of a source is meant.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub source: Source,
    pub record: u64,
    pub provider: Arc<str>,
}

impl Key {
    pub fn of(source: &Source, event: &Event) -> Self {
        Self {
            // A list may join several logs; the event says which one it is from.
            source: match (event.file.as_ref(), source) {
                (Some(file), _) => Source::File((**file).clone()),
                (None, Source::File(path)) => Source::File(path.clone()),
                (None, Source::Channel(_)) => Source::Channel(event.channel.to_string()),
            },
            record: event.record,
            provider: event.provider.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// The message was left out on request; `message` is `None` for that
    /// reason, not because this computer lacks the provider's texts.
    pub skipped: bool,
    /// `None` when skipped or this computer lacks the provider's texts.
    pub message: Option<String>,
    pub xml: String,
    /// Names and values as the event carries them.
    pub fields: Vec<(String, String)>,
    pub computer: String,
}

fn visible_char(c: char) -> Option<char> {
    match c {
        '\n' | '\t' => None,
        '\u{0}'..='\u{1f}' => Some(char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}')),
        '\u{7f}'..='\u{9f}' => Some('\u{fffd}'),
        '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}'
        | '\u{feff}'
        | '\u{61c}' => Some('\u{fffd}'),
        _ => None,
    }
}

/// Control and direction-changing characters as visible marks, so that a
/// text cannot disguise itself; line breaks and tabs stay.
pub fn visible(text: &str) -> Cow<'_, str> {
    if text.chars().all(|c| visible_char(c).is_none()) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.chars().map(|c| visible_char(c).unwrap_or(c)).collect())
}

/// Drops the direction marks Windows puts around dates in message text, so
/// dates stay readable; marks elsewhere are left for `visible`.
fn without_date_marks(text: &str) -> Cow<'_, str> {
    if !text.contains(['\u{200e}', '\u{200f}']) {
        return Cow::Borrowed(text);
    }
    let chars: Vec<char> = text.chars().collect();
    let is_mark = |c: char| matches!(c, '\u{200e}' | '\u{200f}');
    let mut out = String::with_capacity(text.len());
    for (at, &c) in chars.iter().enumerate() {
        if is_mark(c) {
            let before = chars[..at].iter().rev().copied().find(|&c| !is_mark(c));
            let after = chars[at + 1..].iter().copied().find(|&c| !is_mark(c));
            let joins = match after {
                Some(n) if n.is_ascii_digit() => !before.is_some_and(char::is_alphabetic),
                Some('-' | '/' | '.' | ':') => before.is_some_and(|c| c.is_ascii_digit()),
                _ => false,
            };
            if joins {
                continue;
            }
        }
        out.push(c);
    }
    Cow::Owned(out)
}

fn tidy(units: &[u16]) -> String {
    let text = from_wide(&units[..units.len().min(MOST_TEXT)]).replace("\r\n", "\n");
    visible(&without_date_marks(text.trim_end())).into_owned()
}

/// Reads single events, keeping the providers' texts open between them.
#[derive(Default)]
pub struct Details {
    /// `None` for a provider without texts here, so it is asked only once.
    publishers: HashMap<(Option<Source>, Arc<str>), Option<Handle>>,
}

impl Details {
    /// The event in full; `Failure::Missing` when it has been overwritten.
    /// `skip` leaves out the message.
    pub fn read(&mut self, key: &Key, skip: bool) -> Result<Detail, Failure> {
        let event = find(key)?;
        let xml = render_xml(&event)?;
        Ok(Detail {
            skipped: skip,
            message: if skip {
                None
            } else {
                self.message(key, &event)
            },
            fields: xml::fields(&xml)
                .into_iter()
                .map(|(name, value)| (visible(&name).into_owned(), visible(&value).into_owned()))
                .collect(),
            computer: visible(&xml::computer(&xml).unwrap_or_default()).into_owned(),
            xml: visible(&xml).into_owned(),
        })
    }

    /// Only the message.
    pub fn text(&mut self, key: &Key) -> Result<Option<String>, Failure> {
        let event = find(key)?;
        Ok(self.message(key, &event))
    }

    fn message(&mut self, key: &Key, event: &Handle) -> Option<String> {
        let file = matches!(key.source, Source::File(_)).then(|| key.source.clone());
        let publisher = self
            .publishers
            .entry((file, key.provider.clone()))
            .or_insert_with(|| publisher(key))
            .as_ref()?;
        let flags = EvtFormatMessageEvent.0;
        let mut used = 0u32;
        let mut buffer = vec![0u16; 1024];
        for _ in 0..2 {
            // The buffer is writable and its length goes with it.
            let result = unsafe {
                EvtFormatMessage(
                    Some(publisher.0),
                    Some(event.0),
                    0,
                    None,
                    flags,
                    Some(&mut buffer),
                    &mut used,
                )
            };
            match result {
                Ok(()) => {}
                Err(error) if code(&error) == ERROR_INSUFFICIENT_BUFFER.0 => {
                    buffer.resize((used as usize).max(buffer.len() + 1), 0);
                    continue;
                }
                // The text is there; only an insert in it stayed as written.
                Err(error)
                    if [
                        ERROR_EVT_UNRESOLVED_VALUE_INSERT.0,
                        ERROR_EVT_UNRESOLVED_PARAMETER_INSERT.0,
                        ERROR_EVT_MAX_INSERTS_REACHED.0,
                    ]
                    .contains(&code(&error)) => {}
                Err(_) => return None,
            }
            let text = tidy(&buffer);
            return (!text.is_empty()).then_some(text);
        }
        None
    }
}

/// The log file whose provider metadata `EvtOpenPublisherMetadata` may use.
///
/// A saved `.evtx` names its own message resource file, and Windows loads and
/// can run that resource when it reads the provider from the file. Imported
/// files therefore use only the providers registered on this computer, like
/// live channels do: no log path is passed.
fn metadata_log_file(_key: &Key) -> Option<&'static std::path::Path> {
    None
}

fn publisher(key: &Key) -> Option<Handle> {
    let name = wide(&key.provider);
    let file = metadata_log_file(key);
    let file = file.map(|path| wide(&path.to_string_lossy()));
    // The strings are NUL-terminated and outlive the call; a null path means
    // the providers registered on this computer.
    unsafe {
        EvtOpenPublisherMetadata(
            None,
            PCWSTR(name.as_ptr()),
            file.as_deref()
                .map_or(PCWSTR::null(), |file| PCWSTR(file.as_ptr())),
            0,
            0,
        )
    }
    .ok()
    .map(Handle)
}

fn render_xml(event: &Handle) -> Result<String, Failure> {
    let mut used = 0u32;
    let mut count = 0u32;
    let mut buffer = vec![0u16; 2048];
    for _ in 0..2 {
        // The size is given in bytes, twice the units of the buffer.
        let result = unsafe {
            EvtRender(
                None,
                event.0,
                EvtRenderEventXml.0,
                (buffer.len() * 2) as u32,
                Some(buffer.as_mut_ptr().cast()),
                &mut used,
                &mut count,
            )
        };
        match result {
            Ok(()) => return Ok(from_wide(&buffer[..buffer.len().min(MOST_TEXT)])),
            Err(error) if code(&error) == ERROR_INSUFFICIENT_BUFFER.0 => {
                buffer.resize((used as usize).div_ceil(2) + 1, 0);
            }
            Err(error) => return Err(failure(&error)),
        }
    }
    Err(Failure::Other(ERROR_INSUFFICIENT_BUFFER.0))
}

/// The one event `key` names. A bookmark reaches it without scanning the log.
fn find(key: &Key) -> Result<Handle, Failure> {
    if let Source::Channel(channel) = &key.source
        && !channel.contains(['\'', '<', '&'])
        && let Some(event) = seek(key, channel)
    {
        let xml = render_xml(&event)?;
        if record_id(&xml) == Some(key.record) {
            return Ok(event);
        }
    }
    let query = format!("*[System[(EventRecordID={})]]", key.record);
    let results = open(&key.source, &query, false)?;
    let mut found = next(&results, &mut 1).map_err(Failure::Other)?;
    let event = found.pop().ok_or(Failure::Missing)?;
    checked(key, event)
}

/// Confirms the found event is the record the key names.
fn checked(key: &Key, event: Handle) -> Result<Handle, Failure> {
    let xml = render_xml(&event)?;
    if record_id(&xml) != Some(key.record) {
        return Err(Failure::Missing);
    }
    Ok(event)
}

fn record_id(xml: &str) -> Option<u64> {
    let rest = xml.split_once("<EventRecordID>")?.1;
    let (value, _) = rest.split_once("</EventRecordID>")?;
    value.trim().parse().ok()
}

fn seek(key: &Key, channel: &str) -> Option<Handle> {
    let results = open(&key.source, "*", true).ok()?;
    let bookmark = wide(&format!(
        "<BookmarkList><Bookmark Channel='{channel}' RecordId='{}' IsCurrent='true'/></BookmarkList>",
        key.record
    ));
    // The bookmark text is NUL-terminated; both handles stay open for the seek.
    let bookmark = Handle(unsafe { EvtCreateBookmark(PCWSTR(bookmark.as_ptr())) }.ok()?);
    unsafe {
        EvtSeek(
            results.0,
            0,
            Some(bookmark.0),
            None,
            EvtSeekRelativeToBookmark.0 | EvtSeekStrict.0,
        )
    }
    .ok()?;
    next(&results, &mut 1).ok()?.pop()
}

#[cfg(test)]
mod tests {
    use super::{Details, Key, visible};
    use crate::event_log::reader::read;
    use crate::event_log::{Event, Failure, Source};
    use std::borrow::Cow;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn key_of_uses_the_events_own_file() {
        let first = std::path::PathBuf::from("first.evtx");
        let second = std::path::PathBuf::from("second.evtx");
        let event = Event {
            file: Some(std::sync::Arc::new(second.clone())),
            ..crate::event_log::known::sample("System", "Disk", 1, "")
        };
        assert_eq!(
            Key::of(&Source::File(first.clone()), &event).source,
            Source::File(second)
        );
        let channel = Event {
            file: None,
            ..crate::event_log::known::sample("System", "Disk", 2, "")
        };
        assert_eq!(
            Key::of(&Source::File(first), &channel).source,
            Source::File(std::path::PathBuf::from("first.evtx"))
        );
        assert_eq!(
            Key::of(&Source::Channel("Ignored".into()), &channel).source,
            Source::Channel("System".into())
        );
    }

    fn events(channel: &str, limit: usize) -> (Source, Vec<Event>) {
        let source = Source::Channel(channel.into());
        let mut events = Vec::new();
        read(&source, "*", limit, &AtomicBool::new(false), |batch| {
            events.extend(batch);
        })
        .unwrap();
        (source, events)
    }

    #[test]
    fn a_listed_event_is_found_again_by_its_record() {
        let (source, events) = events("System", 20);
        let mut details = Details::default();
        for event in &events {
            let detail = details.read(&Key::of(&source, event), false).unwrap();
            assert!(
                detail
                    .xml
                    .contains(&format!("<EventRecordID>{}</EventRecordID>", event.record))
            );
            assert!(!detail.computer.is_empty());
        }
    }

    #[test]
    fn an_overwritten_event_is_missing() {
        let key = Key {
            source: Source::Channel("System".into()),
            record: u64::MAX >> 1,
            provider: "x".into(),
        };
        assert_eq!(Details::default().read(&key, false), Err(Failure::Missing));
    }

    #[test]
    fn imported_logs_use_only_local_provider_metadata() {
        let file = Key {
            source: Source::File("saved.evtx".into()),
            record: 1,
            provider: "Provider".into(),
        };
        assert_eq!(super::metadata_log_file(&file), None);
        let channel = Key {
            source: Source::Channel("System".into()),
            record: 1,
            provider: "Provider".into(),
        };
        assert_eq!(super::metadata_log_file(&channel), None);
    }

    #[test]
    fn hidden_characters_become_visible() {
        let hidden = visible("a\u{202e}b\u{7}\n\tc");
        assert!(matches!(hidden, Cow::Owned(_)) && hidden.as_ref() == "a\u{fffd}b\u{2407}\n\tc");
        assert!(matches!(visible("plain 한글\n\ttext"), Cow::Borrowed(_)));
    }

    fn tidy_text(text: &str) -> String {
        super::tidy(&text.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn date_marks_in_a_message_are_dropped() {
        let date = "\u{200e}2026\u{200e}-\u{200e}12\u{200e}-\u{200e}27T01:30:40.603959000Z";
        assert_eq!(tidy_text(date), "2026-12-27T01:30:40.603959000Z");
        assert_eq!(
            tidy_text(&format!("1 - {date} 로그가 기록되었습니다.")),
            "1 - 2026-12-27T01:30:40.603959000Z 로그가 기록되었습니다."
        );
    }

    #[test]
    fn other_marks_are_still_visible() {
        assert_eq!(
            tidy_text("report\u{200e}.exe a\u{202e}b"),
            "report\u{fffd}.exe a\u{fffd}b"
        );
        assert!(matches!(
            super::without_date_marks("plain"),
            Cow::Borrowed("plain")
        ));
    }

    #[test]
    #[ignore = "measures this machine's logs"]
    fn measure() {
        for name in ["System", "Application"] {
            let (source, events) = events(name, super::super::reader::MOST);
            let mut details = Details::default();
            for (at, from) in [("newest", 0), ("again", 0), ("oldest", events.len() - 40)] {
                let start = std::time::Instant::now();
                let made = events[from..from + 40]
                    .iter()
                    .filter(|e| matches!(details.text(&Key::of(&source, e)), Ok(Some(_))))
                    .count();
                println!("{name} {at}: {made}/40 messages in {:?}", start.elapsed());
            }
        }
    }
}
