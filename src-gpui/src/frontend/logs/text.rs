//! State and reading for the text log view.
#![allow(dead_code)] // The page view uses these as it is built.
use super::super::{Action, Desktop};
use goodgood_core::text_log::files;
use goodgood_core::text_log::index::{Growth, Index};
use goodgood_core::text_log::line::{self, Format};
use goodgood_core::text_log::search;
use gpui_kit::*;
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, ErrorKind, Read as _};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
const NEAR: usize = 200;
const MOST_ROWS: usize = 5_000;
const FORMAT_LINES: usize = 50;
const FOLLOW_EVERY: Duration = Duration::from_secs(1);
const COPY_WHAT: &str = "shell.more.rowCopied";
const MOST_RECENT: usize = 5;
const BINARY_HEAD: usize = 4 * 1024;
/// The most matching lines collected for the bottom split list.
pub(in crate::frontend) const MATCH_LIMIT: usize = 1_000;
/// The most custom highlighters kept.
pub(in crate::frontend) const HIGHLIGHTER_LIMIT: usize = 8;
/// The number of different background colours custom highlighters cycle through.
pub(in crate::frontend) const HIGHLIGHTER_COLORS: u8 = 5;
/// One text highlighter: built-in error/warning rows or a keyword pattern with
/// its own colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum Highlighter {
    Error,
    Warning,
    Keyword { pattern: String, color: u8 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum TextAction {
    Entries,
    Open(PathBuf),
    Close,
    Select(Option<usize>),
    Move(isize),
    Find { problem: bool, forward: bool },
    Follow(bool),
    Copy,
    Jump(usize),
    MatchesCollapsed(bool),
    Bookmark(Option<usize>),
    BookmarkStep { forward: bool },
    BookmarkOnly(bool),
    HighlightersOpen(bool),
    ToggleErrorHighlighter,
    ToggleWarningHighlighter,
    AddHighlighter,
    RemoveHighlighter(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum Notice {
    NoMore,
    Replaced,
}
#[derive(Default)]
struct RequestQueue {
    active: Option<Spans>,
    queued: Option<Spans>,
}
impl RequestQueue {
    fn submit(&mut self, request: Spans) -> bool {
        if self.active.is_some() {
            if self.active.as_ref() == Some(&request) {
                self.queued = None;
            } else {
                self.queued = (!request.is_empty()).then_some(request);
            }
            return false;
        }
        if request.is_empty() {
            return false;
        }
        self.active = Some(request);
        true
    }
    fn finish(&mut self) {
        self.active = self.queued.take();
    }
}
type Span = Range<usize>;
type Spans = Vec<Span>;
type Rows = HashMap<usize, String>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum TextFailure {
    Denied,
    Missing,
    Unreadable,
    NotText,
}
impl From<files::Access> for TextFailure {
    fn from(access: files::Access) -> Self {
        match access {
            files::Access::Denied => Self::Denied,
            files::Access::Missing => Self::Missing,
            files::Access::Unreadable | files::Access::Ready { .. } => Self::Unreadable,
        }
    }
}
type Opened = Result<(Index, Format, usize), TextFailure>;
type ReadyLines = Result<Vec<(usize, String)>, files::Access>;
type Found = Result<Option<usize>, files::Access>;
type Refresh = Result<(Growth, usize, Option<Format>), files::Access>;
#[derive(Default)]
pub(in crate::frontend) struct TextState {
    pub(in crate::frontend) entries: Vec<files::Entry>,
    pub(in crate::frontend) recent: Vec<PathBuf>,
    pub(in crate::frontend) path: Option<PathBuf>,
    index: Option<Arc<Mutex<Index>>>,
    pub(in crate::frontend) format: Option<Format>,
    pub(in crate::frontend) rows: Rows,
    pub(in crate::frontend) lines: usize,
    pub(in crate::frontend) cut: bool,
    pub(in crate::frontend) selected: Option<usize>,
    pub(in crate::frontend) follow: bool,
    follow_run: u64,
    pub(in crate::frontend) busy: bool,
    pub(in crate::frontend) failure: Option<TextFailure>,
    pub(in crate::frontend) notice: Option<Notice>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    pub(in crate::frontend) scroll: UniformListScrollHandle,
    reading: RequestQueue,
    visible: Option<Span>,
    pub(in crate::frontend) matches: Vec<(usize, String)>,
    pub(in crate::frontend) matches_collapsed: bool,
    pub(in crate::frontend) matches_scanning: bool,
    pub(in crate::frontend) matches_cut: bool,
    matches_seq: u64,
    matches_cancel: Arc<AtomicBool>,
    pub(in crate::frontend) matches_scroll: UniformListScrollHandle,
    pub(in crate::frontend) bookmarks: BTreeSet<usize>,
    pub(in crate::frontend) bookmark_only: bool,
    pub(in crate::frontend) highlighters: Vec<Highlighter>,
    pub(in crate::frontend) highlighters_open: bool,
}
impl Drop for TextState {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
fn missing(visible: Span, total: usize, rows: &Rows) -> Spans {
    if total == 0 || visible.start >= total {
        return Vec::new();
    }
    let start = visible.start.saturating_sub(NEAR);
    let end = visible.end.saturating_add(NEAR).min(total);
    let mut ranges: Spans = Vec::new();
    for line in (start..end).filter(|line| !rows.contains_key(line)) {
        match ranges.last_mut() {
            Some(open) if open.end == line => open.end = line.saturating_add(1),
            _ => ranges.push(line..line.saturating_add(1)),
        }
    }
    ranges
}
fn install_rows(rows: &mut Rows, lines: Vec<(usize, String)>, visible: Span) {
    rows.extend(lines);
    if rows.len() <= MOST_ROWS {
        return;
    }
    let mut keys: Vec<usize> = rows.keys().copied().collect();
    keys.sort_by_key(|&line| {
        let gap = visible
            .start
            .saturating_sub(line)
            .max(line.saturating_sub(visible.end.saturating_sub(1)));
        (gap, line)
    });
    for line in keys.into_iter().skip(MOST_ROWS) {
        rows.remove(&line);
    }
}
fn follow_target(visible: Option<&Span>, old_total: usize, added: usize) -> Option<usize> {
    let bottom = old_total == 0 || visible.is_some_and(|range| range.end >= old_total);
    if added == 0 || !bottom {
        return None;
    }
    old_total.saturating_add(added).checked_sub(1)
}
fn remember_recent(recent: &mut Vec<PathBuf>, path: PathBuf) {
    recent.retain(|existing| existing != &path);
    recent.insert(0, path);
    recent.truncate(MOST_RECENT);
}
fn looks_binary(head: &[u8]) -> bool {
    let utf16 = head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]);
    !utf16 && head.contains(&0)
}
#[cfg(windows)]
fn is_disk_file(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_TYPE_DISK, GetFileType};
    // SAFETY: the file handle stays open for this call.
    unsafe { GetFileType(HANDLE(file.as_raw_handle())) == FILE_TYPE_DISK }
}
#[cfg(not(windows))]
fn is_disk_file(file: &File) -> bool {
    file.metadata().is_ok_and(|meta| meta.is_file())
}
fn read_head(path: &Path) -> Result<Vec<u8>, TextFailure> {
    let meta = std::fs::metadata(path).map_err(|error| TextFailure::from(io_access(error)))?;
    if !meta.is_file() {
        return Err(TextFailure::Unreadable);
    }
    let file = File::open(path).map_err(|error| TextFailure::from(io_access(error)))?;
    if !is_disk_file(&file) {
        return Err(TextFailure::Unreadable);
    }
    let mut head = Vec::with_capacity(BINARY_HEAD);
    file.take(BINARY_HEAD as u64)
        .read_to_end(&mut head)
        .map_err(|error| TextFailure::from(io_access(error)))?;
    Ok(head)
}
fn io_access(error: io::Error) -> files::Access {
    match error.kind() {
        ErrorKind::PermissionDenied => files::Access::Denied,
        ErrorKind::NotFound => files::Access::Missing,
        _ => files::Access::Unreadable,
    }
}
fn open_file(path: &Path, cancel: &AtomicBool) -> Opened {
    let prefix = read_head(path)?;
    if looks_binary(&prefix) {
        return Err(TextFailure::NotText);
    }
    let index = Index::open(path, cancel)
        .map_err(io_access)
        .map_err(TextFailure::from)?;
    let head = index
        .lines(0..FORMAT_LINES)
        .map_err(io_access)
        .map_err(TextFailure::from)?;
    let format = line::detect(head.iter().map(String::as_str));
    let lines = index.len();
    Ok((index, format, lines))
}
fn read_lines(index: &Arc<Mutex<Index>>, ranges: &[Span]) -> ReadyLines {
    let guard = index.lock().map_err(|_| files::Access::Unreadable)?;
    let mut lines = Vec::new();
    for range in ranges {
        let read = guard.lines(range.clone()).map_err(io_access)?;
        for (offset, text) in read.into_iter().enumerate() {
            let text = if matches!(
                goodgood_core::event_log::detail::visible(&text),
                std::borrow::Cow::Owned(_)
            ) {
                goodgood_core::event_log::detail::visible(&text).into_owned()
            } else {
                text
            };
            lines.push((range.start.saturating_add(offset), text));
        }
    }
    Ok(lines)
}
fn find_line(
    index: &Arc<Mutex<Index>>,
    format: Format,
    from: Option<usize>,
    forward: bool,
    query: &str,
    problem: bool,
    cancel: &AtomicBool,
) -> Found {
    let guard = index.lock().map_err(|_| files::Access::Unreadable)?;
    let want = if problem {
        search::Want::Problem
    } else {
        search::Want::Text(query)
    };
    search::next(&guard, format, from, forward, want, cancel).map_err(io_access)
}
fn refresh_index(index: &Arc<Mutex<Index>>, cancel: &AtomicBool) -> Refresh {
    let mut guard = index.lock().map_err(|_| files::Access::Unreadable)?;
    let growth = guard.refresh(cancel).map_err(io_access)?;
    let total = guard.len();
    let format = if matches!(&growth, Growth::Replaced) {
        let head = guard.lines(0..FORMAT_LINES).map_err(io_access)?;
        Some(line::detect(head.iter().map(String::as_str)))
    } else {
        None
    };
    Ok((growth, total, format))
}
impl TextState {
    pub(super) fn sequence(&self) -> (u64, u64) {
        (self.generation, self.follow_run)
    }
    pub(super) fn inherit(&mut self, generation: u64, follow_run: u64) {
        self.generation = generation;
        self.follow_run = follow_run;
    }
    fn reset(&mut self, path: Option<PathBuf>, busy: bool) {
        self.path = path;
        self.index = None;
        self.format = None;
        self.rows.clear();
        self.lines = 0;
        self.cut = false;
        self.selected = None;
        self.follow = false;
        self.busy = busy;
        self.failure = None;
        self.notice = None;
        self.reading = RequestQueue::default();
        self.visible = None;
        self.matches.clear();
        self.matches_collapsed = false;
        self.matches_scanning = false;
        self.matches_cut = false;
        self.matches_seq = self.matches_seq.wrapping_add(1);
        self.matches_cancel.store(true, Ordering::Relaxed);
        self.matches_cancel = Arc::new(AtomicBool::new(false));
        self.matches_scroll = UniformListScrollHandle::new();
        self.bookmarks.clear();
        self.bookmark_only = false;
    }
    fn advance(&mut self, path: Option<PathBuf>, busy: bool) -> (u64, Arc<AtomicBool>) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.generation = self.generation.wrapping_add(1);
        self.follow_run = self.follow_run.wrapping_add(1);
        self.reset(path, busy);
        (self.generation, cancel)
    }
    fn begin_open(&mut self, path: PathBuf) -> (u64, Arc<AtomicBool>) {
        self.advance(Some(path), true)
    }
    pub(in crate::frontend) fn remember(&mut self, path: PathBuf) {
        remember_recent(&mut self.recent, path);
    }
    pub(in crate::frontend) fn close(&mut self) {
        let _ = self.advance(None, false);
    }
    fn apply_open(&mut self, generation: u64, result: Opened) -> bool {
        if self.generation != generation {
            return false;
        }
        match result {
            Ok((index, format, lines)) => {
                self.cut = index.cut();
                self.index = Some(Arc::new(Mutex::new(index)));
                self.format = Some(format);
                self.lines = lines;
                self.rows.clear();
                self.busy = false;
                self.failure = None;
            }
            Err(failure) => {
                self.index = None;
                self.lines = 0;
                self.rows.clear();
                self.busy = false;
                self.failure = Some(failure);
            }
        }
        true
    }
    fn apply_lines(&mut self, generation: u64, result: ReadyLines) -> bool {
        if self.generation != generation {
            return false;
        }
        match result {
            Ok(lines) => {
                let visible = self.visible.clone().unwrap_or(0..0);
                install_rows(&mut self.rows, lines, visible);
                self.reading.finish();
            }
            Err(failure) => {
                self.failure = Some(failure.into());
                self.reading = RequestQueue::default();
            }
        }
        true
    }
    fn request(&mut self, range: Span) -> bool {
        self.visible = Some(range.clone());
        if self.index.is_none() || self.failure.is_some() {
            return false;
        }
        self.reading.submit(missing(range, self.lines, &self.rows))
    }
    /// Requests the bookmarked lines under the visible part of the bookmark-only
    /// list, which are not contiguous in the file.
    fn request_bookmarks(&mut self, range: Span) -> bool {
        let lines: Vec<usize> = self
            .bookmarks
            .iter()
            .copied()
            .skip(range.start)
            .take(range.end.saturating_sub(range.start))
            .collect();
        self.visible = match (lines.first(), lines.last()) {
            (Some(first), Some(last)) => Some(*first..last.saturating_add(1)),
            _ => Some(0..0),
        };
        if self.index.is_none() || self.failure.is_some() {
            return false;
        }
        let mut ranges = Spans::new();
        for line in lines {
            if self.rows.contains_key(&line) || line >= self.lines {
                continue;
            }
            match ranges.last_mut() {
                Some(open) if open.end == line => open.end = line.saturating_add(1),
                _ => ranges.push(line..line.saturating_add(1)),
            }
        }
        self.reading.submit(ranges)
    }
    fn bookmark_step(&self, forward: bool) -> Option<usize> {
        match (self.selected, forward) {
            (Some(selected), true) => self
                .bookmarks
                .range(selected.saturating_add(1)..)
                .next()
                .copied(),
            (Some(selected), false) => self.bookmarks.range(..selected).next_back().copied(),
            (None, true) => self.bookmarks.iter().next().copied(),
            (None, false) => self.bookmarks.iter().next_back().copied(),
        }
    }
    /// Moves the selection to `row` and scrolls the upper list to it.
    fn jump(&mut self, row: usize) {
        if row >= self.lines {
            return;
        }
        self.selected = Some(row);
        self.notice = None;
        let target = if self.bookmark_only {
            match self.bookmarks.iter().position(|&line| line == row) {
                Some(position) => position,
                None => return,
            }
        } else {
            row
        };
        self.scroll.scroll_to_item(target, ScrollStrategy::Center);
    }
    fn apply_matches(
        &mut self,
        generation: u64,
        seq: u64,
        matches: Vec<(usize, String)>,
        cut: bool,
    ) -> bool {
        if self.generation != generation || self.matches_seq != seq {
            return false;
        }
        self.matches = matches;
        self.matches_cut = cut;
        self.matches_scanning = false;
        self.matches_scroll = UniformListScrollHandle::new();
        true
    }
    fn resume(&mut self) -> bool {
        let Some(range) = self.visible.clone() else {
            return false;
        };
        self.request(range)
    }
    fn apply_find(&mut self, generation: u64, result: Found) -> bool {
        if self.generation != generation {
            return false;
        }
        match result {
            Ok(Some(row)) => {
                self.selected = Some(row);
                self.notice = None;
                self.scroll.scroll_to_item(row, ScrollStrategy::Center);
            }
            Ok(None) => self.notice = Some(Notice::NoMore),
            Err(failure) => self.failure = Some(failure.into()),
        }
        true
    }
    fn apply_refresh(&mut self, generation: u64, run: u64, outcome: Refresh) -> Option<bool> {
        if self.generation != generation {
            return None;
        }
        let (growth, total, format) = match outcome {
            Ok(change) => change,
            Err(failure) => {
                self.failure = Some(failure.into());
                return Some(false);
            }
        };
        let failed = self.failure.take().is_some();
        match growth {
            Growth::Same => {
                if failed {
                    Some(self.resume())
                } else {
                    None
                }
            }
            Growth::Added(added) => {
                let old_total = self.lines;
                let target = if self.follow && self.follow_run == run {
                    follow_target(self.visible.as_ref(), old_total, added)
                } else {
                    None
                };
                let last = old_total.checked_sub(1);
                if let Some(last) = last {
                    self.rows.remove(&last);
                }
                self.lines = old_total.saturating_add(added);
                if let Some(target) = target {
                    self.scroll.scroll_to_item(target, ScrollStrategy::Bottom);
                    self.visible = Some(target..target.saturating_add(1));
                }
                let reread = last.is_some_and(|last| {
                    self.visible
                        .as_ref()
                        .is_some_and(|range| range.contains(&last))
                });
                Some((failed || reread) && self.resume())
            }
            Growth::Replaced => {
                self.lines = total;
                self.cut = self
                    .index
                    .as_ref()
                    .and_then(|index| index.lock().ok())
                    .is_some_and(|index| index.cut());
                self.format = format;
                self.rows.clear();
                self.selected = None;
                self.bookmarks.clear();
                self.bookmark_only = false;
                self.matches.clear();
                self.matches_cut = false;
                self.matches_scanning = false;
                self.notice = Some(Notice::Replaced);
                self.generation = self.generation.wrapping_add(1);
                self.reading = RequestQueue::default();
                Some(self.resume())
            }
        }
    }
}
fn toggle_highlighter(list: &mut Vec<Highlighter>, item: Highlighter) {
    if let Some(position) = list.iter().position(|kept| *kept == item) {
        list.remove(position);
    } else {
        list.push(item);
    }
}

fn text_background<T: Send + 'static>(
    cx: &mut Context<Desktop>,
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl FnOnce(&mut Desktop, T, &mut Context<Desktop>) + 'static,
) {
    let task = cx.background_executor().spawn(async move { work() });
    cx.spawn(async move |this, cx| {
        let value = task.await;
        let _ = this.update(cx, |this, cx| apply(this, value, cx));
    })
    .detach();
}
impl Desktop {
    pub(in crate::frontend) fn text_action(
        &mut self,
        action: TextAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            TextAction::Entries => self.text_entries(cx),
            TextAction::Open(path) => self.text_open(path, cx),
            TextAction::Close => {
                self.logs.text.close();
                cx.notify();
            }
            TextAction::Select(row) => {
                let state = &mut self.logs.text;
                state.selected = row.filter(|&row| row < state.lines);
                cx.notify();
            }
            TextAction::Move(by) => {
                let state = &mut self.logs.text;
                state.selected = super::model::step(state.lines, state.selected, by);
                if let Some(row) = state.selected {
                    state.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                }
                cx.notify();
            }
            TextAction::Find { problem, forward } => self.text_find(problem, forward, cx),
            TextAction::Follow(on) => self.text_follow(on, cx),
            TextAction::Copy => self.text_copy(window, cx),
            TextAction::Jump(row) => {
                self.logs.text.jump(row);
                cx.notify();
            }
            TextAction::MatchesCollapsed(collapsed) => {
                self.logs.text.matches_collapsed = collapsed;
                cx.notify();
            }
            TextAction::Bookmark(row) => {
                let state = &mut self.logs.text;
                if let Some(line) = row.or(state.selected).filter(|&line| line < state.lines) {
                    if !state.bookmarks.remove(&line) {
                        state.bookmarks.insert(line);
                    }
                }
                cx.notify();
            }
            TextAction::BookmarkStep { forward } => {
                if let Some(row) = self.logs.text.bookmark_step(forward) {
                    self.logs.text.jump(row);
                    cx.notify();
                }
            }
            TextAction::BookmarkOnly(on) => {
                let state = &mut self.logs.text;
                state.bookmark_only = on;
                state.scroll = UniformListScrollHandle::new();
                state.visible = None;
                cx.notify();
            }
            TextAction::HighlightersOpen(on) => {
                if on && !self.forms.contains_key("logsTextHighlighter") {
                    self.form("logsTextHighlighter", "", window, cx);
                }
                self.logs.text.highlighters_open = on;
                cx.notify();
            }
            TextAction::ToggleErrorHighlighter => {
                toggle_highlighter(&mut self.logs.text.highlighters, Highlighter::Error);
                cx.notify();
            }
            TextAction::ToggleWarningHighlighter => {
                toggle_highlighter(&mut self.logs.text.highlighters, Highlighter::Warning);
                cx.notify();
            }
            TextAction::AddHighlighter => {
                let pattern = self
                    .forms
                    .get("logsTextHighlighter")
                    .map(|input| input.read(cx).value().trim().to_owned())
                    .unwrap_or_default();
                if !pattern.is_empty() {
                    let highlighters = &mut self.logs.text.highlighters;
                    let custom = highlighters
                        .iter()
                        .filter(|item| matches!(item, Highlighter::Keyword { .. }))
                        .count();
                    let duplicate = highlighters.iter().any(|item| {
                        matches!(item, Highlighter::Keyword { pattern: kept, .. }
                            if kept.eq_ignore_ascii_case(&pattern))
                    });
                    if !duplicate && custom < HIGHLIGHTER_LIMIT {
                        let color = (custom as u8) % HIGHLIGHTER_COLORS;
                        highlighters.push(Highlighter::Keyword { pattern, color });
                        if let Some(input) = self.forms.get("logsTextHighlighter").cloned() {
                            input.update(cx, |state, cx| state.set_value("", window, cx));
                        }
                    }
                }
                cx.notify();
            }
            TextAction::RemoveHighlighter(index) => {
                if index < self.logs.text.highlighters.len() {
                    self.logs.text.highlighters.remove(index);
                }
                cx.notify();
            }
        }
    }
    /// Scans the open text log for the current search term in the background
    /// so the bottom split list can show every matching line.
    pub(in crate::frontend) fn text_matches_start(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.logs.text;
        state.matches_seq = state.matches_seq.wrapping_add(1);
        let seq = state.matches_seq;
        state.matches_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        state.matches_cancel = cancel.clone();
        let query = self.query.clone();
        let Some(index) = state.index.clone().filter(|_| !query.is_empty()) else {
            state.matches.clear();
            state.matches_scanning = false;
            state.matches_cut = false;
            cx.notify();
            return;
        };
        let generation = state.generation;
        state.matches_scanning = true;
        state.matches_cut = false;
        cx.notify();
        text_background(
            cx,
            move || {
                let mut matches = Vec::new();
                let result = {
                    let guard = index.lock().map_err(|_| files::Access::Unreadable);
                    match guard {
                        Ok(guard) => {
                            search::find_all(&guard, &query, MATCH_LIMIT, &cancel, |line, text| {
                                matches.push((line, text.to_owned()));
                            })
                            .map_err(io_access)
                            .map(|_| matches)
                        }
                        Err(failure) => Err(failure),
                    }
                };
                let cut = result
                    .as_ref()
                    .is_ok_and(|matches| matches.len() >= MATCH_LIMIT);
                (result, cut)
            },
            move |this, (result, cut), cx| {
                if this.logs.text.generation != generation {
                    return;
                }
                match result {
                    Ok(matches) => {
                        if this.logs.text.apply_matches(generation, seq, matches, cut) {
                            cx.notify();
                        }
                    }
                    Err(failure) => {
                        if this.logs.text.matches_seq == seq {
                            this.logs.text.matches_scanning = false;
                            this.logs.text.matches.clear();
                            this.logs.text.failure = Some(failure.into());
                            cx.notify();
                        }
                    }
                }
            },
        );
    }
    pub(in crate::frontend) fn text_visible(
        &mut self,
        range: Span,
        bookmark_only: bool,
        cx: &mut Context<Self>,
    ) {
        let read = if bookmark_only {
            self.logs.text.request_bookmarks(range)
        } else {
            self.logs.text.request(range)
        };
        if read {
            self.text_read(cx);
        }
    }
    fn text_entries(&mut self, cx: &mut Context<Self>) {
        self.logs.text.busy = true;
        let generation = self.logs.text.generation;
        cx.notify();
        text_background(
            cx,
            move || {
                files::windows_dir()
                    .map(|windows| files::list(&windows))
                    .unwrap_or_default()
            },
            move |this, entries, cx| {
                if this.logs.text.generation != generation {
                    return;
                }
                this.logs.text.entries = entries;
                this.logs.text.busy = false;
                cx.notify();
            },
        );
    }
    pub(in crate::frontend) fn text_open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (generation, cancel) = self.logs.text.begin_open(path.clone());
        text_background(
            cx,
            move || open_file(&path, &cancel),
            move |this, result, cx| {
                if this.logs.text.apply_open(generation, result) {
                    this.text_matches_start(cx);
                    cx.notify();
                }
            },
        );
        cx.notify();
    }
    fn text_find(&mut self, problem: bool, forward: bool, cx: &mut Context<Self>) {
        let Some(index) = self.logs.text.index.clone() else {
            return;
        };
        let query = self.query.clone();
        if !problem && query.is_empty() {
            return;
        }
        let format = self.logs.text.format.unwrap_or(Format::Plain);
        let from = self.logs.text.selected;
        let generation = self.logs.text.generation;
        let cancel = self.logs.text.cancel.clone();
        text_background(
            cx,
            move || find_line(&index, format, from, forward, &query, problem, &cancel),
            move |this, result, cx| {
                if this.logs.text.apply_find(generation, result) {
                    cx.notify();
                }
            },
        );
    }
    fn text_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.logs.text.selected else {
            return;
        };
        let Some(text) = self.logs.text.rows.get(&row).cloned() else {
            return;
        };
        self.act(Action::Copy(text, COPY_WHAT), window, cx);
    }
    fn text_follow(&mut self, on: bool, cx: &mut Context<Self>) {
        let state = &mut self.logs.text;
        state.follow_run = state.follow_run.wrapping_add(1);
        let run = state.follow_run;
        state.follow = on && state.index.is_some();
        let cancel = state.cancel.clone();
        let index = state.index.clone().filter(|_| state.follow);
        cx.notify();
        let Some(index) = index else {
            return;
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FOLLOW_EVERY).await;
                let current = this.update(cx, |this, _| {
                    let state = &this.logs.text;
                    (state.follow && state.follow_run == run).then_some(state.generation)
                });
                let Ok(Some(generation)) = current else {
                    return;
                };
                let (index, cancel) = (index.clone(), cancel.clone());
                let outcome = cx
                    .background_executor()
                    .spawn(async move { refresh_index(&index, &cancel) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(read) = this.logs.text.apply_refresh(generation, run, outcome) {
                        cx.notify();
                        if read {
                            this.text_read(cx);
                        }
                    }
                });
            }
        })
        .detach();
    }
    fn text_read(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.logs.text.reading.active.clone() else {
            return;
        };
        let Some(index) = self.logs.text.index.clone() else {
            return;
        };
        let generation = self.logs.text.generation;
        text_background(
            cx,
            move || read_lines(&index, &request),
            move |this, result, cx| {
                if !this.logs.text.apply_lines(generation, result) {
                    return;
                }
                cx.notify();
                if this.logs.text.reading.active.is_some() {
                    this.text_read(cx);
                }
            },
        );
    }
}
#[cfg(test)]
mod tests {
    use super::super::model::step;
    use super::{
        MOST_ROWS, NEAR, RequestQueue, TextState, follow_target, install_rows, looks_binary,
        missing, open_file, refresh_index, remember_recent,
    };
    use goodgood_core::text_log::files::Access;
    use goodgood_core::text_log::index::Growth;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn opened(content: &str) -> (TextState, u64, PathBuf) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "gg-text-{}-{}.log",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, content).unwrap();
        let mut state = TextState::default();
        let (generation, cancel) = state.begin_open(path.clone());
        assert!(state.apply_open(generation, open_file(&path, &cancel)));
        (state, generation, path)
    }
    #[test]
    fn failed_read_waits_for_refresh_before_reading_again() {
        let (mut state, generation, path) = opened("a\nb\n");
        assert!(state.apply_lines(generation, Err(Access::Unreadable)) && state.failure.is_some());
        assert!(!state.request(0..2) && state.reading.active.is_none());
        let read = state.apply_refresh(generation, 0, Ok((Growth::Same, 2, None)));
        assert_eq!(read, Some(true));
        assert!(
            state.failure.is_none() && state.reading.active == Some(missing(0..2, 2, &state.rows))
        );
        assert!(state.apply_lines(generation, Err(Access::Unreadable)));
        let (next, cancel) = state.begin_open(path.clone());
        assert!(state.apply_open(next, open_file(&path, &cancel)) && state.request(0..2));
        assert_eq!(state.reading.active, Some(missing(0..2, 2, &state.rows)));
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn results_from_another_generation_are_discarded() {
        let mut state = TextState::default();
        let first = state.generation;
        let (next, _) = state.begin_open(PathBuf::from("first.log"));
        assert_ne!(first, next);
        assert!(!state.apply_lines(first, Ok(vec![(1, "old".into())])));
        assert!(state.rows.is_empty());
        assert!(state.apply_lines(next, Ok(vec![(1, "new".into())])));
        assert_eq!(state.rows.get(&1).map(String::as_str), Some("new"));
    }
    #[test]
    fn stored_rows_drop_the_farthest_when_capped() {
        let mut rows: HashMap<usize, String> = HashMap::new();
        let lines: Vec<(usize, String)> =
            (0..=MOST_ROWS).map(|line| (line, String::new())).collect();
        install_rows(&mut rows, lines, 0..1);
        assert_eq!(rows.len(), MOST_ROWS);
        assert!(rows.contains_key(&0) && !rows.contains_key(&MOST_ROWS));
        let mut rows: HashMap<usize, String> = HashMap::new();
        let last = MOST_ROWS + 100;
        let lines: Vec<(usize, String)> = (0..=last).map(|line| (line, String::new())).collect();
        install_rows(&mut rows, lines, last..last + 1);
        assert_eq!(rows.len(), MOST_ROWS);
        assert!(rows.contains_key(&last) && !rows.contains_key(&0));
    }
    #[test]
    fn only_missing_lines_within_the_margin_are_requested() {
        let mut rows: HashMap<usize, String> = HashMap::new();
        assert_eq!(missing(300..310, 1000, &rows), vec![300 - NEAR..310 + NEAR]);
        rows.insert(105, String::new());
        assert_eq!(missing(300..310, 1000, &rows), vec![100..105, 106..510]);
        for line in 100..510 {
            rows.insert(line, String::new());
        }
        assert!(missing(300..310, 1000, &rows).is_empty());
        let empty = HashMap::new();
        assert_eq!(missing(990..1000, 1000, &empty), vec![790..1000]);
        assert!(missing(0..10, 0, &empty).is_empty());
        assert!(missing(10..20, 5, &empty).is_empty());
    }
    #[test]
    fn only_the_last_request_waits_while_one_is_reading() {
        let request = |start| std::iter::once(start..start + 1).collect::<Vec<_>>();
        let mut queue = RequestQueue::default();
        assert!(queue.submit(request(0)));
        assert!(!queue.submit(request(1)));
        assert!(!queue.submit(request(2)));
        assert_eq!(queue.active, Some(request(0)));
        assert_eq!(queue.queued, Some(request(2)));
        queue.finish();
        assert_eq!(queue.active, Some(request(2)));
        assert!(queue.queued.is_none());
        assert!(!queue.submit(Vec::new()));
        queue.finish();
        assert!(queue.active.is_none());
    }
    #[test]
    fn follow_scrolls_only_from_the_bottom() {
        assert_eq!(follow_target(Some(&(80..100)), 100, 5), Some(104));
        assert_eq!(follow_target(Some(&(80..99)), 100, 5), None);
        assert_eq!(follow_target(Some(&(80..100)), 100, 0), None);
        assert_eq!(follow_target(None, 0, 3), Some(2));
        assert_eq!(follow_target(None, 100, 3), None);
    }
    #[test]
    fn selection_move_stops_at_the_ends() {
        assert_eq!(step(0, None, 1), None);
        assert_eq!(step(0, None, -1), None);
        assert_eq!(step(3, None, 1), Some(0));
        assert_eq!(step(3, None, -1), Some(2));
        assert_eq!(step(3, Some(0), -1), Some(0));
        assert_eq!(step(3, Some(2), 1), Some(2));
        assert_eq!(step(3, Some(0), 1), Some(1));
        assert_eq!(step(3, Some(2), -1), Some(1));
    }
    #[test]
    fn added_content_drops_and_rereads_the_old_last_line_when_visible() {
        let (mut state, generation, path) = opened("a\nb\n");
        state.rows = [(0, "a".into()), (1, "b".into())].into_iter().collect();
        assert!(!state.request(0..2));
        let read = state.apply_refresh(generation, 0, Ok((Growth::Added(0), 2, None)));
        assert!(read == Some(true) && !state.rows.contains_key(&1));
        assert_eq!(state.reading.active, Some(missing(0..2, 2, &state.rows)));
        state.reading = RequestQueue::default();
        state.rows.insert(1, "b".into());
        state.visible = Some(0..1);
        let read = state.apply_refresh(generation, 0, Ok((Growth::Added(0), 2, None)));
        assert_eq!(read, Some(false));
        assert!(!state.rows.contains_key(&1) && state.reading.active.is_none());
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn replaced_refresh_restores_the_detected_format() {
        let (mut state, generation, path) = opened("first\nsecond\n");
        std::fs::write(&path, "third\n").unwrap();
        let index = state.index.clone().unwrap();
        let cancel = state.cancel.clone();
        let (growth, total, format) = refresh_index(&index, &cancel).unwrap();
        assert!(matches!(&growth, Growth::Replaced) && total == 1 && format.is_some());
        let read = state.apply_refresh(generation, 0, Ok((growth, total, format)));
        assert_eq!(read, Some(false));
        assert!(state.format.is_some());
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn requested_window_stays_under_the_row_cap_while_reading() {
        let visible = 10_000..10_040;
        assert!(visible.len() + 2 * NEAR < MOST_ROWS);
        let total = 50_000;
        let mut rows: HashMap<usize, String> =
            (0..MOST_ROWS).map(|line| (line, String::new())).collect();
        let request = missing(visible.clone(), total, &rows);
        let mut queue = RequestQueue::default();
        assert!(queue.submit(request.clone()) && !queue.submit(request.clone()));
        assert_eq!(queue.active, Some(request.clone()));
        let lines: Vec<(usize, String)> = request
            .iter()
            .flat_map(|range| range.clone().map(|line| (line, String::new())))
            .collect();
        assert!(lines.len() < MOST_ROWS);
        install_rows(&mut rows, lines, visible.clone());
        assert!(missing(visible, total, &rows).is_empty());
        assert_eq!(rows.len(), MOST_ROWS);
    }
    #[test]
    fn recent_files_keep_five_newest_without_duplicates() {
        let mut recent = Vec::new();
        for index in 0..6 {
            remember_recent(&mut recent, PathBuf::from(format!("log{index}.txt")));
        }
        let names: Vec<_> = recent
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["log5.txt", "log4.txt", "log3.txt", "log2.txt", "log1.txt"]
        );
        remember_recent(&mut recent, PathBuf::from("log3.txt"));
        assert_eq!(recent.len(), 5);
        assert_eq!(
            recent.first().map(PathBuf::as_path),
            Some(Path::new("log3.txt"))
        );
        assert_eq!(
            recent
                .iter()
                .filter(|path| path.as_path() == Path::new("log3.txt"))
                .count(),
            1
        );
    }
    #[test]
    fn binary_detection_treats_utf16_as_text() {
        assert!(!looks_binary(b"plain text\n"));
        assert!(!looks_binary(b""));
        assert!(looks_binary(b"header\0payload"));
        assert!(!looks_binary(&[0xFF, 0xFE, b'a', 0, b'\n', 0]));
        assert!(!looks_binary(&[0xFE, 0xFF, 0, b'a', 0, b'\n']));
        assert!(looks_binary(&[0xEF, 0xBB, 0xBF, b'a', 0]));
    }
    #[test]
    fn bookmarks_step_and_request_only_bookmarked_lines() {
        let (mut state, generation, path) = opened("a\nb\nc\nd\n");
        state.bookmarks.extend([0, 3]);
        assert_eq!(state.bookmark_step(true), Some(0));
        assert_eq!(state.bookmark_step(false), Some(3));
        state.selected = Some(0);
        assert_eq!(state.bookmark_step(true), Some(3));
        assert_eq!(state.bookmark_step(false), None);
        state.selected = Some(2);
        assert_eq!(state.bookmark_step(true), Some(3));
        assert_eq!(state.bookmark_step(false), Some(0));
        assert!(state.request_bookmarks(0..2));
        assert_eq!(state.reading.active, Some(vec![0..1, 3..4]));
        assert!(state.apply_lines(generation, Ok(vec![(0, "a".into()), (3, "d".into())])));
        assert!(!state.request_bookmarks(0..2));
        state.bookmark_only = true;
        state.jump(3);
        assert_eq!(state.selected, Some(3));
        assert!(state.apply_matches(generation, state.matches_seq, vec![(0, "a".into())], false));
        assert_eq!(state.matches.len(), 1);
        assert!(!state.apply_matches(generation, state.matches_seq.wrapping_sub(1), vec![], false));
        let _ = std::fs::remove_file(path);
    }
}
