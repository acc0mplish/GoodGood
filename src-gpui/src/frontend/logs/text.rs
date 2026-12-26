//! State and reading for the text log view.
#![allow(dead_code)] // The page view uses these as it is built.
use super::super::{Action, Desktop};
use goodgood_core::text_log::files;
use goodgood_core::text_log::index::{Growth, Index};
use goodgood_core::text_log::line::{self, Format};
use goodgood_core::text_log::search;
use gpui_kit::*;
use std::collections::HashMap;
use std::io::ErrorKind;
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
type Opened = Result<(Index, Format, usize), files::Access>;
type ReadyLines = Result<Vec<(usize, String)>, files::Access>;
type Found = Result<Option<usize>, files::Access>;
type Refresh = Result<(Growth, usize), files::Access>;
#[derive(Default)]
pub(in crate::frontend) struct TextState {
    pub(in crate::frontend) entries: Vec<files::Entry>,
    pub(in crate::frontend) path: Option<PathBuf>,
    index: Option<Arc<Mutex<Index>>>,
    pub(in crate::frontend) format: Option<Format>,
    pub(in crate::frontend) rows: Rows,
    pub(in crate::frontend) lines: usize,
    pub(in crate::frontend) selected: Option<usize>,
    pub(in crate::frontend) follow: bool,
    follow_run: u64,
    pub(in crate::frontend) busy: bool,
    pub(in crate::frontend) failure: Option<files::Access>,
    pub(in crate::frontend) notice: Option<Notice>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    pub(in crate::frontend) scroll: UniformListScrollHandle,
    reading: RequestQueue,
    visible: Option<Span>,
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
fn io_access(error: std::io::Error) -> files::Access {
    match error.kind() {
        ErrorKind::PermissionDenied => files::Access::Denied,
        ErrorKind::NotFound => files::Access::Missing,
        _ => files::Access::Unreadable,
    }
}
fn open_file(path: &Path, cancel: &AtomicBool) -> Opened {
    let index = Index::open(path, cancel).map_err(io_access)?;
    let head = index.lines(0..FORMAT_LINES).map_err(io_access)?;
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
    Ok((growth, guard.len()))
}
impl TextState {
    fn reset(&mut self, path: Option<PathBuf>, busy: bool) {
        self.path = path;
        self.index = None;
        self.format = None;
        self.rows.clear();
        self.lines = 0;
        self.selected = None;
        self.follow = false;
        self.busy = busy;
        self.failure = None;
        self.notice = None;
        self.reading = RequestQueue::default();
        self.visible = None;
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
    fn close(&mut self) {
        let _ = self.advance(None, false);
    }
    fn apply_open(&mut self, generation: u64, result: Opened) -> bool {
        if self.generation != generation {
            return false;
        }
        match result {
            Ok((index, format, lines)) => {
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
            }
            Err(failure) => self.failure = Some(failure),
        }
        self.reading.finish();
        true
    }
    fn request(&mut self, range: Span) -> bool {
        self.visible = Some(range.clone());
        if self.index.is_none() {
            return false;
        }
        self.reading.submit(missing(range, self.lines, &self.rows))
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
            Err(failure) => self.failure = Some(failure),
        }
        true
    }
    fn apply_refresh(&mut self, generation: u64, run: u64, outcome: Refresh) -> Option<bool> {
        if self.generation != generation {
            return None;
        }
        let (growth, total) = match outcome {
            Ok(change) => change,
            Err(failure) => {
                self.failure = Some(failure);
                return Some(false);
            }
        };
        let failed = self.failure.take().is_some();
        match growth {
            Growth::Same => failed.then_some(false),
            Growth::Added(added) => {
                let old_total = self.lines;
                let target = if self.follow && self.follow_run == run {
                    follow_target(self.visible.as_ref(), old_total, added)
                } else {
                    None
                };
                self.lines = old_total.saturating_add(added);
                if let Some(target) = target {
                    self.scroll.scroll_to_item(target, ScrollStrategy::Bottom);
                    self.visible = Some(target..target.saturating_add(1));
                }
                Some(false)
            }
            Growth::Replaced => {
                self.lines = total;
                self.format = None;
                self.rows.clear();
                self.selected = None;
                self.notice = Some(Notice::Replaced);
                self.generation = self.generation.wrapping_add(1);
                self.reading = RequestQueue::default();
                if let Some(range) = self.visible.clone() {
                    let _ = self.reading.submit(missing(range, self.lines, &self.rows));
                }
                Some(self.reading.active.is_some())
            }
        }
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
                cx.notify();
            }
            TextAction::Find { problem, forward } => self.text_find(problem, forward, cx),
            TextAction::Follow(on) => self.text_follow(on, cx),
            TextAction::Copy => self.text_copy(window, cx),
        }
    }
    pub(in crate::frontend) fn text_visible(&mut self, range: Span, cx: &mut Context<Self>) {
        if self.logs.text.request(range) {
            self.text_read(cx);
        }
    }
    fn text_entries(&mut self, cx: &mut Context<Self>) {
        let generation = self.logs.text.generation;
        text_background(
            cx,
            move || {
                files::windows_dir()
                    .map(|windows| files::list(&windows))
                    .unwrap_or_default()
            },
            move |this, entries, cx| {
                if this.logs.text.generation == generation {
                    this.logs.text.entries = entries;
                    cx.notify();
                }
            },
        );
    }
    fn text_open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (generation, cancel) = self.logs.text.begin_open(path.clone());
        text_background(
            cx,
            move || open_file(&path, &cancel),
            move |this, result, cx| {
                if this.logs.text.apply_open(generation, result) {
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
    use super::{MOST_ROWS, NEAR, RequestQueue, TextState, follow_target, install_rows, missing};
    use std::collections::HashMap;
    use std::path::PathBuf;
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
}
