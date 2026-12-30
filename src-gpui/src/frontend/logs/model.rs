//! What the logs page shows, worked out from the events it holds.
#![allow(dead_code)] // The logs page uses these as it is built.
use goodgood_core::event_log::detail::Key;
use goodgood_core::event_log::list::{self, Bin, Group, Tally};
use goodgood_core::event_log::related::{self, Related};
use goodgood_core::event_log::{Audit, Event, Filter, Level};
use goodgood_core::query;
use std::collections::HashSet;
use std::path::Path;
const DAY_MS: i64 = 86_400_000;
const BARS: usize = 48;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum View {
    Key,
    Groups,
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum Period {
    Day,
    Week,
    Month,
    All,
    /// Unix milliseconds, both ends included.
    Custom(i64, i64),
}
impl Period {
    /// Counts back from `anchor`: now for this PC, the newest event for a file.
    pub(in crate::frontend) fn range(self, anchor: i64) -> (Option<i64>, i64) {
        match self {
            Period::Day => (Some(anchor.saturating_sub(DAY_MS)), anchor),
            Period::Week => (Some(anchor.saturating_sub(7 * DAY_MS)), anchor),
            Period::Month => (Some(anchor.saturating_sub(30 * DAY_MS)), anchor),
            Period::All => (None, anchor),
            Period::Custom(from, to) => (Some(from), to),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum SortColumn {
    Level,
    Count,
    Last,
    Time,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct Sort {
    pub(in crate::frontend) column: SortColumn,
    pub(in crate::frontend) ascending: bool,
}

impl Sort {
    fn default_direction(column: SortColumn) -> bool {
        matches!(column, SortColumn::Level)
    }

    pub(in crate::frontend) fn for_groups() -> Self {
        Self {
            column: SortColumn::Level,
            ascending: true,
        }
    }

    pub(in crate::frontend) fn for_all() -> Self {
        Self {
            column: SortColumn::Time,
            ascending: false,
        }
    }

    pub(in crate::frontend) fn toggle(self, column: SortColumn) -> Self {
        Self {
            column,
            ascending: if self.column == column {
                !self.ascending
            } else {
                Self::default_direction(column)
            },
        }
    }

    pub(in crate::frontend) fn tracks_top(view: View, sort: Sort) -> bool {
        view == View::All && sort == Self::for_all()
    }
}

/// A file's full view has no upper query bound; an older page keeps its end.
pub(in crate::frontend) fn query_range(
    period: Period,
    range: (Option<i64>, i64),
    file: bool,
    latest: Option<i64>,
) -> (Option<i64>, Option<i64>) {
    let unbounded = file && period == Period::All && latest.is_none_or(|newest| range.1 >= newest);
    if unbounded {
        (range.0, None)
    } else {
        (range.0, Some(range.1))
    }
}

/// The period a filter dialog applies; empty dates clear a custom period.
pub(in crate::frontend) fn applied_period(
    current: Period,
    range: Option<(i64, i64)>,
    file: bool,
) -> Period {
    match (range, current) {
        (Some((from, to)), _) => Period::Custom(from, to),
        (None, Period::Custom(..)) if file => Period::All,
        (None, Period::Custom(..)) => Period::Week,
        _ => current,
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct Conditions {
    pub(in crate::frontend) levels: Vec<Level>,
    pub(in crate::frontend) audits: Vec<Audit>,
    pub(in crate::frontend) narrow: Filter,
    pub(in crate::frontend) zoom: Option<(i64, i64)>,
    pub(in crate::frontend) query: String,
    pub(in crate::frontend) related: Option<(String, Related)>,
}
impl Default for Conditions {
    fn default() -> Self {
        Self {
            levels: vec![Level::Critical, Level::Error, Level::Warning],
            audits: vec![Audit::Failure],
            narrow: Filter::default(),
            zoom: None,
            query: String::new(),
            related: None,
        }
    }
}
/// How event times are shown: this computer's local time, UTC, or a fixed
/// offset from UTC in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::frontend) enum LogZone {
    #[default]
    Local,
    Utc,
    Fixed(i32),
}
/// The fixed offsets offered beside local time and UTC.
pub(in crate::frontend) const COMMON_ZONE_OFFSETS: [i32; 14] = [
    -8 * 3600,
    -7 * 3600,
    -5 * 3600,
    -4 * 3600,
    3600,
    2 * 3600,
    3 * 3600,
    5 * 3600 + 1800,
    7 * 3600,
    8 * 3600,
    9 * 3600,
    9 * 3600 + 1800,
    10 * 3600,
    12 * 3600,
];
impl LogZone {
    pub(in crate::frontend) fn offset_at(self, ms: i64) -> time::UtcOffset {
        match self {
            LogZone::Local => time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
                .ok()
                .and_then(|value| time::UtcOffset::local_offset_at(value).ok())
                .unwrap_or(time::UtcOffset::UTC),
            LogZone::Utc => time::UtcOffset::UTC,
            LogZone::Fixed(seconds) => {
                time::UtcOffset::from_whole_seconds(seconds).unwrap_or(time::UtcOffset::UTC)
            }
        }
    }
    pub(in crate::frontend) fn key(self) -> String {
        match self {
            LogZone::Local => "local".into(),
            LogZone::Utc => "utc".into(),
            LogZone::Fixed(seconds) => seconds.to_string(),
        }
    }
    pub(in crate::frontend) fn parse(text: &str) -> Option<Self> {
        match text {
            "local" => Some(LogZone::Local),
            "utc" => Some(LogZone::Utc),
            other => other
                .parse::<i32>()
                .ok()
                .filter(|seconds| (-12 * 3600..=14 * 3600).contains(seconds))
                .map(LogZone::Fixed),
        }
    }
}
/// An offset written as `UTC+09:00` or `UTC-05:00`.
pub(in crate::frontend) fn offset_text(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.abs() / 60;
    format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}
/// The most presets kept.
pub(in crate::frontend) const PRESET_LIMIT: usize = 20;
/// A saved log filter: event IDs, sources, levels and search text. No open
/// file path, channel or account is stored with it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct Preset {
    pub(in crate::frontend) name: String,
    pub(in crate::frontend) ids: Vec<(u16, u16)>,
    pub(in crate::frontend) without_ids: Vec<u16>,
    pub(in crate::frontend) providers: Vec<String>,
    pub(in crate::frontend) without_providers: Vec<String>,
    pub(in crate::frontend) levels: Vec<Level>,
    pub(in crate::frontend) audits: Vec<Audit>,
    pub(in crate::frontend) query: String,
}
fn level_key(level: Level) -> &'static str {
    match level {
        Level::Critical => "critical",
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Information => "information",
        Level::Verbose => "verbose",
    }
}
fn level_from_key(key: &str) -> Option<Level> {
    match key {
        "critical" => Some(Level::Critical),
        "error" => Some(Level::Error),
        "warning" => Some(Level::Warning),
        "information" => Some(Level::Information),
        "verbose" => Some(Level::Verbose),
        _ => None,
    }
}
fn audit_key(audit: Audit) -> &'static str {
    match audit {
        Audit::Success => "success",
        Audit::Failure => "failure",
    }
}
fn audit_from_key(key: &str) -> Option<Audit> {
    match key {
        "success" => Some(Audit::Success),
        "failure" => Some(Audit::Failure),
        _ => None,
    }
}
impl Preset {
    pub(in crate::frontend) fn from_conditions(name: String, conditions: &Conditions) -> Self {
        Self {
            name,
            ids: conditions.narrow.ids.clone(),
            without_ids: conditions.narrow.without_ids.clone(),
            providers: conditions.narrow.providers.clone(),
            without_providers: conditions.narrow.without_providers.clone(),
            levels: conditions.levels.clone(),
            audits: conditions.audits.clone(),
            query: conditions.query.clone(),
        }
    }
    pub(in crate::frontend) fn apply(&self, conditions: &mut Conditions) {
        conditions.narrow.ids = self.ids.clone();
        conditions.narrow.without_ids = self.without_ids.clone();
        conditions.narrow.providers = self.providers.clone();
        conditions.narrow.without_providers = self.without_providers.clone();
        conditions.levels = self.levels.clone();
        conditions.audits = self.audits.clone();
        conditions.query = self.query.clone();
    }
    pub(in crate::frontend) fn to_value(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "ids": self.ids,
            "withoutIds": self.without_ids,
            "providers": self.providers,
            "withoutProviders": self.without_providers,
            "levels": self.levels.iter().map(|l| level_key(*l)).collect::<Vec<_>>(),
            "audits": self.audits.iter().map(|a| audit_key(*a)).collect::<Vec<_>>(),
            "query": self.query,
        })
    }
    pub(in crate::frontend) fn from_value(value: &serde_json::Value) -> Option<Self> {
        let name = value.get("name")?.as_str()?.trim();
        if name.is_empty() {
            return None;
        }
        let strings = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let ids = value
            .get("ids")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|pair| {
                        let pair = pair.as_array()?;
                        let low = u16::try_from(pair.first()?.as_u64()?).ok()?;
                        let high = u16::try_from(pair.get(1)?.as_u64()?).ok()?;
                        (low <= high).then_some((low, high))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let without_ids = value
            .get("withoutIds")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| u16::try_from(item.as_u64()?).ok())
                    .collect()
            })
            .unwrap_or_default();
        let levels = strings("levels")
            .iter()
            .filter_map(|key| level_from_key(key))
            .collect();
        let audits = strings("audits")
            .iter()
            .filter_map(|key| audit_from_key(key))
            .collect();
        Some(Self {
            name: name.to_owned(),
            ids,
            without_ids,
            providers: strings("providers"),
            without_providers: strings("withoutProviders"),
            levels,
            audits,
            query: value
                .get("query")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    }
}
/// Reads saved presets, skipping malformed entries.
pub(in crate::frontend) fn parse_presets(value: &serde_json::Value) -> Vec<Preset> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Preset::from_value)
                .take(PRESET_LIMIT)
                .collect()
        })
        .unwrap_or_default()
}
pub(in crate::frontend) fn presets_value(presets: &[Preset]) -> serde_json::Value {
    serde_json::Value::Array(presets.iter().map(Preset::to_value).collect())
}
/// Saves a preset under its trimmed name, replacing a preset of that name.
/// Empty names and a full list are refused.
pub(in crate::frontend) fn save_preset(
    presets: &mut Vec<Preset>,
    mut preset: Preset,
) -> Result<(), ()> {
    preset.name = preset.name.trim().to_owned();
    if preset.name.is_empty() {
        return Err(());
    }
    if let Some(existing) = presets.iter_mut().find(|kept| kept.name == preset.name) {
        *existing = preset;
        return Ok(());
    }
    if presets.len() >= PRESET_LIMIT {
        return Err(());
    }
    presets.push(preset);
    Ok(())
}
pub(in crate::frontend) fn remove_preset(presets: &mut Vec<Preset>, name: &str) {
    presets.retain(|preset| preset.name != name);
}
/// The page state before a saved event log file was opened.
#[derive(Clone, Debug)]
pub(in crate::frontend) struct SavedView {
    pub(in crate::frontend) channels: Vec<String>,
    pub(in crate::frontend) all_channels: bool,
    pub(in crate::frontend) period: Period,
    pub(in crate::frontend) conditions: Conditions,
    pub(in crate::frontend) view: View,
}
#[derive(Debug, Default)]
pub(in crate::frontend) struct Shown {
    pub(in crate::frontend) rows: Vec<usize>,
    pub(in crate::frontend) groups: Vec<Group>,
    pub(in crate::frontend) tally: Tally,
    pub(in crate::frontend) bins: Vec<Bin>,
    pub(in crate::frontend) from: i64,
    pub(in crate::frontend) to: i64,
    pub(in crate::frontend) event_channels: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum Tag {
    Id(u16, u16),
    WithoutId(u16),
    Provider(String),
    WithoutProvider(String),
    Zoom(i64, i64),
    Related(String),
}

pub(in crate::frontend) fn shown(
    events: &[Event],
    conditions: &Conditions,
    range: (Option<i64>, i64),
    file: Option<&Path>,
    names: impl Fn(&str) -> String,
    found: &HashSet<Key>,
    sort: Sort,
) -> Shown {
    let to = range.1;
    let from = range
        .0
        .unwrap_or_else(|| events.iter().map(|e| e.time).min().unwrap_or(to));
    let parsed = query::parse(&conditions.query, &list::KEYS);
    let window = conditions.zoom.unwrap_or((from, to));
    let passed: Vec<(usize, &Event)> = events
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            conditions.narrow.admits(event)
                && conditions
                    .related
                    .as_ref()
                    .is_none_or(|(_, related)| related.admits(event))
                && (list::found(&parsed, event, &names)
                    || (!found.is_empty() && found.contains(&super::io::key(file, event))))
        })
        .collect();
    let mut out = Shown {
        bins: list::bins(
            passed
                .iter()
                .filter(|(_, event)| kind_on(conditions, event))
                .map(|(_, event)| *event),
            from,
            to,
            BARS,
        ),
        from,
        to,
        ..Shown::default()
    };
    for (index, event) in &passed {
        if in_view(event.time, from, to, window) {
            out.tally.add(event);
            if kind_on(conditions, event) {
                out.rows.push(*index);
            }
        }
    }
    out.groups = list::groups(events, &out.rows, from, to);
    sort_groups(&mut out.groups, sort);
    sort_rows(&mut out.rows, events, sort);
    let mut seen: HashSet<&str> = HashSet::new();
    for event in events {
        if seen.insert(&event.channel) {
            out.event_channels.push(event.channel.to_string());
        }
    }
    out.event_channels.sort();
    out
}

fn sort_groups(groups: &mut [Group], sort: Sort) {
    groups.sort_by(|a, b| {
        let primary = match sort.column {
            SortColumn::Level => a.rank.cmp(&b.rank),
            SortColumn::Count => a.count.cmp(&b.count),
            SortColumn::Last | SortColumn::Time => a.last.cmp(&b.last),
        };
        let primary = if sort.ascending {
            primary
        } else {
            primary.reverse()
        };
        primary
            .then_with(|| b.last.cmp(&a.last))
            .then_with(|| a.newest.cmp(&b.newest))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn sort_rows(rows: &mut [usize], events: &[Event], sort: Sort) {
    rows.sort_by(|&a, &b| {
        let (Some(ea), Some(eb)) = (events.get(a), events.get(b)) else {
            return a.cmp(&b);
        };
        let primary = match sort.column {
            SortColumn::Level => list::rank(ea).cmp(&list::rank(eb)),
            SortColumn::Time => ea.time.cmp(&eb.time),
            SortColumn::Count | SortColumn::Last => std::cmp::Ordering::Equal,
        };
        let primary = if sort.ascending {
            primary
        } else {
            primary.reverse()
        };
        primary
            .then_with(|| eb.time.cmp(&ea.time))
            .then_with(|| eb.record.cmp(&ea.record))
    });
}

pub(in crate::frontend) fn in_view(time: i64, from: i64, to: i64, window: (i64, i64)) -> bool {
    time >= from && time <= to && time >= window.0 && time <= window.1
}

pub(in crate::frontend) fn kind_on(conditions: &Conditions, event: &Event) -> bool {
    match event.audit {
        Some(audit) => conditions.audits.contains(&audit),
        None => conditions.levels.contains(&event.level),
    }
}

pub(in crate::frontend) fn merge(lists: Vec<Vec<Event>>, limit: usize) -> (Vec<Event>, bool) {
    let mut cursors: Vec<_> = lists
        .into_iter()
        .map(|list| list.into_iter().peekable())
        .collect();
    let total: usize = cursors.iter().map(|cursor| cursor.len()).sum();
    let mut out = Vec::with_capacity(limit.min(total));
    while out.len() < limit {
        let mut best: Option<(usize, i64)> = None;
        for (index, cursor) in cursors.iter_mut().enumerate() {
            if let Some(event) = cursor.peek()
                && best.is_none_or(|(_, time)| event.time > time)
            {
                best = Some((index, event.time));
            }
        }
        let Some((index, _)) = best else { break };
        let Some(event) = cursors.get_mut(index).and_then(|cursor| cursor.next()) else {
            break;
        };
        out.push(event);
    }
    let dropped = cursors.iter_mut().any(|cursor| cursor.peek().is_some());
    (out, dropped)
}

pub(in crate::frontend) fn step(len: usize, selected: Option<usize>, by: isize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let current = match selected {
        Some(index) => index.min(last),
        None if by < 0 => return Some(last),
        None => return Some(0),
    };
    Some(if by >= 0 {
        current.saturating_add(by.unsigned_abs()).min(last)
    } else {
        current.saturating_sub(by.unsigned_abs())
    })
}

pub(in crate::frontend) fn next_error(
    events: &[Event],
    rows: &[usize],
    selected: Option<usize>,
    forward: bool,
) -> Option<usize> {
    next_error_by(rows.len(), selected, forward, |position| {
        rows.get(position)
            .and_then(|index| events.get(*index))
            .is_some_and(|event| list::rank(event) <= 1)
    })
}

/// Moves to the next or previous group whose worst level is an error.
pub(in crate::frontend) fn next_error_groups(
    groups: &[Group],
    selected: Option<usize>,
    forward: bool,
) -> Option<usize> {
    next_error_by(groups.len(), selected, forward, |position| {
        groups.get(position).is_some_and(|group| group.rank <= 1)
    })
}

fn next_error_by(
    len: usize,
    selected: Option<usize>,
    forward: bool,
    is_error: impl Fn(usize) -> bool,
) -> Option<usize> {
    if forward {
        let start = selected.map_or(0, |index| index.saturating_add(1));
        (start..len).find(|&position| is_error(position))
    } else {
        let end = selected.map_or(len, |index| index.min(len));
        (0..end).rev().find(|&position| is_error(position))
    }
}

/// The level name a group shows, from its worst rank like the CSV table.
pub(in crate::frontend) fn group_kind(rank: u8, newest: Option<Audit>) -> &'static str {
    const KINDS: [&str; 5] = ["critical", "error", "warning", "information", "verbose"];
    if rank == 1 && newest == Some(Audit::Failure) {
        "failure"
    } else {
        KINDS.get(usize::from(rank)).copied().unwrap_or("verbose")
    }
}

pub(in crate::frontend) fn drag_range(from: i64, to: i64, a: f32, b: f32) -> Option<(i64, i64)> {
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    let a = a.clamp(0., 1.);
    let b = b.clamp(0., 1.);
    let (low, high) = if a <= b { (a, b) } else { (b, a) };
    if high - low < 0.005 {
        return None;
    }
    let span = to as f64 - from as f64;
    let at = |fraction: f32| -> i64 { (from as f64 + span * f64::from(fraction)).round() as i64 };
    Some((at(low), at(high)))
}

impl Conditions {
    pub(in crate::frontend) fn for_related(name: String, related: Related) -> Self {
        Self {
            levels: vec![
                Level::Critical,
                Level::Error,
                Level::Warning,
                Level::Information,
                Level::Verbose,
            ],
            audits: vec![Audit::Failure, Audit::Success],
            related: Some((name, related)),
            ..Self::default()
        }
    }

    pub(in crate::frontend) fn tags(&self) -> Vec<Tag> {
        let narrow = &self.narrow;
        let mut tags: Vec<Tag> = Vec::new();
        tags.extend(narrow.ids.iter().map(|&(a, b)| Tag::Id(a, b)));
        tags.extend(narrow.without_ids.iter().map(|&id| Tag::WithoutId(id)));
        tags.extend(narrow.providers.iter().cloned().map(Tag::Provider));
        tags.extend(
            narrow
                .without_providers
                .iter()
                .cloned()
                .map(Tag::WithoutProvider),
        );
        tags.extend(self.zoom.map(|(a, b)| Tag::Zoom(a, b)));
        if let Some((name, _)) = &self.related {
            tags.push(Tag::Related(name.clone()));
        }
        tags
    }

    pub(in crate::frontend) fn remove(&mut self, tag: &Tag) {
        match tag {
            Tag::Id(a, b) => self.narrow.ids.retain(|pair| pair != &(*a, *b)),
            Tag::WithoutId(id) => self.narrow.without_ids.retain(|kept| kept != id),
            Tag::Provider(name) => self.narrow.providers.retain(|kept| kept != name),
            Tag::WithoutProvider(name) => self.narrow.without_providers.retain(|kept| kept != name),
            Tag::Zoom(..) => self.zoom = None,
            Tag::Related(_) => self.related = None,
        }
    }

    pub(in crate::frontend) fn clear(&mut self) {
        self.narrow.ids.clear();
        self.narrow.without_ids.clear();
        self.narrow.providers.clear();
        self.narrow.without_providers.clear();
        self.zoom = None;
        self.query.clear();
        self.related = None;
    }

    pub(in crate::frontend) fn toggle_level(&mut self, level: Level) {
        toggle(&mut self.levels, level);
    }

    pub(in crate::frontend) fn toggle_audit(&mut self, audit: Audit) {
        toggle(&mut self.audits, audit);
    }

    pub(in crate::frontend) fn all_levels_selected(&self) -> bool {
        ALL_LEVELS.iter().all(|level| self.levels.contains(level))
            && ALL_AUDITS.iter().all(|audit| self.audits.contains(audit))
    }

    /// Shows every level and audit result, or returns to the default levels
    /// when they are all shown already.
    pub(in crate::frontend) fn toggle_all_levels(&mut self) {
        if self.all_levels_selected() {
            self.levels = vec![Level::Critical, Level::Error, Level::Warning];
            self.audits = vec![Audit::Failure];
        } else {
            self.levels = ALL_LEVELS.to_vec();
            self.audits = ALL_AUDITS.to_vec();
        }
    }

    pub(in crate::frontend) fn around(&mut self, time: i64) {
        self.levels = vec![
            Level::Critical,
            Level::Error,
            Level::Warning,
            Level::Information,
            Level::Verbose,
        ];
        self.audits = vec![Audit::Failure, Audit::Success];
        self.narrow = Filter::default();
        self.zoom = Some((time.saturating_sub(300_000), time.saturating_add(300_000)));
    }
}

fn toggle<T: PartialEq>(values: &mut Vec<T>, value: T) {
    if let Some(position) = values.iter().position(|kept| kept == &value) {
        values.remove(position);
    } else {
        values.push(value);
    }
}

const ALL_LEVELS: [Level; 5] = [
    Level::Critical,
    Level::Error,
    Level::Warning,
    Level::Information,
    Level::Verbose,
];
const ALL_AUDITS: [Audit; 2] = [Audit::Failure, Audit::Success];

/// The related-log condition that narrows a group to its service or program.
pub(in crate::frontend) fn group_related(
    channel: &str,
    provider: &str,
    subject: Option<&str>,
) -> Option<(String, Related)> {
    if super::is_security(channel) {
        return None;
    }
    let subject = subject?.trim();
    if subject.is_empty() {
        return None;
    }
    let related = match provider {
        "Service Control Manager" => related::service(subject)?,
        "Application Error" | "Application Hang" => related::process(subject)?,
        _ => return None,
    };
    Some((subject.to_owned(), related))
}

#[cfg(test)]
mod tests {
    use super::{
        Conditions, LogZone, PRESET_LIMIT, Period, Preset, Shown, Sort, SortColumn, Tag,
        applied_period, drag_range, group_kind, group_related, merge, next_error,
        next_error_groups, offset_text, parse_presets, presets_value, query_range, remove_preset,
        save_preset, shown, step,
    };
    use goodgood_core::event_log::detail::Key;
    use goodgood_core::event_log::related;
    use goodgood_core::event_log::{Audit, Event, Level, Source};
    use std::collections::HashSet;
    fn event(id: u16, level: Level, time: i64) -> Event {
        Event {
            record: 1,
            time,
            id,
            level,
            audit: None,
            channel: "System".into(),
            provider: "Disk".into(),
            data: "".into(),
            file: None,
        }
    }
    fn audit(id: u16, result: Audit, time: i64) -> Event {
        Event {
            audit: Some(result),
            ..event(id, Level::Information, time)
        }
    }
    fn line(
        channel: &str,
        provider: &str,
        id: u16,
        level: Level,
        audit: Option<Audit>,
        data: &str,
    ) -> Event {
        Event {
            channel: channel.into(),
            provider: provider.into(),
            audit,
            data: data.into(),
            ..event(id, level, 10)
        }
    }
    fn view(events: &[Event], conditions: &Conditions, range: (Option<i64>, i64)) -> Shown {
        shown(
            events,
            conditions,
            range,
            None,
            |_| String::new(),
            &HashSet::new(),
            Sort::for_groups(),
        )
    }
    fn key(event: &Event) -> Key {
        Key {
            source: Source::Channel(event.channel.to_string()),
            record: event.record,
            provider: event.provider.clone(),
        }
    }
    #[test]
    fn shown_adds_events_found_by_body_without_passing_query_text() {
        let events = [
            Event {
                record: 7,
                data: "no words here".into(),
                ..event(1, Level::Error, 10)
            },
            Event {
                record: 8,
                data: "hidden phrase".into(),
                ..event(2, Level::Error, 20)
            },
        ];
        let conditions = Conditions {
            query: "needle".into(),
            ..Default::default()
        };
        let mut found = HashSet::new();
        found.insert(key(&events[0]));
        let out = shown(
            &events,
            &conditions,
            (Some(0), 100),
            None,
            |_| String::new(),
            &found,
            Sort::for_groups(),
        );
        assert_eq!(out.rows, [0]);
        assert!(
            shown(
                &events,
                &conditions,
                (Some(0), 100),
                None,
                |_| String::new(),
                &HashSet::new(),
                Sort::for_groups()
            )
            .rows
            .is_empty()
        );
        let file = std::path::Path::new("saved.evtx");
        let found = HashSet::from([super::super::io::key(Some(file), &events[0])]);
        let rows = shown(
            &events,
            &conditions,
            (Some(0), 100),
            Some(file),
            |_| String::new(),
            &found,
            Sort::for_groups(),
        );
        assert_eq!(rows.rows, [0]);
    }
    #[test]
    fn turning_off_every_level_leaves_the_tally() {
        let events = [
            event(1, Level::Error, 10),
            event(2, Level::Warning, 20),
            audit(3, Audit::Failure, 30),
            event(4, Level::Information, 40),
        ];
        let mut conditions = Conditions::default();
        let before = view(&events, &conditions, (None, 100));
        assert_eq!(before.rows.len(), 3);
        let tally = before.tally;
        conditions.levels.clear();
        conditions.audits.clear();
        let after = view(&events, &conditions, (None, 100));
        assert!(after.rows.is_empty());
        assert_eq!(after.tally, tally);
        assert!(
            after
                .bins
                .iter()
                .all(|bin| bin.iter().all(|&count| count == 0))
        );
    }
    #[test]
    fn bars_leave_out_disabled_kinds_and_ignore_zoom() {
        let events = [
            event(1, Level::Error, 10),
            event(2, Level::Information, 20),
            event(3, Level::Warning, 90),
            audit(4, Audit::Success, 30),
            audit(5, Audit::Failure, 80),
        ];
        let range = (Some(0), 100);
        let total = |shown: &Shown| {
            shown
                .bins
                .iter()
                .map(|bin| bin.iter().copied().sum::<u32>())
                .sum::<u32>()
        };
        let conditions = Conditions::default();
        let wide = view(&events, &conditions, range);
        assert_eq!(total(&wide), 3);
        let with_info = Conditions {
            levels: vec![
                Level::Critical,
                Level::Error,
                Level::Warning,
                Level::Information,
            ],
            ..conditions.clone()
        };
        assert_eq!(total(&view(&events, &with_info, range)), 4);
        let with_success = Conditions {
            audits: vec![Audit::Failure, Audit::Success],
            ..conditions.clone()
        };
        assert_eq!(total(&view(&events, &with_success, range)), 4);
        let zoomed = Conditions {
            zoom: Some((0, 50)),
            ..conditions
        };
        let zoomed = view(&events, &zoomed, range);
        assert_eq!(wide.bins, zoomed.bins);
        assert_eq!(total(&zoomed), 3);
    }
    #[test]
    fn audits_are_judged_only_by_audit_result() {
        let events = [audit(4625, Audit::Failure, 50)];
        let mut conditions = Conditions::default();
        assert_eq!(view(&events, &conditions, (Some(0), 100)).rows, [0]);
        conditions.levels.push(Level::Information);
        conditions.audits.clear();
        assert!(view(&events, &conditions, (Some(0), 100)).rows.is_empty());
        conditions.levels.clear();
        conditions.audits.push(Audit::Failure);
        assert_eq!(view(&events, &conditions, (Some(0), 100)).rows, [0]);
        conditions.audits = vec![Audit::Success];
        assert!(view(&events, &conditions, (Some(0), 100)).rows.is_empty());
    }
    #[test]
    fn zoom_narrows_rows_and_tally_but_not_bins() {
        let events = [
            event(1, Level::Error, 10),
            event(2, Level::Error, 50),
            event(3, Level::Error, 90),
        ];
        let range = (Some(0), 100);
        let wide = view(&events, &Conditions::default(), range);
        let conditions = Conditions {
            zoom: Some((40, 60)),
            ..Conditions::default()
        };
        let zoomed = view(&events, &conditions, range);
        assert_eq!(wide.bins, zoomed.bins);
        assert_eq!(zoomed.rows, [1]);
        assert_eq!(wide.tally.levels[Level::Error as usize], 3);
        assert_eq!(zoomed.tally.levels[Level::Error as usize], 1);
        assert_eq!(zoomed.bins.iter().map(|bin| bin[0]).sum::<u32>(), 3);
    }
    #[test]
    fn merge_orders_by_time_keeps_first_list_on_ties_and_limits() {
        let lists = vec![
            vec![event(1, Level::Error, 30), event(2, Level::Error, 10)],
            vec![event(3, Level::Error, 30), event(4, Level::Error, 20)],
        ];
        let (merged, dropped) = merge(lists, 3);
        let summary: Vec<_> = merged.iter().map(|e| (e.id, e.time)).collect();
        assert_eq!(summary, [(1, 30), (3, 30), (4, 20)]);
        assert!(dropped);
        assert!(!merge(vec![vec![event(1, Level::Error, 1)]], 5).1);
        assert_eq!(merge(Vec::new(), 5).0, Vec::<Event>::new());
        assert!(merge(vec![vec![event(1, Level::Error, 1)]], 0).1);
    }
    #[test]
    fn step_starts_and_stops_at_the_ends() {
        let at = |selected, by| step(3, selected, by);
        assert_eq!(step(0, None, 1), None);
        assert_eq!((at(None, 1), at(None, -1)), (Some(0), Some(2)));
        assert_eq!((at(Some(0), -1), at(Some(2), 1)), (Some(0), Some(2)));
        assert_eq!((at(Some(1), 1), at(Some(1), -1)), (Some(2), Some(0)));
    }
    #[test]
    fn next_error_moves_inside_rows_and_stops_at_the_ends() {
        let events = [
            event(1, Level::Warning, 40),
            event(2, Level::Error, 30),
            event(3, Level::Warning, 20),
            event(4, Level::Critical, 10),
        ];
        let rows = [0, 1, 2, 3];
        assert_eq!(next_error(&events, &rows, None, true), Some(1));
        assert_eq!(next_error(&events, &rows, Some(1), true), Some(3));
        assert_eq!(next_error(&events, &rows, Some(3), true), None);
        assert_eq!(next_error(&events, &rows, None, false), Some(3));
        assert_eq!(next_error(&events, &rows, Some(3), false), Some(1));
        assert_eq!(next_error(&events, &rows, Some(1), false), None);
        assert_eq!(next_error(&events, &[2, 1], None, true), Some(1));
        assert_eq!(next_error(&events, &[], None, true), None);
    }
    #[test]
    fn sorting_rows_and_groups_keeps_ties_newest_and_next_error_follows_the_order() {
        let events = [
            event(7031, Level::Warning, 30),
            event(7031, Level::Error, 20),
            event(7034, Level::Error, 10),
        ];
        let sorted = |sort| {
            shown(
                &events,
                &Conditions::default(),
                (Some(0), 100),
                None,
                |_| String::new(),
                &HashSet::new(),
                sort,
            )
        };
        let all = sorted(Sort::for_all());
        assert_eq!(all.rows, [0, 1, 2]);
        assert_eq!(next_error(&events, &all.rows, None, true), Some(1));
        let by_level = sorted(Sort::for_all().toggle(SortColumn::Level));
        assert_eq!(by_level.rows, [1, 2, 0]);
        assert_eq!(next_error(&events, &by_level.rows, None, true), Some(0));
        let entries = [
            event(1, Level::Error, 20),
            event(1, Level::Error, 10),
            event(2, Level::Error, 9),
            event(2, Level::Error, 8),
            event(2, Level::Error, 5),
            event(3, Level::Error, 30),
            event(3, Level::Error, 30),
        ];
        let groups = shown(
            &entries,
            &Conditions::default(),
            (Some(0), 100),
            None,
            |_| String::new(),
            &HashSet::new(),
            Sort {
                column: SortColumn::Count,
                ascending: false,
            },
        );
        let order: Vec<_> = groups
            .groups
            .iter()
            .map(|g| (g.id, g.count, g.last))
            .collect();
        assert_eq!(order, [(2, 3, 9), (3, 2, 30), (1, 2, 20)]);
    }

    #[test]
    fn equal_levels_sort_newest_even_when_input_is_out_of_order() {
        let events = [10, 40, 20].map(|time| event(1, Level::Error, time));
        let mut rows = [0, 1, 2];
        super::sort_rows(
            &mut rows,
            &events,
            Sort::for_all().toggle(SortColumn::Level),
        );
        assert_eq!(rows, [1, 2, 0]);
    }

    #[test]
    fn groups_use_rank_for_their_level_and_next_error() {
        let events = [
            event(7031, Level::Warning, 30),
            event(7034, Level::Warning, 20),
            event(7031, Level::Critical, 10),
        ];
        let view = view(&events, &Conditions::default(), (Some(0), 100));
        let critical = view.groups.iter().find(|g| g.id == 7031).expect("critical");
        let warning = view.groups.iter().find(|g| g.id == 7034).expect("warning");
        assert_eq!((critical.rank, critical.newest), (0, 0));
        assert_eq!(group_kind(critical.rank, events[0].audit), "critical");
        assert_eq!(group_kind(warning.rank, events[1].audit), "warning");
        assert_eq!(next_error_groups(&view.groups, None, true), Some(0));
        assert_eq!(next_error_groups(&view.groups, Some(0), true), None);
    }

    #[test]
    fn applying_empty_dates_restores_the_default_period() {
        let custom = Period::Custom(10, 20);
        assert_eq!(applied_period(Period::Week, Some((10, 20)), false), custom);
        assert_eq!(applied_period(custom, None, false), Period::Week);
        assert_eq!(applied_period(custom, None, true), Period::All);
        assert_eq!(applied_period(Period::Day, None, false), Period::Day);
    }

    #[test]
    fn drag_range_orders_clamps_and_refuses_bad_or_short_drags() {
        assert_eq!(drag_range(0, 1000, 0.8, 0.2), Some((200, 800)));
        assert_eq!(drag_range(0, 1000, -1.0, 2.0), Some((0, 1000)));
        assert_eq!(drag_range(0, 1000, f32::NAN, 0.5), None);
        assert_eq!(drag_range(0, 1000, f32::INFINITY, 0.5), None);
        assert_eq!(drag_range(0, 1000, 0.5, 0.504), None);
        assert_eq!(drag_range(0, 1000, 0.5, 0.51), Some((500, 510)));
    }
    #[test]
    fn removing_each_tag_returns_to_the_initial_conditions() {
        let initial = Conditions::default();
        let mut conditions = initial.clone();
        conditions.narrow.ids.push((10, 20));
        conditions.narrow.without_ids.push(30);
        conditions.narrow.providers.push("Disk".into());
        conditions.narrow.without_providers.push("Net".into());
        conditions.zoom = Some((1, 2));
        conditions.query = "disk".into();
        assert_eq!(
            conditions.tags(),
            [
                Tag::Id(10, 20),
                Tag::WithoutId(30),
                Tag::Provider("Disk".into()),
                Tag::WithoutProvider("Net".into()),
                Tag::Zoom(1, 2),
            ]
        );
        for (left, tag) in conditions.tags().into_iter().enumerate() {
            conditions.remove(&tag);
            assert_eq!(conditions.tags().len(), 4 - left);
        }
        assert_eq!(conditions.query, "disk");
        conditions.clear();
        assert_eq!(conditions, initial);
    }
    #[test]
    fn related_conditions_show_only_admitted_events() {
        let related = related::service("Print").unwrap();
        let conditions = Conditions::for_related("Print".into(), related);
        let events = [
            line(
                "System",
                "Service Control Manager",
                7036,
                Level::Information,
                None,
                "Print",
            ),
            line(
                "System",
                "Service Control Manager",
                7031,
                Level::Error,
                None,
                "Other",
            ),
            line("System", "Other", 7036, Level::Information, None, "Print"),
        ];
        let view = view(&events, &conditions, (None, 100));
        assert_eq!(view.rows, [0]);
        assert_eq!(view.tally.levels[Level::Information as usize], 1);
        assert_eq!(view.tally.levels[Level::Error as usize], 0);
    }
    #[test]
    fn related_conditions_show_information_and_audit_success() {
        let related = related::audit("W-40").unwrap();
        let conditions = Conditions::for_related("W-40".into(), related);
        let events = [
            line(
                "Security",
                "Microsoft-Windows-Eventlog",
                1102,
                Level::Information,
                Some(Audit::Success),
                "",
            ),
            line(
                "Security",
                "Other",
                1102,
                Level::Information,
                Some(Audit::Success),
                "",
            ),
        ];
        let shown = view(&events, &conditions, (None, 100));
        assert_eq!(shown.rows, [0]);
        assert!(
            view(&events[..1], &Conditions::default(), (None, 100))
                .rows
                .is_empty()
        );
    }
    #[test]
    fn a_group_subject_narrows_through_a_removable_related_tag() {
        let (name, related) =
            group_related("System", "Service Control Manager", Some("Spooler")).expect("service");
        let mut conditions = Conditions::default();
        conditions.narrow.ids.push((7031, 7031));
        conditions.related = Some((name, related));
        let tag = Tag::Related("Spooler".into());
        assert!(conditions.tags().contains(&tag));
        conditions.remove(&tag);
        assert!(conditions.related.is_none());
        assert_eq!(conditions.narrow.ids, [(7031, 7031)]);
        assert!(group_related("Application", "Application Error", Some("app.exe")).is_some());
        assert_eq!(
            group_related("Security", "Service Control Manager", Some("S")),
            None
        );
    }
    #[test]
    fn removing_the_related_tag_keeps_the_other_conditions() {
        let related = related::service("Print").unwrap();
        let mut conditions = Conditions::for_related("Print".into(), related);
        conditions.narrow.ids.push((1, 2));
        conditions.zoom = Some((3, 4));
        assert!(conditions.tags().contains(&Tag::Related("Print".into())));
        conditions.remove(&Tag::Related("Print".into()));
        assert!(conditions.related.is_none());
        assert_eq!(conditions.narrow.ids, [(1, 2)]);
        assert_eq!(conditions.zoom, Some((3, 4)));
        assert_eq!(conditions.levels.len(), 5);
        assert_eq!(conditions.audits.len(), 2);
    }
    #[test]
    fn clearing_conditions_drops_related_too() {
        let mut conditions =
            Conditions::for_related("W-40".into(), related::audit("W-40").unwrap());
        conditions.narrow.ids.push((1, 2));
        conditions.query = "disk".into();
        conditions.clear();
        assert!(conditions.related.is_none());
        assert!(conditions.narrow.ids.is_empty());
        assert!(conditions.query.is_empty());
        assert_eq!(conditions.levels.len(), 5);
    }
    #[test]
    fn a_file_range_counts_back_from_its_newest_event() {
        let (newest, now, day) = (5_000_000_000, 9_000_000_000, 86_400_000);
        assert_eq!(Period::Day.range(newest), (Some(newest - day), newest));
        assert_eq!(Period::All.range(newest), (None, newest));
        assert_eq!(Period::Week.range(now).1, now);
        assert_eq!(
            query_range(Period::All, (None, newest), true, Some(newest)),
            (None, None)
        );
        assert_eq!(
            query_range(Period::All, (None, now), true, None),
            (None, None)
        );
        assert_eq!(
            query_range(Period::All, (None, newest - 1), true, Some(newest)),
            (None, Some(newest - 1))
        );
        assert_eq!(
            query_range(Period::All, (None, now), false, None),
            (None, Some(now))
        );
        let span = (Some(newest - day), newest);
        assert_eq!(
            query_range(Period::Day, span, true, Some(newest)),
            (span.0, Some(newest))
        );
    }
    #[test]
    fn around_widens_five_minutes_and_enables_every_kind() {
        use goodgood_core::event_log::{Audit, Filter};
        let mut c = Conditions::default();
        c.narrow.ids.push((1, 2));
        c.narrow.without_providers.push("Disk".into());
        c.zoom = Some((0, 1));
        c.around(600_000);
        assert_eq!(c.levels.len(), 5);
        assert_eq!(c.audits, [Audit::Failure, Audit::Success]);
        assert_eq!(c.narrow, Filter::default());
        assert_eq!(c.zoom, Some((300_000, 900_000)));
        c.around(i64::MIN);
        assert_eq!(c.zoom, Some((i64::MIN, i64::MIN + 300_000)));
    }
    #[test]
    fn log_zone_offsets_and_keys_roundtrip() {
        let ms = 946_684_800_123;
        assert_eq!(LogZone::Utc.offset_at(ms).whole_seconds(), 0);
        assert_eq!(
            LogZone::Fixed(9 * 3600).offset_at(ms).whole_seconds(),
            9 * 3600
        );
        assert_eq!(
            LogZone::Fixed(-5 * 3600 - 1800)
                .offset_at(ms)
                .whole_seconds(),
            -19_800
        );
        for zone in [
            LogZone::Local,
            LogZone::Utc,
            LogZone::Fixed(9 * 3600),
            LogZone::Fixed(-8 * 3600),
        ] {
            assert_eq!(LogZone::parse(&zone.key()), Some(zone));
        }
        assert_eq!(LogZone::parse("bogus"), None);
        assert_eq!(LogZone::parse("999999"), None);
        assert_eq!(offset_text(9 * 3600), "UTC+09:00");
        assert_eq!(offset_text(5 * 3600 + 1800), "UTC+05:30");
        assert_eq!(offset_text(-4 * 3600), "UTC-04:00");
        let before = LogZone::Utc.offset_at(ms).whole_seconds();
        let after = LogZone::Fixed(9 * 3600).offset_at(ms).whole_seconds();
        assert_eq!(after - before, 9 * 3600);
    }
    #[test]
    fn presets_store_ids_sources_levels_and_query_only() {
        let conditions = Conditions {
            levels: vec![Level::Error, Level::Warning],
            audits: vec![Audit::Failure],
            narrow: goodgood_core::event_log::Filter {
                ids: vec![(4625, 4625)],
                without_ids: vec![7036],
                providers: vec!["Service Control Manager".into()],
                without_providers: vec!["Disk".into()],
                ..goodgood_core::event_log::Filter::default()
            },
            query: "lockout".into(),
            ..Conditions::default()
        };
        let preset = Preset::from_conditions("Logon".into(), &conditions);
        let value = preset.to_value();
        let text = value.to_string();
        assert!(!text.contains("evtx"));
        assert!(!text.contains("C:\\\\"));
        let parsed = Preset::from_value(&value).expect("preset");
        assert_eq!(parsed, preset);
        let mut list = Vec::new();
        assert!(save_preset(&mut list, Preset::from_conditions("  ".into(), &conditions)).is_err());
        save_preset(&mut list, preset.clone()).unwrap();
        let mut changed = preset.clone();
        changed.query = "new".into();
        save_preset(&mut list, changed).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].query, "new");
        assert_eq!(parse_presets(&presets_value(&list)), list);
        let mut target = Conditions::default();
        list[0].apply(&mut target);
        assert_eq!(target.query, "new");
        assert_eq!(target.levels, vec![Level::Error, Level::Warning]);
        assert_eq!(target.audits, vec![Audit::Failure]);
        assert_eq!(target.narrow.ids, vec![(4625, 4625)]);
        assert_eq!(target.narrow.without_ids, vec![7036]);
        assert_eq!(target.narrow.providers, ["Service Control Manager"]);
        assert_eq!(target.narrow.without_providers, ["Disk"]);
        remove_preset(&mut list, "Logon");
        assert!(list.is_empty());
        for index in 0..PRESET_LIMIT {
            save_preset(
                &mut list,
                Preset::from_conditions(format!("p{index}"), &conditions),
            )
            .unwrap();
        }
        assert!(
            save_preset(
                &mut list,
                Preset::from_conditions("over".into(), &conditions)
            )
            .is_err()
        );
    }
    #[test]
    fn all_levels_toggles_every_level_and_audit_result() {
        let mut conditions = Conditions::default();
        assert!(!conditions.all_levels_selected());
        conditions.toggle_all_levels();
        assert!(conditions.all_levels_selected());
        assert_eq!(conditions.levels.len(), 5);
        assert_eq!(conditions.audits, [Audit::Failure, Audit::Success]);
        conditions.toggle_all_levels();
        assert!(!conditions.all_levels_selected());
        assert_eq!(
            conditions.levels,
            [Level::Critical, Level::Error, Level::Warning]
        );
        assert_eq!(conditions.audits, [Audit::Failure]);
    }
}
