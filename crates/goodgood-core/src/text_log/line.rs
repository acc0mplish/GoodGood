//! Splits one line of a log into its time, severity, component and message.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Servicing,
    SetupApi,
    Plain,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parts<'a> {
    pub time: &'a str,
    pub severity: Option<Severity>,
    pub component: &'a str,
    pub message: &'a str,
}

const SERVICING_TIME_LEN: usize = 19;
const SERVICING_BODY_START: usize = SERVICING_TIME_LEN + 1;
const SERVICING_PREFIX: &str = "Section start ";
const SERVICING_END_PREFIX: &str = "Section end ";

fn trim_end(line: &str) -> &str {
    line.trim_end_matches(['\r', ' ', '\t'])
}

fn looks_like_servicing(line: &str) -> bool {
    let Some(time) = line.get(..SERVICING_TIME_LEN) else {
        return false;
    };
    let bytes = time.as_bytes();
    line.get(SERVICING_TIME_LEN..SERVICING_BODY_START) == Some(",")
        && (0..SERVICING_TIME_LEN).all(|index| match index {
            4 | 7 => bytes.get(index) == Some(&b'-'),
            10 => bytes.get(index) == Some(&b' '),
            13 | 16 => bytes.get(index) == Some(&b':'),
            _ => bytes.get(index).is_some_and(u8::is_ascii_digit),
        })
}

fn parse_servicing(line: &str) -> Parts<'_> {
    let trimmed = trim_end(line);
    if !looks_like_servicing(trimmed) {
        return Parts {
            message: trimmed,
            ..Parts::default()
        };
    }
    let time = trimmed.get(..SERVICING_TIME_LEN).unwrap_or("");
    let mut rest = trimmed
        .get(SERVICING_BODY_START..)
        .unwrap_or("")
        .trim_start_matches([' ', '\t']);
    let mut severity = None;
    if let Some((word, after)) = split_word(rest) {
        severity = severity_from_word(word);
        if severity.is_some() {
            rest = after.trim_start_matches([' ', '\t']);
        }
    }
    let (component, message) = match split_word(rest) {
        Some((word, after)) if severity.is_some() && is_component(word) => {
            (word, after.trim_start_matches([' ', '\t']))
        }
        _ => ("", rest),
    };
    Parts {
        time,
        severity,
        component,
        message,
    }
}

fn split_word(input: &str) -> Option<(&str, &str)> {
    let end = input.find([' ', '\t']).unwrap_or(input.len());
    let word = input.get(..end)?;
    (!word.is_empty()).then(|| (word, input.get(end..).unwrap_or("")))
}

fn severity_from_word(word: &str) -> Option<Severity> {
    match word {
        w if w.eq_ignore_ascii_case("info") => Some(Severity::Info),
        w if w.eq_ignore_ascii_case("warning") => Some(Severity::Warning),
        w if w.eq_ignore_ascii_case("error") => Some(Severity::Error),
        _ => None,
    }
}

fn is_component(word: &str) -> bool {
    (2..=10).contains(&word.len())
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn parse_setupapi(line: &str) -> Parts<'_> {
    let trimmed = trim_end(line);
    let (severity, mut rest) = if let Some(rest) = trimmed.strip_prefix("!!!") {
        (Some(Severity::Error), rest)
    } else if let Some(rest) = trimmed.strip_prefix('!') {
        (Some(Severity::Warning), rest)
    } else {
        (None, trimmed)
    };
    rest = rest.trim_start_matches([' ', '\t']);
    let time = section_time(trimmed).unwrap_or("");
    let (component, message) = match split_word(rest) {
        Some((word, after)) if is_short_lower_colon(word) => {
            let name = word.strip_suffix(':').unwrap_or("");
            (name, after.trim_start_matches([' ', '\t']))
        }
        _ => ("", rest),
    };
    Parts {
        time,
        severity,
        component,
        message,
    }
}

fn section_time(line: &str) -> Option<&str> {
    for prefix in [SERVICING_PREFIX, SERVICING_END_PREFIX] {
        if let Some(start) = line.find(prefix) {
            let after = line.get(start + prefix.len()..)?;
            let date_end = after.find(' ')?;
            let tail = after.get(date_end + 1..)?;
            let time_end = tail.find(' ').unwrap_or(tail.len());
            return after.get(..date_end + 1 + time_end);
        }
    }
    None
}

fn is_short_lower_colon(word: &str) -> bool {
    let Some(name) = word.strip_suffix(':') else {
        return false;
    };
    (2..=5).contains(&name.len()) && name.chars().all(|ch| ch.is_ascii_lowercase())
}

pub fn parse(format: Format, line: &str) -> Parts<'_> {
    match format {
        Format::Servicing => parse_servicing(line),
        Format::SetupApi => parse_setupapi(line),
        Format::Plain => Parts {
            message: trim_end(line),
            ..Parts::default()
        },
    }
}

pub fn detect<'a>(lines: impl IntoIterator<Item = &'a str>) -> Format {
    let mut setup_api = false;
    let non_empty = lines.into_iter().filter(|line| !line.trim().is_empty());
    for line in non_empty.take(50) {
        let trimmed = line.trim();
        if looks_like_servicing(trimmed) {
            return Format::Servicing;
        }
        if trimmed.starts_with(">>>  [") || trimmed.starts_with("[Device Install Log]") {
            setup_api = true;
        }
    }
    if setup_api {
        Format::SetupApi
    } else {
        Format::Plain
    }
}

#[cfg(test)]
mod tests {
    use super::{Format, Severity, detect, parse};

    #[test]
    fn parses_servicing_lines() {
        let cbs = "2026-12-25 08:00:01, Info                  CBS    Loaded Servicing Stack";
        let p = parse(Format::Servicing, cbs);
        assert_eq!(p.time, "2026-12-25 08:00:01");
        assert_eq!(p.severity, Some(Severity::Info));
        assert_eq!(p.component, "CBS");
        assert_eq!(p.message, "Loaded Servicing Stack");
        let p = parse(Format::Servicing, "2026-12-25 08:00:01, Warning DISM x");
        assert_eq!(p.severity, Some(Severity::Warning));
        assert_eq!((p.component, p.message), ("DISM", "x"));
        let p = parse(Format::Servicing, "2026-12-25 08:00:01, Error MOUPG x");
        assert_eq!(p.severity, Some(Severity::Error));
        assert_eq!((p.component, p.message), ("MOUPG", "x"));
        let cont = parse(Format::Servicing, "  more text  ");
        assert_eq!((cont.time, cont.severity, cont.component), ("", None, ""));
        assert_eq!(cont.message, "  more text");
        let p = parse(Format::Servicing, "2026-12-25 08:00:01, Info load");
        assert_eq!(p.severity, Some(Severity::Info));
        assert_eq!((p.component, p.message), ("", "load"));
        let p = parse(Format::Servicing, "2026-12-25 08:00:01, Perf CBS x");
        assert_eq!((p.severity, p.component), (None, ""));
        assert_eq!(p.message, "Perf CBS x");
        let korean = parse(Format::Servicing, "가나다라마바사");
        assert_eq!((korean.time, korean.component), ("", ""));
        assert_eq!(korean.message, "가나다라마바사");
    }

    #[test]
    fn parses_servicing_component_without_message() {
        let p = parse(
            Format::Servicing,
            "2026-12-25 08:00:01, Info                  CBS",
        );
        assert_eq!(p.time, "2026-12-25 08:00:01");
        assert_eq!(p.severity, Some(Severity::Info));
        assert_eq!(p.component, "CBS");
        assert_eq!(p.message, "");
    }

    #[test]
    fn servicing_component_requires_severity() {
        let p = parse(Format::Servicing, "2026-12-25 08:00:01, CBS DISM x");
        assert_eq!(p.severity, None);
        assert_eq!(p.component, "");
        assert_eq!(p.message, "CBS DISM x");
    }

    #[test]
    fn parses_setupapi_markers() {
        let bang = parse(Format::SetupApi, "!!!  Something failed");
        assert_eq!(bang.severity, Some(Severity::Error));
        assert_eq!(bang.message, "Something failed");
        let warn = parse(Format::SetupApi, "!  warning text\r ");
        assert_eq!(warn.severity, Some(Severity::Warning));
        assert_eq!(warn.message, "warning text");
        let line = ">>>  Section start 2026/12/25 08:00:00.123";
        let p = parse(Format::SetupApi, line);
        assert_eq!(p.time, "2026/12/25 08:00:00.123");
        assert_eq!(p.message, line);
        let dvi = parse(Format::SetupApi, "!!!  dvi: Device install failed");
        assert_eq!(dvi.component, "dvi");
        assert_eq!(dvi.message, "Device install failed");
        let line = "<<<  Section end 2026/12/25 08:00:01.000";
        let p = parse(Format::SetupApi, line);
        assert_eq!(p.time, "2026/12/25 08:00:01.000");
        assert_eq!(p.message, line);
    }

    #[test]
    fn plain_and_detect() {
        let line = "2026-12-25 08:00:01, error: something failed";
        let parsed = parse(Format::Plain, line);
        assert_eq!(parsed.severity, None);
        assert_eq!(parsed.message, line);
        let servicing = "2026-12-25 08:00:01, Info  CBS  x";
        assert_eq!(detect([servicing]), Format::Servicing);
        assert_eq!(detect(["[Device Install Log]", "text"]), Format::SetupApi);
        assert_eq!(detect([">>>  [Device Install Log]"]), Format::SetupApi);
        assert_eq!(detect(["plain line", "error"]), Format::Plain);
        let empty: [&str; 0] = [];
        assert_eq!(detect(empty), Format::Plain);
    }
}
