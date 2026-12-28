//! Text and the conventions every format shares.

use std::fmt;

/// One run of text. A newline in `text` is a line break.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
}

impl Span {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
        }
    }

    pub fn bold(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: true,
        }
    }
}

/// Inline text: spans in reading order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text(pub Vec<Span>);

impl Text {
    pub fn plain(text: impl Into<String>) -> Self {
        Self(vec![Span::new(text)])
    }

    pub fn push(&mut self, span: Span) {
        self.0.push(span);
    }

    /// Whether nothing is left once blank lines are dropped.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|span| span.text.trim().is_empty())
    }

    /// The text with its line breaks kept, for a cell.
    pub fn flat(&self) -> String {
        let mut out = String::new();
        for span in &self.0 {
            out.push_str(&span.text);
        }
        out
    }

    /// The runs of each line, split at the line breaks.
    pub fn lines(&self) -> Vec<Line<'_>> {
        let mut lines: Vec<Line<'_>> = vec![Line::default()];
        for span in &self.0 {
            for (index, part) in span.text.split('\n').enumerate() {
                if index > 0 {
                    lines.push(Line::default());
                }
                if !part.is_empty() {
                    lines
                        .last_mut()
                        .expect("never empty")
                        .0
                        .push((part, span.bold));
                }
            }
        }
        lines
    }

    /// The number of lines when nothing is wrapped.
    pub fn line_count(&self) -> usize {
        self.flat().split('\n').count()
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::plain(text)
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::plain(text)
    }
}

impl From<&String> for Text {
    fn from(text: &String) -> Self {
        Self::plain(text.clone())
    }
}

impl From<Vec<Span>> for Text {
    fn from(spans: Vec<Span>) -> Self {
        Self(spans)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.flat())
    }
}

/// One line of text: `(text, bold)` runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line<'a>(pub Vec<(&'a str, bool)>);

/// A calendar moment in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instant {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Reads `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS[Z]`, nothing more.
///
/// Dates must exist in the calendar and be years a spreadsheet can hold
/// (1900 through 9999).
pub fn instant(text: &str) -> Option<Instant> {
    let bytes = text.as_bytes();
    if !matches!(bytes.len(), 10 | 19 | 20) {
        return None;
    }
    let number = |from: usize, to: usize| -> Option<u32> {
        let digits = bytes.get(from..to)?;
        if digits.iter().all(u8::is_ascii_digit) {
            Some(
                digits
                    .iter()
                    .fold(0, |value, digit| value * 10 + u32::from(digit - b'0')),
            )
        } else {
            None
        }
    };
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = i32::try_from(number(0, 4)?).ok()?;
    if !(1900..=9999).contains(&year) {
        return None;
    }
    let month = u8::try_from(number(5, 7)?).ok()?;
    let day = u8::try_from(number(8, 10)?).ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days {
        return None;
    }
    let mut at = Instant {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
    };
    if bytes.len() >= 19 {
        if bytes[10] != b'T' || bytes[13] != b':' || bytes[16] != b':' {
            return None;
        }
        at.hour = u8::try_from(number(11, 13)?).ok()?;
        at.minute = u8::try_from(number(14, 16)?).ok()?;
        at.second = u8::try_from(number(17, 19)?).ok()?;
        if at.hour > 23 || at.minute > 59 || at.second > 59 {
            return None;
        }
        if bytes.len() == 20 && bytes[19] != b'Z' {
            return None;
        }
    }
    Some(at)
}

/// Escapes XML text and drops the characters XML 1.0 cannot hold.
pub fn xml(text: &str, out: &mut String) {
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{9}' | '\u{A}' | '\u{D}' => out.push(character),
            _ if character < '\u{20}' || character == '\u{FFFE}' || character == '\u{FFFF}' => {}
            _ => out.push(character),
        }
    }
}

/// The width of text in columns of a monospaced terminal: one for a narrow
/// character, two for a Hangul syllable, a CJK ideograph or a full-width form.
pub fn columns(text: &str) -> usize {
    text.chars()
        .map(|character| {
            let code = character as u32;
            if (0x1100..=0x115F).contains(&code)
                || (0x2E80..=0xA4CF).contains(&code)
                || (0xAC00..=0xD7A3).contains(&code)
                || (0xF900..=0xFAFF).contains(&code)
                || (0xFE30..=0xFE6F).contains(&code)
                || (0xFF00..=0xFF60).contains(&code)
                || (0xFFE0..=0xFFE6).contains(&code)
                || (0x20000..=0x3FFFD).contains(&code)
            {
                2
            } else {
                1
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::{Span, Text, columns, instant, xml};

    fn lines_of(text: &Text) -> Vec<String> {
        text.lines()
            .iter()
            .map(|line| line.0.iter().map(|(part, _)| *part).collect())
            .collect()
    }

    #[test]
    fn a_break_splits_the_runs_of_every_line() {
        let mut text = Text::plain("first\nsec");
        text.push(Span::bold("ond\n\n"));
        text.push(Span::new("last"));
        assert_eq!(lines_of(&text), ["first", "second", "", "last"]);
        assert_eq!(text.lines()[1].0, vec![("sec", false), ("ond", true)]);
        assert_eq!(text.flat(), "first\nsecond\n\nlast");
    }

    #[test]
    fn a_moment_reads_only_the_strict_forms() {
        let full = instant("2026-12-28T09:30:07Z").unwrap();
        assert_eq!((full.year, full.month, full.day), (2026, 12, 28));
        assert_eq!((full.hour, full.minute, full.second), (9, 30, 7));
        let no_zone = instant("2026-12-28T09:30:07").unwrap();
        assert_eq!((no_zone.hour, no_zone.minute, no_zone.second), (9, 30, 7));
        let day = instant("2026-12-28").unwrap();
        assert_eq!((day.hour, day.minute, day.second), (0, 0, 0));
        for text in [
            "1900-01-01",
            "2000-02-29",
            "9999-12-31T23:59:59Z",
            "2024-02-29",
        ] {
            assert!(instant(text).is_some(), "{text}");
        }
    }

    #[test]
    fn a_moment_rejects_what_it_cannot_read() {
        for text in [
            "",
            "2026-1-1",
            "20261301",
            "2026-13-01",
            "2026-12-28T25:00",
            "abcd-ef-gh",
            "2026-12-28 ",
            "2026-12-28x",
            "2026-12-28 09:30:07",
            "2026-12-28T09:30:07Zx",
            "2026-12-28T09:30:07+09:00",
            "2026-12-28T09:30:07z",
            "2026-12-28T24:00:00",
            "2026-12-28T09:60:00",
            "2026-12-28T09:30:60",
            "2026-02-29",
            "2026-02-31",
            "2026-04-31",
            "1900-02-29",
            "1899-12-31",
            "10000-01-01",
        ] {
            assert!(instant(text).is_none(), "{text}");
        }
    }

    #[test]
    fn markup_characters_are_escaped_and_dropped_controls_are_gone() {
        let mut out = String::new();
        xml("a<b & \"c\" '\u{1}\t>", &mut out);
        assert_eq!(out, "a&lt;b &amp; &quot;c&quot; &apos;\t&gt;");
    }

    #[test]
    fn a_syllable_is_two_columns_wide() {
        assert_eq!(columns("가a1"), 4);
    }
}
