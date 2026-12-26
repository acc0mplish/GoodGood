//! Parsing for the log filter dialog and the search help list.
use goodgood_core::event_log::list;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum IdError {
    Number,
    Range,
    Many,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum DateError {
    Format,
    Missing,
    Reversed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum HelpChoice {
    Key(&'static str),
    Value(&'static str, String),
}
pub(in crate::frontend) type IdFilter = (Vec<(u16, u16)>, Vec<u16>);

/// Parses the ID field: comma separated IDs and ranges, `-` excludes.
pub(in crate::frontend) fn parse_ids(text: &str) -> Result<IdFilter, IdError> {
    let (mut ids, mut without) = (Vec::new(), Vec::new());
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (exclude, body) = match part.strip_prefix('-') {
            Some(rest) => (true, rest.trim()),
            None => (false, part),
        };
        if body.is_empty() {
            return Err(IdError::Number);
        }
        let (start, end) = match body.split_once('-') {
            Some((low, high)) => {
                if high.contains('-') {
                    return Err(IdError::Number);
                }
                let (low, high) = (id_number(low.trim())?, id_number(high.trim())?);
                if low > high {
                    return Err(IdError::Range);
                }
                (low, high)
            }
            None => {
                let id = id_number(body)?;
                (id, id)
            }
        };
        if exclude {
            const LIMIT: usize = 100;
            let span = usize::from(end - start) + 1;
            if span > LIMIT {
                return Err(IdError::Many);
            }
            let fresh: Vec<u16> = (start..=end).filter(|id| !without.contains(id)).collect();
            if without.len() + fresh.len() > LIMIT {
                return Err(IdError::Many);
            }
            without.extend(fresh);
        } else if !ids.contains(&(start, end)) {
            if ids.len() >= 50 {
                return Err(IdError::Many);
            }
            ids.push((start, end));
        }
    }
    Ok((ids, without))
}

fn id_number(text: &str) -> Result<u16, IdError> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IdError::Number);
    }
    text.parse::<u32>()
        .ok()
        .and_then(|v| u16::try_from(v).ok())
        .ok_or(IdError::Number)
}

pub(in crate::frontend) fn format_ids(ids: &[(u16, u16)], without: &[u16]) -> String {
    let mut parts: Vec<String> = ids
        .iter()
        .map(|&(a, b)| {
            if a == b {
                a.to_string()
            } else {
                format!("{a}-{b}")
            }
        })
        .collect();
    parts.extend(without.iter().map(|id| format!("-{id}")));
    parts.join(", ")
}

fn digits(text: &str, width: usize) -> Option<u32> {
    if text.len() == width && text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

fn local_offset(seconds: i64) -> i32 {
    time::OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .and_then(|value| time::UtcOffset::local_offset_at(value).ok())
        .map_or(0, |offset| offset.whole_seconds())
}

fn resolve_local(naive: i64) -> i64 {
    let mut offsets = vec![
        local_offset(naive - 86_400),
        local_offset(naive),
        local_offset(naive + 86_400),
    ];
    offsets.sort_unstable();
    offsets.dedup();
    let (mut exact, mut after): (Option<i64>, Option<(i64, i64)>) = (None, None);
    for offset in offsets {
        let utc = naive - i64::from(offset);
        let actual = local_offset(utc);
        let local = utc + i64::from(actual);
        if local == naive && actual == offset {
            exact = Some(exact.map_or(utc, |kept| kept.min(utc)));
        } else if local > naive && after.is_none_or(|(at, _)| local < at) {
            after = Some((local, utc));
        }
    }
    exact.or_else(|| after.map(|(_, utc)| utc)).unwrap_or(naive)
}

/// Reads a local `YYYY-MM-DD HH:MM`; times missing to DST move forward.
pub(in crate::frontend) fn parse_date(text: &str) -> Result<i64, DateError> {
    let (date, clock) = text.trim().split_once(' ').ok_or(DateError::Format)?;
    let (year, rest) = date.split_once('-').ok_or(DateError::Format)?;
    let (month, day) = rest.split_once('-').ok_or(DateError::Format)?;
    let (hour, minute) = clock.split_once(':').ok_or(DateError::Format)?;
    let year = digits(year, 4).ok_or(DateError::Format)?;
    let month = digits(month, 2).ok_or(DateError::Format)?;
    let day = digits(day, 2).ok_or(DateError::Format)?;
    let hour = digits(hour, 2).ok_or(DateError::Format)?;
    let minute = digits(minute, 2).ok_or(DateError::Format)?;
    let month = u8::try_from(month)
        .ok()
        .and_then(|v| time::Month::try_from(v).ok())
        .ok_or(DateError::Missing)?;
    let day = u8::try_from(day).map_err(|_| DateError::Missing)?;
    let date =
        time::Date::from_calendar_date(year as i32, month, day).map_err(|_| DateError::Missing)?;
    let hour = u8::try_from(hour).map_err(|_| DateError::Missing)?;
    let minute = u8::try_from(minute).map_err(|_| DateError::Missing)?;
    let clock = time::Time::from_hms(hour, minute, 0).map_err(|_| DateError::Missing)?;
    let naive = time::PrimitiveDateTime::new(date, clock)
        .assume_utc()
        .unix_timestamp();
    Ok(resolve_local(naive) * 1000)
}

pub(in crate::frontend) fn format_local(ms: i64) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)) else {
        return String::new();
    };
    let offset = time::UtcOffset::local_offset_at(value).unwrap_or(time::UtcOffset::UTC);
    let local = value.to_offset(offset);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute()
    )
}

pub(in crate::frontend) fn validate_period(from: i64, to: i64) -> Result<(), DateError> {
    if from > to {
        Err(DateError::Reversed)
    } else {
        Ok(())
    }
}

const FREQUENT: [&str; 2] = ["Setup", "ForwardedEvents"];

/// Frequent logs that this computer has, beyond the three always listed.
pub(in crate::frontend) fn frequent_channels(available: &[String]) -> Vec<&'static str> {
    FREQUENT
        .into_iter()
        .filter(|name| available.iter().any(|c| c.eq_ignore_ascii_case(name)))
        .collect()
}

const LEVELS: [&str; 7] = [
    "critical",
    "error",
    "warning",
    "information",
    "verbose",
    "failure",
    "success",
];

pub(in crate::frontend) fn help_key_description(key: &str) -> Option<&'static str> {
    Some(match key {
        "id" => "logs.help.id",
        "source" => "logs.help.source",
        "level" => "logs.help.level",
        "channel" => "logs.help.channel",
        _ => return None,
    })
}

fn token_start(query: &str) -> usize {
    query
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(at, ch)| at + ch.len_utf8())
}

pub(in crate::frontend) fn help_choices(query: &str, channels: &[String]) -> Vec<HelpChoice> {
    let token = &query[token_start(query)..];
    let body = token
        .strip_prefix('-')
        .or_else(|| token.strip_prefix('!'))
        .unwrap_or(token);
    let mut out = Vec::new();
    if let Some((key, value)) = body.split_once(':') {
        let (key, value) = (key.to_ascii_lowercase(), value.to_lowercase());
        if !list::KEYS.contains(&key.as_str()) {
            return out;
        }
        let values: Vec<&str> = match key.as_str() {
            "level" => LEVELS.to_vec(),
            "channel" => channels.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        };
        for name in values {
            if name.to_lowercase().starts_with(&value) {
                let key = if key == "level" { "level" } else { "channel" };
                out.push(HelpChoice::Value(key, name.to_owned()));
            }
        }
        return out;
    }
    let prefix = body.to_lowercase();
    for &key in &list::KEYS {
        if help_key_description(key).is_some() && key.starts_with(&prefix) {
            out.push(HelpChoice::Key(key));
        }
    }
    out
}

pub(in crate::frontend) fn insert_help(query: &str, choice: &HelpChoice) -> String {
    let start = token_start(query);
    let token = &query[start..];
    let sign = match token.chars().next() {
        Some(ch) if ch == '-' || ch == '!' => &token[..ch.len_utf8()],
        _ => "",
    };
    let text = match choice {
        HelpChoice::Key(key) => format!("{sign}{key}:"),
        HelpChoice::Value(key, value) => format!("{sign}{key}:{value} "),
    };
    format!("{}{}", &query[..start], text)
}

pub(in crate::frontend) fn help_visible(
    page: &str,
    flags: (bool, bool, bool, bool),
    choices: usize,
) -> bool {
    page == "logs" && !flags.0 && !flags.1 && flags.2 && !flags.3 && choices > 0
}

#[cfg(test)]
mod tests {
    use super::super::model;
    use super::{
        DateError, HelpChoice, IdError, format_ids, format_local, help_choices, help_visible,
        insert_help, parse_date, parse_ids, validate_period,
    };
    use goodgood_core::event_log::list;
    #[test]
    fn ids_parse_and_report_bad_values() {
        assert_eq!(parse_ids("4625"), Ok((vec![(4625, 4625)], vec![])));
        assert_eq!(
            parse_ids("4625, 4740"),
            Ok((vec![(4625, 4625), (4740, 4740)], vec![]))
        );
        assert_eq!(parse_ids("7000-7046"), Ok((vec![(7000, 7046)], vec![])));
        assert_eq!(parse_ids("-7036, 10"), Ok((vec![(10, 10)], vec![7036])));
        assert_eq!(parse_ids(" "), Ok((vec![], vec![])));
        assert_eq!(parse_ids("65536"), Err(IdError::Number));
        assert_eq!(parse_ids("7046-7000"), Err(IdError::Range));
        assert_eq!(parse_ids("abc"), Err(IdError::Number));
        assert_eq!(format_ids(&[(7, 9), (10, 10)], &[7036]), "7-9, 10, -7036");
    }
    #[test]
    fn id_lists_are_capped_before_ranges_expand() {
        assert_eq!(parse_ids("-1-101"), Err(IdError::Many));
        assert_eq!(parse_ids("-1-65535"), Err(IdError::Many));
        let ids = |range: std::ops::RangeInclusive<u16>, sign: &str| {
            range
                .map(|id| format!("{sign}{id}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let excluded = ids(1..=100, "-");
        assert!(parse_ids(&excluded).is_ok());
        assert_eq!(parse_ids(&format!("{excluded},-101")), Err(IdError::Many));
        let included = ids(1..=50, "");
        assert!(parse_ids(&included).is_ok());
        assert_eq!(parse_ids(&format!("{included},51")), Err(IdError::Many));
    }
    #[test]
    fn help_panel_shows_only_on_the_logs_event_view_and_moves_selection() {
        let shown = |page, text, filter, focused, closed, n| {
            help_visible(page, (text, filter, focused, closed), n)
        };
        assert!(shown("logs", false, false, true, false, 2));
        for (page, text, filter, focused, closed, n) in [
            ("processes", false, false, true, false, 2),
            ("logs", true, false, true, false, 2),
            ("logs", false, true, true, false, 2),
            ("logs", false, false, false, false, 2),
            ("logs", false, false, true, true, 2),
            ("logs", false, false, true, false, 0),
        ] {
            assert!(!shown(page, text, filter, focused, closed, n));
        }
        assert_eq!(model::step(3, None, 1), Some(0));
        assert_eq!(model::step(3, None, -1), Some(2));
        assert_eq!(model::step(3, Some(1), 1), Some(2));
        assert_eq!(model::step(0, None, 1), None);
    }
    #[test]
    fn dates_parse_round_trip_or_fail() {
        let ms = parse_date("2026-12-26 09:00").expect("datetime");
        assert_eq!(format_local(ms), "2026-12-26 09:00");
        assert_eq!(parse_date("2026-02-30 09:00"), Err(DateError::Missing));
        assert_eq!(parse_date("2026-12-26 25:00"), Err(DateError::Missing));
        assert_eq!(parse_date("2026-12-26"), Err(DateError::Format));
        let later = parse_date("2026-12-26 10:00").expect("datetime");
        assert_eq!(validate_period(ms, later), Ok(()));
        assert_eq!(validate_period(later, ms), Err(DateError::Reversed));
    }
    #[test]
    fn search_help_lists_only_known_keys_and_filters_them() {
        let keys: Vec<&str> = help_choices("", &[])
            .iter()
            .filter_map(|c| match c {
                HelpChoice::Key(k) => Some(*k),
                _ => None,
            })
            .collect();
        assert_eq!(keys, list::KEYS);
        assert_eq!(help_choices("lev", &[]), [HelpChoice::Key("level")]);
        assert_eq!(help_choices("id", &[]), [HelpChoice::Key("id")]);
        assert!(help_choices("xyz", &[]).is_empty());
        assert!(help_choices("id:", &[]).is_empty());
        assert_eq!(help_choices("level:", &[]).len(), 7);
        assert!(help_choices("level:", &[]).contains(&HelpChoice::Value("level", "error".into())));
        assert_eq!(
            help_choices("level:er", &[]),
            [HelpChoice::Value("level", "error".into())]
        );
        let channels = vec!["System".to_owned(), "Application".to_owned()];
        assert_eq!(
            help_choices("channel:sy", &channels),
            [HelpChoice::Value("channel", "System".into())]
        );
    }
    #[test]
    fn choosing_help_replaces_the_word() {
        assert_eq!(insert_help("", &HelpChoice::Key("id")), "id:");
        assert_eq!(insert_help("lev", &HelpChoice::Key("level")), "level:");
        assert_eq!(
            insert_help("disk level:", &HelpChoice::Value("level", "error".into())),
            "disk level:error "
        );
        assert_eq!(insert_help("-le", &HelpChoice::Key("level")), "-level:");
    }
}
