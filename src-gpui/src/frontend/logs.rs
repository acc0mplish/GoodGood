//! The logs page: what it has read and what its controls do.
use super::*;
use crate::admin::LogPeriod;
use goodgood_core::event_log::detail::{Detail, Key};
use goodgood_core::event_log::messages::{Answer, Messages};
use goodgood_core::event_log::related::Related;
use goodgood_core::event_log::{
    Audit, Event, Failure, Filter, Level, Source, filter::xpath, known, reader,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
pub(in crate::frontend) mod filter;
mod io;
pub(in crate::frontend) mod key;
pub(in crate::frontend) mod live;
pub(in crate::frontend) mod model;
pub(in crate::frontend) mod search;
pub(in crate::frontend) mod text;
const THROTTLE: Duration = Duration::from_millis(250);
const WAIT: Duration = Duration::from_secs(1);
const MOST_TEXTS: usize = 4_000;
pub(super) const DEFAULT_CHANNELS: [&str; 2] = ["System", "Application"];
#[allow(dead_code)] // The page view issues these actions.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum LogsAction {
    View(model::View),
    Sort(model::SortColumn),
    Period(model::Period),
    Channels(Vec<String>),
    AllChannels,
    AllLevels,
    Refresh,
    Cancel,
    Older,
    Level(Level),
    Audit(Audit),
    Only(model::Tag),
    RemoveTag(usize),
    Clear,
    Related(String, Related),
    Zoom(Option<(i64, i64)>),
    Select(Option<usize>),
    Move(isize),
    NextError(bool),
    OpenGroup(usize),
    Tab(Tab),
    Reveal,
    Live(bool),
    JumpTop,
    FindBodies,
    CancelFind,
    KeyTopic(known::Topic),
    KeyRecent(usize),
    Elevate(bool),
    TextOpen,
    OpenFile,
    CloseFile,
    SaveCsv,
    SaveEvtx,
    OpenFilter,
    FilterProvider(String),
    FilterApply,
    FilterClose,
    OtherOpen,
    OtherClose,
    OtherPick(String),
    OtherConfirm,
    Around(i64),
    /// Back to the page or main view an item view was opened from.
    Back,
    HelpPick(filter::HelpChoice),
    /// How event times are displayed.
    Zone(model::LogZone),
    PresetSave,
    PresetApply(String),
    PresetDelete(String),
}
#[allow(dead_code)] // The page view chooses a tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Summary,
    Original,
    Xml,
}
enum Message {
    Batch(usize, Vec<Event>),
    Done(String, reader::Outcome),
    Failed(String, Failure),
    Key(key::Summary),
}
enum Signal {
    Answer(Key, Answer),
    Wake,
}
struct SearchSignal {
    session: u64,
    key: Key,
    answer: Answer,
}
/// One wait of the answer loop: a message, the check timer, or a closed channel.
enum Waited {
    Signal(Signal),
    Tick,
    Closed,
}
impl Waited {
    fn from_signal(signal: Option<Signal>) -> Self {
        match signal {
            Some(signal) => Self::Signal(signal),
            None => Self::Closed,
        }
    }
    /// A closed channel finishes the loop, waiting or not.
    fn ends(&self) -> bool {
        matches!(self, Self::Closed)
    }
}
/// A key view without a summary loads while reading and fails once its channel closes.
pub(in crate::frontend) fn key_loading(reading: bool) -> bool {
    reading
}
/// Whether the key view shows a failure instead of the loading mark.
pub(in crate::frontend) fn key_failed(reading: bool, has_summary: bool) -> bool {
    !has_summary && !key_loading(reading)
}
/// The preference that shows the logs page; on until turned off.
pub(super) const LOGS_PREFERENCE: &str = "logs.page";
pub(in crate::frontend) type ChannelCache = RefCell<Option<(String, Arc<Vec<String>>)>>;
/// The filters and source choices that a page view keeps across view switches.
#[derive(Clone, Debug, PartialEq)]
struct PageFilters {
    view: model::View,
    conditions: model::Conditions,
    channels: Vec<String>,
    all_channels: bool,
    period: model::Period,
}
/// The page filters before an item was opened and the filters it opened with.
#[derive(Clone, Debug)]
struct ItemReturn {
    before: PageFilters,
    opened: PageFilters,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FilterChange {
    conditions: bool,
    sources: bool,
    query: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::frontend) struct MainViewEffect {
    pub(in crate::frontend) start: bool,
    pub(in crate::frontend) recompute: bool,
    pub(in crate::frontend) sync_range: bool,
    pub(in crate::frontend) query_changed: bool,
}
pub(in crate::frontend) struct LogsState {
    pub(in crate::frontend) view: model::View,
    pub(in crate::frontend) period: model::Period,
    pub(in crate::frontend) groups_sort: model::Sort,
    pub(in crate::frontend) all_sort: model::Sort,
    pub(in crate::frontend) channels: Vec<String>,
    /// The channel list is every readable log of this computer, shown as 전체.
    pub(in crate::frontend) all_channels: bool,
    pub(in crate::frontend) conditions: model::Conditions,
    pub(in crate::frontend) file: Option<PathBuf>,
    /// Every opened `.evtx` file; `file` is the first of them while open.
    pub(in crate::frontend) files: Vec<PathBuf>,
    /// How event times are shown (`LogZone`).
    pub(in crate::frontend) zone: model::LogZone,
    /// Saved filter presets from the preferences, conditions only.
    pub(in crate::frontend) presets: Vec<model::Preset>,
    pub(in crate::frontend) preset_error: Option<&'static str>,
    pub(in crate::frontend) saved: Option<model::SavedView>,
    pub(in crate::frontend) events: Arc<Vec<Event>>,
    pub(in crate::frontend) shown: Arc<model::Shown>,
    pub(in crate::frontend) range: (Option<i64>, i64),
    pub(in crate::frontend) latest: Option<i64>,
    pub(in crate::frontend) more: bool,
    pub(in crate::frontend) failures: Vec<(String, Failure)>,
    /// Whether the folded list of unread channels on the all-channels filter is open.
    pub(in crate::frontend) failures_open: bool,
    pub(in crate::frontend) live_failures: Vec<(String, Failure)>,
    pub(in crate::frontend) reading: bool,
    pub(in crate::frontend) partial: bool,
    pub(in crate::frontend) oldest: Option<key::OldestList>,
    pub(in crate::frontend) selected: Option<usize>,
    pub(in crate::frontend) tab: Tab,
    pub(in crate::frontend) revealed: Option<Key>,
    pub(in crate::frontend) texts: HashMap<Key, Option<String>>,
    pub(in crate::frontend) detail: Option<(Key, Result<Detail, Failure>)>,
    pub(in crate::frontend) key_summary: Option<key::Summary>,
    pub(in crate::frontend) scroll: UniformListScrollHandle,
    pub(in crate::frontend) generation: u64,
    oldest_seq: u64,
    pub(in crate::frontend) cancel: Arc<AtomicBool>,
    pub(in crate::frontend) messages: Option<Messages>,
    pub(in crate::frontend) live: live::LiveState,
    pub(in crate::frontend) search: search::SearchState,
    pub(in crate::frontend) older: bool,
    pending: HashSet<Key>,
    pending_full: Option<Key>,
    wake: Option<smol::channel::Sender<Signal>>,
    session: u64,
    last_range: Option<(usize, usize)>,
    pending_select: Option<(String, u64)>,
    compute: u64,
    next_events: Option<Arc<Vec<Event>>>,
    pub(in crate::frontend) text_open: bool,
    #[allow(dead_code)] // The text view keeps its state here.
    pub(in crate::frontend) text: text::TextState,
    pub(in crate::frontend) filter_open: bool,
    pub(in crate::frontend) filter_providers: Vec<String>,
    pub(in crate::frontend) filter_provider_choices: Vec<(String, usize)>,
    pub(in crate::frontend) filter_errors: [Option<&'static str>; 3],
    pub(in crate::frontend) filter_return: Option<FocusHandle>,
    pub(in crate::frontend) help_closed: bool,
    pub(in crate::frontend) help_selected: Option<usize>,
    pub(in crate::frontend) help_focus: bool,
    pub(in crate::frontend) available_channels: Option<Vec<String>>,
    pub(in crate::frontend) other_open: bool,
    pub(in crate::frontend) other_return: Option<FocusHandle>,
    pub(in crate::frontend) other_picked: Vec<String>,
    pub(in crate::frontend) other_scroll: UniformListScrollHandle,
    pub(in crate::frontend) other_selected: Option<usize>,
    pub(in crate::frontend) other_input: Option<Subscription>,
    pub(in crate::frontend) other_filtered: ChannelCache,
    item_return: Option<ItemReturn>,
    /// The page the related logs came from, when they were opened from one.
    pub(in crate::frontend) return_page: Option<String>,
}
impl Default for LogsState {
    fn default() -> Self {
        Self {
            view: model::View::Key,
            period: model::Period::Week,
            groups_sort: model::Sort::for_groups(),
            all_sort: model::Sort::for_all(),
            channels: DEFAULT_CHANNELS.iter().map(|name| (*name).into()).collect(),
            all_channels: false,
            conditions: model::Conditions::default(),
            file: None,
            files: Vec::new(),
            zone: model::LogZone::Local,
            presets: Vec::new(),
            preset_error: None,
            saved: None,
            events: Arc::new(Vec::new()),
            shown: Arc::new(model::Shown::default()),
            range: (None, 0),
            latest: None,
            more: false,
            failures: Vec::new(),
            failures_open: false,
            live_failures: Vec::new(),
            reading: false,
            partial: false,
            oldest: None,
            selected: None,
            tab: Tab::default(),
            revealed: None,
            texts: HashMap::new(),
            detail: None,
            key_summary: None,
            scroll: UniformListScrollHandle::new(),
            generation: 0,
            oldest_seq: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            messages: None,
            live: live::LiveState::default(),
            search: search::SearchState::default(),
            older: false,
            pending: HashSet::new(),
            pending_full: None,
            wake: None,
            session: 0,
            last_range: None,
            pending_select: None,
            compute: 0,
            next_events: None,
            text_open: false,
            text: text::TextState::default(),
            filter_open: false,
            filter_providers: Vec::new(),
            filter_provider_choices: Vec::new(),
            filter_errors: [None; 3],
            filter_return: None,
            help_closed: false,
            help_selected: None,
            help_focus: false,
            available_channels: None,
            other_open: false,
            other_return: None,
            other_picked: Vec::new(),
            other_scroll: UniformListScrollHandle::new(),
            other_selected: None,
            other_input: None,
            other_filtered: RefCell::new(None),
            item_return: None,
            return_page: None,
        }
    }
}
impl LogsState {
    fn events_to_recompute(&self) -> Arc<Vec<Event>> {
        self.next_events
            .clone()
            .unwrap_or_else(|| self.events.clone())
    }
    fn has_newer_pending(&self, events: &Arc<Vec<Event>>) -> bool {
        self.next_events
            .as_ref()
            .is_some_and(|next| !Arc::ptr_eq(next, events))
    }
    fn set_data(&mut self, events: Arc<Vec<Event>>, shown: Arc<model::Shown>) {
        let same = !self.has_newer_pending(&events);
        self.events = events;
        self.shown = shown;
        self.last_range = None;
        if same {
            self.next_events = None;
        }
    }
    fn stop_live(&mut self) {
        self.live.stop();
        self.live.failure = None;
        self.live_failures.clear();
    }
    fn stop_live_for(&mut self, action: &LogsAction) {
        if stops_live(action) {
            self.stop_live();
        }
    }
    pub(super) fn next_oldest(&mut self) -> u64 {
        self.oldest_seq = self.oldest_seq.wrapping_add(1);
        self.oldest_seq
    }
    pub(super) fn accept_oldest(&mut self, token: u64, list: key::OldestList) -> bool {
        if token != self.oldest_seq {
            return false;
        }
        self.oldest = Some(list);
        true
    }
    /// Recomputes the range from the period and ends an older view.
    pub(super) fn sync_range(&mut self, now: i64) {
        let anchor = if self.file.is_some() {
            self.latest.unwrap_or(now)
        } else {
            now
        };
        self.range = self.period.range(anchor);
        self.older = false;
    }
    fn sort(&self) -> model::Sort {
        match self.view {
            model::View::All => self.all_sort,
            model::View::Groups | model::View::Key => self.groups_sort,
        }
    }
    fn selected_event(&self) -> Option<&Event> {
        self.events
            .get(row_event_index(self.view, &self.shown, self.selected?)?)
    }
    pub(in crate::frontend) fn help_flags(&self, focused: bool) -> (bool, bool, bool, bool) {
        (self.text_open, self.filter_open, focused, self.help_closed)
    }
    fn selected_key(&self) -> Option<(Arc<str>, u64)> {
        key_at(self.view, &self.events, &self.shown, self.selected?)
    }
    fn awaiting(&self) -> bool {
        !self.pending.is_empty() || self.pending_full.is_some()
    }
    fn accept_answer(&mut self, key: Key, answer: Answer) {
        match answer {
            Answer::Text(text) => {
                self.pending.remove(&key);
                if self.texts.len() >= MOST_TEXTS {
                    self.texts.clear();
                    self.last_range = None;
                }
                self.texts.insert(key, text);
            }
            Answer::Full(result) => {
                if self.pending_full.as_ref() == Some(&key) {
                    self.pending_full = None;
                    self.detail = Some((key, result));
                }
            }
        }
    }
    fn page_filters(&self) -> PageFilters {
        PageFilters {
            view: self.view,
            conditions: self.conditions.clone(),
            channels: self.channels.clone(),
            all_channels: self.all_channels,
            period: self.period,
        }
    }
    fn set_page_filters(&mut self, filters: PageFilters) {
        self.conditions = filters.conditions;
        self.channels = filters.channels;
        self.all_channels = filters.all_channels;
        self.period = filters.period;
    }
    /// Captures the page filters before an item view replaces or narrows them.
    fn begin_item_view(&self) -> PageFilters {
        self.page_filters()
    }
    /// Remembers the filters an opened item left, keeping the first view before it.
    fn mark_item_view(&mut self, before: PageFilters) {
        let opened = self.page_filters();
        self.return_page = None;
        match &mut self.item_return {
            Some(item) => item.opened = opened,
            None => {
                self.item_return = Some(ItemReturn { before, opened });
            }
        }
    }
    fn restore_main_filters(&mut self) -> FilterChange {
        if self.file.is_some() {
            return FilterChange::default();
        }
        let Some(item) = self.item_return.take() else {
            return FilterChange::default();
        };
        let current = self.page_filters();
        if current != item.opened {
            return FilterChange::default();
        }
        let change = FilterChange {
            conditions: current.conditions != item.before.conditions,
            sources: current.channels != item.before.channels
                || current.all_channels != item.before.all_channels
                || current.period != item.before.period,
            query: current.conditions.query != item.before.conditions.query,
        };
        self.set_page_filters(item.before);
        change
    }
    /// The view an item view was opened from.
    pub(in crate::frontend) fn item_origin_view(&self) -> Option<model::View> {
        self.item_return.as_ref().map(|item| item.before.view)
    }
    /// Whether the shown view was opened from an item.
    pub(in crate::frontend) fn in_item_view(&self) -> bool {
        self.item_return.is_some()
    }
    /// Returns to a main view: closes text logs, drops opened-item filters that
    /// the user has not changed since, and clears the event detail selection.
    fn show_main_view(&mut self, view: model::View, left_file: bool) -> MainViewEffect {
        let was_text = self.text_open;
        let was_key = self.view == model::View::Key;
        if was_text {
            self.text_open = false;
            self.text.close();
        }
        let change = self.restore_main_filters();
        self.return_page = None;
        self.selected = None;
        self.detail = None;
        self.revealed = None;
        self.pending_full = None;
        self.pending_select = None;
        let changed = self.view != view;
        self.view = view;
        let key = view == model::View::Key;
        let sync_range = left_file || was_text || change.sources;
        if changed || was_text || change.conditions || change.sources {
            self.last_range = None;
        }
        let start = sync_range || was_key != key;
        let recompute = !start && change.conditions;
        MainViewEffect {
            start,
            recompute,
            sync_range,
            query_changed: change.query,
        }
    }
}
fn accept_result(generation: u64, expected: u64, compute: u64, expected_compute: u64) -> bool {
    generation == expected && compute == expected_compute
}
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}
fn key_in(file: Option<&Path>, event: &Event) -> Key {
    io::key(file, event)
}
#[cfg(test)]
fn key_of(event: &Event) -> Key {
    key_in(None, event)
}
pub(in crate::frontend) fn is_security(channel: &str) -> bool {
    channel.eq_ignore_ascii_case("Security")
}
fn security_hidden_in(file: Option<&Path>, revealed: Option<&Key>, event: &Event) -> bool {
    is_security(&event.channel) && revealed != Some(&key_in(file, event))
}
#[cfg(test)]
fn security_hidden(revealed: Option<&Key>, event: &Event) -> bool {
    security_hidden_in(None, revealed, event)
}
fn shown_text_in<'a>(
    file: Option<&Path>,
    texts: &'a HashMap<Key, Option<String>>,
    event: &Event,
    revealed: Option<&Key>,
) -> Option<&'a str> {
    let key = key_in(file, event);
    if security_hidden_in(file, revealed, event) {
        return None;
    }
    texts.get(&key)?.as_deref()
}
#[cfg(test)]
fn shown_text<'a>(
    texts: &'a HashMap<Key, Option<String>>,
    event: &Event,
    revealed: Option<&Key>,
) -> Option<&'a str> {
    shown_text_in(None, texts, event, revealed)
}
fn older_end(oldest: i64, to: i64) -> i64 {
    oldest.min(to.saturating_sub(1))
}
fn key_at(
    view: model::View,
    events: &[Event],
    shown: &model::Shown,
    row: usize,
) -> Option<(Arc<str>, u64)> {
    let event = events.get(row_event_index(view, shown, row)?)?;
    Some((event.channel.clone(), event.record))
}
fn search_names(channels: &[String]) -> HashMap<String, String> {
    const KINDS: [&str; 7] = [
        "critical",
        "error",
        "warning",
        "information",
        "verbose",
        "failure",
        "success",
    ];
    let mut names = HashMap::new();
    for kind in KINDS {
        let key = format!("logs.level.{kind}");
        names.insert(kind.to_string(), label(&key).to_lowercase());
    }
    for channel in channels {
        let key = format!("logs.channel.{channel}");
        let text = label(&key);
        let shown = if text == key { channel.clone() } else { text };
        names.insert(channel.clone(), shown.to_lowercase());
    }
    names
}
fn row_event_index(view: model::View, shown: &model::Shown, row: usize) -> Option<usize> {
    match view {
        model::View::Groups => shown.groups.get(row).map(|group| group.newest),
        model::View::All => shown.rows.get(row).copied(),
        model::View::Key => None,
    }
}
fn row_count(view: model::View, shown: &model::Shown) -> usize {
    match view {
        model::View::Groups => shown.groups.len(),
        model::View::All => shown.rows.len(),
        model::View::Key => 0,
    }
}
/// Actions that leave the file view close the file before choosing their own view.
fn closes_file(action: &LogsAction) -> bool {
    matches!(
        action,
        LogsAction::Channels(_)
            | LogsAction::AllChannels
            | LogsAction::Related(..)
            | LogsAction::KeyTopic(_)
            | LogsAction::KeyRecent(_)
            | LogsAction::TextOpen
            | LogsAction::View(model::View::Key)
    )
}
/// Actions that change what live updates would mean turn them off first.
fn stops_live(action: &LogsAction) -> bool {
    matches!(
        action,
        LogsAction::View(model::View::Key)
            | LogsAction::Period(_)
            | LogsAction::Channels(_)
            | LogsAction::AllChannels
            | LogsAction::Older
            | LogsAction::Related(..)
            | LogsAction::Zoom(Some(_))
            | LogsAction::Only(model::Tag::Zoom(..))
            | LogsAction::TextOpen
            | LogsAction::OpenFile
            | LogsAction::CloseFile
            | LogsAction::KeyTopic(_)
            | LogsAction::KeyRecent(_)
            | LogsAction::Around(_)
    )
}
fn around_target(state: &LogsState, time: i64) -> (model::View, Option<(String, u64)>) {
    if state.view != model::View::Groups {
        return (state.view, None);
    }
    let group = state.shown.groups.iter().find(|group| group.last == time);
    let key = group
        .and_then(|group| state.events.get(group.newest))
        .map(|event| (event.channel.to_string(), event.record));
    (model::View::All, key)
}
fn close_file_noop(action: &LogsAction, file: bool) -> bool {
    matches!(action, LogsAction::CloseFile) && !file
}
/// The shortest restart period that still includes a custom range's start.
fn elevate_period(period: model::Period, now: i64) -> LogPeriod {
    const DAY: i64 = 86_400_000;
    match period {
        model::Period::Day => LogPeriod::Day,
        model::Period::Week => LogPeriod::Week,
        model::Period::Month => LogPeriod::Month,
        model::Period::All => LogPeriod::All,
        model::Period::Custom(from, _) => match now.saturating_sub(from) {
            age if age <= DAY => LogPeriod::Day,
            age if age <= 7 * DAY => LogPeriod::Week,
            age if age <= 30 * DAY => LogPeriod::Month,
            _ => LogPeriod::All,
        },
    }
}
#[derive(Debug, PartialEq, Eq)]
enum TextRefresh {
    None,
    List,
    File,
}
#[derive(Debug, PartialEq, Eq)]
pub(in crate::frontend) enum F5Action {
    None,
    Refresh,
}
pub(in crate::frontend) fn f5_plan(
    page: &str,
    text_open: bool,
    file: bool,
    typing: bool,
    dialog: bool,
) -> F5Action {
    if page != "logs" || typing || dialog || (file && !text_open) {
        F5Action::None
    } else {
        F5Action::Refresh
    }
}
fn text_refresh(text_open: bool, file: bool) -> TextRefresh {
    match (text_open, file) {
        (false, _) => TextRefresh::None,
        (true, false) => TextRefresh::List,
        (true, true) => TextRefresh::File,
    }
}
fn reselect(
    view: model::View,
    events: &[Event],
    shown: &model::Shown,
    key: Option<(&str, u64)>,
) -> Option<usize> {
    let (channel, record) = key?;
    (0..row_count(view, shown)).find(|&row| {
        row_event_index(view, shown, row)
            .and_then(|index| events.get(index))
            .is_some_and(|event| &*event.channel == channel && event.record == record)
    })
}
fn wanted_keys_in(
    file: Option<&Path>,
    events: &[Event],
    rows: impl Iterator<Item = usize>,
    texts: &HashMap<Key, Option<String>>,
    revealed: Option<&Key>,
) -> Vec<Key> {
    let mut keys: Vec<Key> = Vec::new();
    for index in rows {
        let Some(event) = events.get(index) else {
            continue;
        };
        if security_hidden_in(file, revealed, event) {
            continue;
        }
        let key = key_in(file, event);
        if !texts.contains_key(&key) && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}
#[cfg(test)]
fn wanted_keys(
    events: &[Event],
    rows: impl Iterator<Item = usize>,
    texts: &HashMap<Key, Option<String>>,
) -> Vec<Key> {
    wanted_keys_in(None, events, rows, texts, None)
}
fn push_unique<T: PartialEq>(list: &mut Vec<T>, value: T) {
    if !list.contains(&value) {
        list.push(value);
    }
}
/// Records a failed live channel; true once every channel has failed.
fn live_failed(
    failures: &mut Vec<(String, Failure)>,
    channels: &[String],
    channel: String,
    failure: Failure,
) -> bool {
    if !failures.iter().any(|(name, _)| name == &channel) {
        failures.push((channel, failure));
    }
    !channels.is_empty()
        && channels
            .iter()
            .all(|wanted| failures.iter().any(|(name, _)| name == wanted))
}
fn only(conditions: &mut model::Conditions, tag: model::Tag) {
    if let model::Tag::Zoom(from, to) = tag {
        conditions.zoom = Some((from, to));
        return;
    }
    let narrow = &mut conditions.narrow;
    match tag {
        model::Tag::Id(a, b) => push_unique(&mut narrow.ids, (a, b)),
        model::Tag::WithoutId(id) => push_unique(&mut narrow.without_ids, id),
        model::Tag::Provider(name) => push_unique(&mut narrow.providers, name),
        model::Tag::WithoutProvider(name) => push_unique(&mut narrow.without_providers, name),
        model::Tag::Zoom(..) | model::Tag::Related(_) => {}
    }
}
fn read_sources(
    sources: Vec<(String, Source)>,
    query: String,
    cancel: Arc<AtomicBool>,
    sender: smol::channel::Sender<Message>,
) {
    for (index, (name, source)) in sources.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let batches = sender.clone();
        let result = reader::read(&source, &query, reader::MOST, &cancel, |events| {
            if !events.is_empty() {
                let _ = batches.try_send(Message::Batch(index, events));
            }
        });
        match result {
            Ok(outcome) => {
                let _ = sender.try_send(Message::Done(name, outcome));
            }
            Err(failure) => {
                let _ = sender.try_send(Message::Failed(name, failure));
            }
        }
    }
}
impl Desktop {
    /// Whether the logs page is turned on (`logs.page`, on until turned off).
    pub(in crate::frontend) fn logs_enabled(&self) -> bool {
        self.prefs.get(LOGS_PREFERENCE, true)
    }
    /// Turns the page on or off. Off, a page that is shown moves to the first.
    pub(in crate::frontend) fn set_logs_page(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.set(LOGS_PREFERENCE, on);
        if !on {
            self.logs_leave();
            if self.page == "logs" {
                self.act(Action::Page(PAGES[0].0.into()), window, cx);
            }
        }
        cx.notify();
    }
    pub(in crate::frontend) fn logs_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.logs.live.stop();
        self.logs.live.failure = None;
        self.logs.live_failures.clear();
        if let Some(crate::admin::Continue::Logs(period)) = self.options.next {
            self.options.next = None;
            self.logs.period = match period {
                LogPeriod::Day | LogPeriod::KeyDay => model::Period::Day,
                LogPeriod::Week | LogPeriod::KeyWeek => model::Period::Week,
                LogPeriod::Month | LogPeriod::KeyMonth => model::Period::Month,
                LogPeriod::All | LogPeriod::KeyAll => model::Period::All,
            };
            if period.is_key() {
                self.logs.view = model::View::Key;
            } else {
                self.logs.channels = vec!["Security".into()];
                self.logs.all_channels = false;
                self.logs.view = model::View::All;
            }
        }
        self.logs_sync_range();
        self.logs.session = self.logs.session.wrapping_add(1);
        let (sender, receiver) = smol::channel::unbounded();
        let reply = sender.clone();
        self.logs.messages = Some(Messages::new(move |key, answer| {
            let _ = reply.try_send(Signal::Answer(key, answer));
        }));
        self.logs.wake = Some(sender);
        self.logs_load_channels(window, cx);
        self.logs_spawn_answers(receiver, self.logs.session, window, cx);
        let query = self.logs.conditions.query.clone();
        self.logs_set_query(query, window, cx);
        self.logs_start(window, cx);
    }
    pub(in crate::frontend) fn logs_load_channels(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.logs.session;
        let channels = cx
            .background_executor()
            .spawn(async { goodgood_core::event_log::channels::channels().unwrap_or_default() });
        cx.spawn_in(window, async move |this, cx| {
            let list = channels.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.logs.session == session {
                    let changed =
                        this.logs.all_channels && !list.is_empty() && this.logs.channels != list;
                    this.logs.available_channels = Some(list.clone());
                    if changed {
                        this.logs.channels = list;
                        if this.page == "logs" && this.logs.file.is_none() && !this.logs.text_open {
                            this.logs_sync_range();
                            this.logs_start(window, cx);
                        }
                    }
                    this.logs.other_filtered.get_mut().take();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// Sets the logs search text everywhere it is kept.
    pub(in crate::frontend) fn logs_set_query(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs.conditions.query = query.clone();
        self.queries.insert("logs".into(), query.clone());
        self.query = query.clone();
        self.search
            .update(cx, |search, cx| search.set_value(query, window, cx));
    }
    pub(in crate::frontend) fn logs_leave(&mut self) {
        self.logs.cancel.store(true, Ordering::Relaxed);
        self.logs.live.stop();
        let _ = self.logs.search.clear();
        self.logs.text.close();
        self.logs = std::mem::take(&mut self.logs).left();
        let query = self.logs.conditions.query.clone();
        self.queries.insert("logs".into(), query);
    }
    fn logs_spawn_answers(
        &mut self,
        receiver: smol::channel::Receiver<Signal>,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut waiting = false;
            loop {
                let step = if waiting {
                    let recv = std::pin::pin!(receiver.recv());
                    let tick = std::pin::pin!(cx.background_executor().timer(WAIT));
                    match futures_util::future::select(recv, tick).await {
                        futures_util::future::Either::Left((result, _)) => {
                            Waited::from_signal(result.ok())
                        }
                        futures_util::future::Either::Right((_, _)) => Waited::Tick,
                    }
                } else {
                    Waited::from_signal(receiver.recv().await.ok())
                };
                if step.ends() {
                    return;
                }
                match step {
                    Waited::Closed => {}
                    Waited::Tick => {
                        let alive = this.update_in(cx, |this, _, _| {
                            if this.logs.session != session {
                                return false;
                            }
                            if let Some(messages) = &this.logs.messages {
                                messages.check();
                            }
                            true
                        });
                        if !matches!(alive, Ok(true)) {
                            return;
                        }
                    }
                    Waited::Signal(signal) => {
                        let state = this.update_in(cx, |this, _, cx| {
                            if this.logs.session != session {
                                return None;
                            }
                            if let Signal::Answer(key, answer) = signal {
                                this.logs.accept_answer(key, answer);
                                cx.notify();
                            }
                            Some(this.logs.awaiting())
                        });
                        match state {
                            Ok(Some(awaiting)) => waiting = awaiting,
                            _ => return,
                        }
                    }
                }
            }
        })
        .detach();
    }
    pub(in crate::frontend) fn logs_sync_range(&mut self) {
        self.logs.sync_range(now_ms());
    }
    pub(in crate::frontend) fn logs_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.logs.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.logs.cancel = cancel.clone();
        self.logs.generation = self.logs.generation.wrapping_add(1);
        let generation = self.logs.generation;
        let oldest_seq = self.logs.next_oldest();
        self.logs.reading = true;
        self.logs.partial = false;
        self.logs.oldest = None;
        self.logs.more = false;
        self.logs.failures.clear();
        self.logs.failures_open = false;
        self.logs.pending.clear();
        self.logs.last_range = None;
        self.logs.next_events = None;
        let had_found = self.logs.search.clear();
        self.logs.live.failure = None;
        self.logs.live_failures.clear();
        let _ = self.logs.live.take_anchor();
        if had_found {
            self.logs_recompute(cx);
        }
        if self.logs.view == model::View::Key {
            self.logs.key_summary = None;
            let (from, to) = self.logs.range;
            let (sender, receiver) = smol::channel::unbounded::<Message>();
            std::thread::spawn(move || {
                let summary = key::read_all(from, to, &cancel);
                let _ = sender.try_send(Message::Key(summary));
            });
            self.logs_spawn_key_reader(receiver, generation, window, cx);
            cx.notify();
            return;
        }
        let (from, to) = model::query_range(
            self.logs.period,
            self.logs.range,
            self.logs.file.is_some(),
            self.logs.latest,
        );
        let filter = Filter {
            from,
            to,
            ..Filter::default()
        };
        let sources: Vec<(String, Source)> = if self.logs.files.is_empty() {
            self.logs
                .channels
                .iter()
                .map(|channel| (channel.clone(), io::source(None, channel)))
                .collect()
        } else {
            self.logs
                .files
                .iter()
                .map(|path| {
                    let name = path.file_name().map_or_else(
                        || path.to_string_lossy().into_owned(),
                        |name| name.to_string_lossy().into_owned(),
                    );
                    (name, Source::File(path.clone()))
                })
                .collect()
        };
        let query = match xpath(&filter) {
            Ok(query) => query,
            Err(_) => {
                self.logs.failures = sources
                    .into_iter()
                    .map(|(name, _)| (name, Failure::Query))
                    .collect();
                self.logs.reading = false;
                cx.notify();
                return;
            }
        };
        let oldest_sources = sources.clone();
        let oldest_task = cx
            .background_executor()
            .spawn(async move { key::oldest_times(&oldest_sources, &AtomicBool::new(false)) });
        cx.spawn(async move |this, cx| {
            let oldest = oldest_task.await;
            let _ = this.update(cx, |this, cx| {
                if this.logs.accept_oldest(oldest_seq, oldest) {
                    cx.notify();
                }
            });
        })
        .detach();
        let (sender, receiver) = smol::channel::unbounded::<Message>();
        let count = sources.len();
        std::thread::spawn(move || read_sources(sources, query, cancel, sender));
        self.logs_spawn_reader(receiver, count, generation, window, cx);
        cx.notify();
    }
    fn logs_spawn_reader(
        &mut self,
        receiver: smol::channel::Receiver<Message>,
        count: usize,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut batches: Vec<Vec<Event>> = vec![Vec::new(); count];
            let mut base: Option<Arc<Vec<Event>>> = None;
            let mut failures: Vec<(String, Failure)> = Vec::new();
            let (mut more, mut left) = (false, count);
            let mut partial = false;
            let mut last: Option<Instant> = None;
            let mut latest: Option<i64> = None;
            loop {
                let received = receiver.recv().await;
                let closed = received.is_err();
                match received {
                    Ok(Message::Batch(index, events)) => {
                        if let Some(newest) = events.iter().map(|event| event.time).max() {
                            latest = Some(latest.map_or(newest, |old| old.max(newest)));
                        }
                        if let Some(list) = batches.get_mut(index) {
                            list.extend(events);
                        }
                    }
                    Ok(Message::Done(channel, outcome)) => {
                        more |= outcome.more;
                        partial |= outcome.cancelled || outcome.stopped.is_some();
                        if let Some(code) = outcome.stopped {
                            failures.push((channel, Failure::Other(code)));
                        }
                        left = left.saturating_sub(1);
                    }
                    Ok(Message::Failed(channel, failure)) => {
                        failures.push((channel, failure));
                        left = left.saturating_sub(1);
                    }
                    Ok(Message::Key(_)) => {}
                    Err(_) => {}
                }
                let done = closed || left == 0;
                if !done && last.is_some_and(|at: Instant| at.elapsed() < THROTTLE) {
                    continue;
                }
                last = Some(Instant::now());
                let snap = this.update_in(cx, |this, _, _| {
                    if this.logs.generation != generation {
                        return None;
                    }
                    if this.logs.file.is_some()
                        && let Some(newest) = latest
                    {
                        let before = this.logs.latest;
                        this.logs.latest = Some(before.map_or(newest, |old| old.max(newest)));
                        if this.logs.latest != before {
                            this.logs_sync_range();
                        }
                    }
                    Some((
                        this.logs.conditions.clone(),
                        this.logs.range,
                        this.logs.channels.clone(),
                        this.logs.file.clone(),
                        this.logs.search.found.clone(),
                        this.logs.sort(),
                    ))
                });
                let Ok(Some((conditions, range, channels, file, found, sort))) = snap else {
                    return;
                };
                let check = (conditions.clone(), found.clone(), sort);
                let old = base.clone();
                let moved = std::mem::take(&mut batches);
                let names = search_names(&channels);
                let compute = cx.background_executor().spawn(async move {
                    let mut lists = old.map_or_else(Vec::new, |old| vec![(*old).clone()]);
                    lists.extend(moved);
                    let (events, dropped) = model::merge(lists, reader::MOST);
                    let shown = model::shown(
                        &events,
                        &conditions,
                        range,
                        file.as_deref(),
                        |name| {
                            names
                                .get(name)
                                .cloned()
                                .unwrap_or_else(|| name.to_lowercase())
                        },
                        &found,
                        sort,
                    );
                    (events, shown, dropped)
                });
                let (events, shown, dropped) = compute.await;
                let events = Arc::new(events);
                let state = events.clone();
                let kept = this.update_in(cx, |this, _, cx| {
                    if this.logs.generation != generation {
                        return false;
                    }
                    this.logs.compute = this.logs.compute.wrapping_add(1);
                    this.logs.more |= more || dropped;
                    this.logs.failures = failures.clone();
                    this.logs.partial |= partial;
                    this.logs.reading = !done;
                    if this.logs.conditions == check.0
                        && this.logs.search.found == check.1
                        && this.logs.sort() == check.2
                    {
                        let pending = this.logs.has_newer_pending(&state);
                        this.logs_set_data(state, Arc::new(shown));
                        if pending {
                            this.logs_recompute(cx);
                        }
                    } else {
                        this.logs.next_events = Some(state);
                        this.logs_recompute(cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(kept, Ok(true)) {
                    return;
                }
                base = Some(events);
                batches = vec![Vec::new(); count];
                if done {
                    break;
                }
            }
        })
        .detach();
    }
    fn logs_spawn_key_reader(
        &mut self,
        receiver: smol::channel::Receiver<Message>,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let summary = loop {
                match receiver.recv().await {
                    Ok(Message::Key(summary)) => break Some(summary),
                    Ok(_) => {}
                    Err(_) => break None,
                }
            };
            let _ = this.update_in(cx, |this, _, cx| {
                if this.logs.generation != generation {
                    return;
                }
                this.logs.reading = false;
                if let Some(summary) = summary {
                    this.logs.key_summary = Some(summary);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn logs_live_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.logs.live_failures.clear();
        let session = self.logs.live.start(cancel.clone());
        let channels = self.logs.channels.clone();
        let (sender, receiver) = smol::channel::unbounded();
        live::subscribe(channels.clone(), session, cancel, sender);
        self.logs_spawn_live(receiver, session, channels, window, cx);
    }
    pub(in crate::frontend) fn logs_live_stop(&mut self) {
        self.logs.stop_live();
    }
    fn logs_spawn_live(
        &mut self,
        receiver: smol::channel::Receiver<live::LiveMessage>,
        session: u64,
        channels: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut pending: Vec<Event> = Vec::new();
            let mut last: Option<Instant> = None;
            loop {
                let wait = if pending.is_empty() {
                    None
                } else {
                    Some(last.map_or(Duration::ZERO, |at: Instant| {
                        live::THROTTLE.saturating_sub(at.elapsed())
                    }))
                };
                if wait.is_some_and(|wait| wait.is_zero()) {
                    let snap = this.update_in(cx, |this, _, _| {
                        if !live::accepted(this.logs.live.session, this.logs.live.on, session) {
                            return None;
                        }
                        Some(
                            (!this.logs.reading)
                                .then(|| (this.logs.generation, this.logs.events_to_recompute())),
                        )
                    });
                    let Ok(snap) = snap else { return };
                    let Some(ready) = snap else { return };
                    let Some((generation, old)) = ready else {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        continue;
                    };
                    let moved = std::mem::take(&mut pending);
                    last = Some(Instant::now());
                    let retry = moved.clone();
                    let compute = cx
                        .background_executor()
                        .spawn(async move { (live::merge_live(old, moved, reader::MOST), retry) });
                    let ((events, added, newest), moved) = compute.await;
                    let kept = this.update_in(cx, |this, _, cx| {
                        if !live::accepted(this.logs.live.session, this.logs.live.on, session) {
                            return false;
                        }
                        let (events, added, newest) = match live::land(
                            generation,
                            this.logs.generation,
                            (events, added, newest),
                            moved,
                        ) {
                            Ok(merged) => merged,
                            Err(events) => {
                                pending = events;
                                return true;
                            }
                        };
                        if let Some(time) = newest
                            && time > this.logs.range.1
                        {
                            this.logs.range.1 = time;
                        }
                        let auto = this.logs.selected.is_none()
                            && this.logs.live.at_top
                            && model::Sort::tracks_top(this.logs.view, this.logs.all_sort);
                        if added > 0 {
                            if auto {
                                this.logs.live.new_events = 0;
                            } else {
                                this.logs.live.keep_position();
                                this.logs.live.new_events =
                                    this.logs.live.new_events.saturating_add(added);
                            }
                        }
                        this.logs.next_events = Some(Arc::new(events));
                        this.logs_recompute(cx);
                        cx.notify();
                        true
                    });
                    if !matches!(kept, Ok(true)) {
                        return;
                    }
                    continue;
                }
                let step = match wait {
                    None => match receiver.recv().await {
                        Ok(message) => Some(message),
                        Err(_) => return,
                    },
                    Some(wait) => {
                        let recv = std::pin::pin!(receiver.recv());
                        let tick = std::pin::pin!(cx.background_executor().timer(wait));
                        match futures_util::future::select(recv, tick).await {
                            futures_util::future::Either::Left((Ok(message), _)) => Some(message),
                            futures_util::future::Either::Left((Err(_), _)) => return,
                            futures_util::future::Either::Right(_) => None,
                        }
                    }
                };
                let Some(message) = step else { continue };
                match message {
                    live::LiveMessage::Batch(msg_session, events) => {
                        if msg_session == session {
                            pending.extend(events);
                        }
                    }
                    live::LiveMessage::Failed(msg_session, channel, failure) => {
                        if msg_session != session {
                            return;
                        }
                        let alive = this.update_in(cx, |this, _, cx| {
                            if !live::accepted(this.logs.live.session, this.logs.live.on, session) {
                                return false;
                            }
                            let all = live_failed(
                                &mut this.logs.live_failures,
                                &channels,
                                channel,
                                failure,
                            );
                            if all {
                                this.logs.live.stop();
                            }
                            cx.notify();
                            !all
                        });
                        if !matches!(alive, Ok(true)) {
                            return;
                        }
                    }
                }
            }
        })
        .detach();
    }
    fn logs_find_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query_text) = search::words(&self.logs.conditions.query) else {
            return;
        };
        let names = search_names(&self.logs.channels);
        let plan = search::targets(
            &self.logs.events,
            &self.logs.conditions,
            self.logs.range,
            self.logs.file.as_deref(),
            |name| {
                names
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.to_lowercase())
            },
        );
        let _ = self.logs.search.clear();
        let session = self.logs.search.next_session();
        let (sender, receiver) = smol::channel::unbounded::<SearchSignal>();
        let messages = Messages::new(move |key, answer| {
            let _ = sender.try_send(SearchSignal {
                session,
                key,
                answer,
            });
        });
        let batch = self.logs.search.begin(
            session,
            self.logs.conditions.clone(),
            query_text,
            plan,
            messages,
        );
        if let Some(batch) = batch {
            if let Some(messages) = &self.logs.search.messages {
                messages.texts(batch);
            }
            self.logs_spawn_search_answers(receiver, session, window, cx);
        }
        cx.notify();
    }
    fn logs_spawn_search_answers(
        &mut self,
        receiver: smol::channel::Receiver<SearchSignal>,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut last_check = Instant::now();
            loop {
                let wait = WAIT.saturating_sub(last_check.elapsed());
                let recv = std::pin::pin!(receiver.recv());
                let tick = std::pin::pin!(cx.background_executor().timer(wait));
                let signal = match futures_util::future::select(recv, tick).await {
                    futures_util::future::Either::Left((Ok(signal), _)) => Some(signal),
                    futures_util::future::Either::Left((Err(_), _)) => return,
                    futures_util::future::Either::Right(_) => None,
                };
                let Some(signal) = signal else {
                    last_check = Instant::now();
                    let alive = this.update_in(cx, |this, _, _| {
                        if this.logs.search.session != session {
                            return false;
                        }
                        if let Some(messages) = &this.logs.search.messages {
                            messages.check();
                        }
                        true
                    });
                    if !matches!(alive, Ok(true)) {
                        return;
                    }
                    continue;
                };
                if signal.session != session {
                    continue;
                }
                let keep = this.update_in(cx, |this, _, cx| {
                    if this.logs.search.session != session {
                        return false;
                    }
                    let step = this.logs.search.accept(&signal.key, &signal.answer);
                    let done = matches!(step, search::Step::Done);
                    let mut changed = false;
                    match step {
                        search::Step::Wait => {}
                        search::Step::Ask(keys) => {
                            if let Some(messages) = &this.logs.search.messages {
                                messages.texts(keys);
                            }
                            changed = this.logs.search.take_changed();
                        }
                        search::Step::Done => {
                            this.logs.search.messages = None;
                            changed = this.logs.search.take_changed();
                        }
                    }
                    if changed {
                        this.logs_recompute(cx);
                    }
                    cx.notify();
                    !done
                });
                if !matches!(keep, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
    fn logs_clear_selection(&mut self, old: Option<(Arc<str>, u64)>) {
        if old != self.logs.selected_key() {
            self.logs.detail = None;
            self.logs.pending_full = None;
            self.logs.revealed = None;
        }
    }
    fn logs_selection(&mut self, old: Option<(Arc<str>, u64)>) {
        self.logs.selected = old.as_ref().and_then(|(channel, record)| {
            reselect(
                self.logs.view,
                &self.logs.events,
                &self.logs.shown,
                Some((&**channel, *record)),
            )
        });
        self.logs_clear_selection(old);
    }
    fn logs_set_data(&mut self, events: Arc<Vec<Event>>, shown: Arc<model::Shown>) {
        let old = self.logs.selected_key();
        let anchor = self.logs.live.take_anchor();
        self.logs.set_data(events, shown);
        self.logs_selection(old);
        let pending = self
            .logs
            .pending_select
            .as_ref()
            .and_then(|(channel, record)| {
                reselect(
                    self.logs.view,
                    &self.logs.events,
                    &self.logs.shown,
                    Some((&**channel, *record)),
                )
            });
        if let Some(row) = pending {
            self.logs.pending_select = None;
            self.logs_select(Some(row));
        }
        if let Some((channel, record)) = anchor
            && let Some(row) = reselect(
                self.logs.view,
                &self.logs.events,
                &self.logs.shown,
                Some((&*channel, record)),
            )
        {
            self.logs.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
    }
    fn logs_set_view(&mut self, view: model::View) {
        if self.logs.view == view {
            return;
        }
        let old = self.logs.selected_key();
        self.logs.view = view;
        self.logs.last_range = None;
        self.logs_selection(old);
    }
    pub(in crate::frontend) fn logs_recompute(&mut self, cx: &mut Context<Self>) {
        let _ = self.logs.search.clear_if_changed(&self.logs.conditions);
        let events = self.logs.events_to_recompute();
        self.logs_recompute_from(events, cx);
    }
    fn logs_recompute_from(&mut self, events: Arc<Vec<Event>>, cx: &mut Context<Self>) {
        self.logs.compute = self.logs.compute.wrapping_add(1);
        let token = self.logs.compute;
        let generation = self.logs.generation;
        let conditions = self.logs.conditions.clone();
        let range = self.logs.range;
        let names = search_names(&self.logs.channels);
        let found = self.logs.search.found.clone();
        let file = self.logs.file.clone();
        let sort = self.logs.sort();
        let data = events.clone();
        let task = cx.background_executor().spawn(async move {
            model::shown(
                &data,
                &conditions,
                range,
                file.as_deref(),
                |name| {
                    names
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| name.to_lowercase())
                },
                &found,
                sort,
            )
        });
        cx.spawn(async move |this, cx| {
            let shown = task.await;
            let _ = this.update(cx, |this, cx| {
                if accept_result(this.logs.generation, generation, this.logs.compute, token) {
                    let pending = this.logs.has_newer_pending(&events);
                    this.logs_set_data(events, Arc::new(shown));
                    if pending {
                        this.logs_recompute(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(in crate::frontend) fn logs_change(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut model::Conditions),
    ) {
        change(&mut self.logs.conditions);
        self.logs_recompute(cx);
    }
    fn logs_select(&mut self, row: Option<usize>) {
        let old = self.logs.selected_key();
        self.logs.selected = row.filter(|&row| row < row_count(self.logs.view, &self.logs.shown));
        self.logs_clear_selection(old);
        if self.logs.selected.is_none() || self.logs.detail.is_some() {
            return;
        }
        let Some(event) = self.logs.selected_event() else {
            return;
        };
        let key = key_in(self.logs.file.as_deref(), event);
        if self.logs.messages.is_none() || self.logs.pending_full.as_ref() == Some(&key) {
            return;
        }
        self.logs.pending_full = Some(key.clone());
        if let Some(messages) = &self.logs.messages {
            messages.full(key);
        }
        if let Some(wake) = &self.logs.wake {
            let _ = wake.try_send(Signal::Wake);
        }
    }
    fn logs_clear_details(&mut self) {
        self.logs.selected = None;
        self.logs.detail = None;
        self.logs.revealed = None;
        self.logs.pending_full = None;
    }
    fn logs_related(
        &mut self,
        name: String,
        related: Related,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.logs_enabled() {
            self.prefs.set(LOGS_PREFERENCE, true);
        }
        self.logs_close_dialogs(window, cx);
        self.logs.text_open = false;
        self.logs.text.close();
        let origin = (self.page != "logs").then(|| self.page.clone());
        let before = self.logs.begin_item_view();
        let channels = related
            .channels
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        self.logs.view = model::View::All;
        self.logs.period = model::Period::Month;
        self.logs.channels = channels;
        self.logs.all_channels = false;
        self.logs.conditions = model::Conditions::for_related(name, related);
        self.logs_clear_details();
        self.logs.mark_item_view(before);
        self.logs.return_page = origin;
        self.logs_live_stop();
        if self.page == "logs" {
            self.logs_set_query(String::new(), window, cx);
            self.logs_sync_range();
            self.logs_start(window, cx);
        } else {
            let old_page = self.page.clone();
            let old_query = self.query.clone();
            self.queries.insert("logs".into(), String::new());
            self.act(Action::Page("logs".into()), window, cx);
            if let Some(saved) = self.queries.get_mut(&old_page) {
                *saved = old_query;
            }
        }
    }
    fn logs_open_topic(&mut self, t: known::Topic, w: &mut Window, c: &mut Context<Self>) {
        self.logs_close_dialogs(w, c);
        let before = self.logs.begin_item_view();
        let (channels, conditions) = key::topic_conditions(t);
        self.logs.view = model::View::All;
        self.logs.channels = channels;
        self.logs.all_channels = false;
        self.logs.conditions = conditions;
        self.logs_clear_details();
        self.logs.pending_select = None;
        self.logs.text_open = false;
        self.logs.text.close();
        self.logs_set_query(String::new(), w, c);
        self.logs.mark_item_view(before);
        self.logs_sync_range();
        self.logs_start(w, c);
        c.notify();
    }
    fn logs_open_recent(&mut self, i: usize, w: &mut Window, c: &mut Context<Self>) {
        let event = self
            .logs
            .key_summary
            .as_ref()
            .and_then(|s| s.recent.get(i))
            .cloned();
        let Some(event) = event else {
            return;
        };
        let Some(topic) = known::topic(&event) else {
            return;
        };
        self.logs_open_topic(topic, w, c);
        self.logs.pending_select = Some((event.channel.to_string(), event.record));
    }
    fn logs_elevate(&mut self, key: bool, w: &mut Window, c: &mut Context<Self>) {
        let period = elevate_period(self.logs.period, now_ms());
        let period = if key { period.keyed() } else { period };
        let args = serde_json::json!({ "period": period.token() });
        self.request("logs_elevate", args, None, w, c);
    }
    /// Switches to a main view, restoring the filters before an opened item.
    fn logs_main_view(
        &mut self,
        view: model::View,
        left_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effect = self.logs.show_main_view(view, left_file);
        if effect.query_changed {
            let query = self.logs.conditions.query.clone();
            self.logs_set_query(query, window, cx);
        }
        if effect.sync_range {
            self.logs_sync_range();
        }
        if effect.start {
            self.logs_start(window, cx);
        } else if effect.recompute {
            self.logs_recompute(cx);
        }
    }
    pub(in crate::frontend) fn logs_action(
        &mut self,
        action: LogsAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if close_file_noop(&action, self.logs.file.is_some()) {
            return;
        }
        let left_file = self.logs.file.is_some() && closes_file(&action);
        if closes_file(&action) {
            self.logs_drop_file(window, cx);
        }
        self.logs.stop_live_for(&action);
        match action {
            LogsAction::View(view) => self.logs_main_view(view, left_file, window, cx),
            LogsAction::Back => {
                if let Some(page) = self.logs.return_page.take() {
                    self.act(Action::Page(page), window, cx);
                } else if let Some(view) = self.logs.item_origin_view() {
                    self.logs_main_view(view, false, window, cx);
                }
            }
            LogsAction::Sort(column) => {
                match self.logs.view {
                    model::View::All => self.logs.all_sort = self.logs.all_sort.toggle(column),
                    model::View::Groups => {
                        self.logs.groups_sort = self.logs.groups_sort.toggle(column)
                    }
                    model::View::Key => return,
                }
                self.logs_recompute(cx);
                cx.notify();
            }
            LogsAction::Period(period) => {
                self.logs_live_stop();
                self.logs.period = period;
                self.logs_sync_range();
                self.logs_start(window, cx);
            }
            LogsAction::Channels(channels) => {
                self.logs_live_stop();
                let groups = self.logs.text_open || self.logs.view == model::View::Key;
                self.logs.text_open = false;
                self.logs.text.close();
                self.logs.channels = channels;
                self.logs.all_channels = false;
                if groups {
                    self.logs_set_view(model::View::Groups);
                }
                self.logs_sync_range();
                self.logs_start(window, cx);
            }
            LogsAction::AllChannels => {
                let Some(list) = self
                    .logs
                    .available_channels
                    .clone()
                    .filter(|list| !list.is_empty())
                else {
                    self.logs.all_channels = true;
                    self.logs_load_channels(window, cx);
                    return;
                };
                self.logs_live_stop();
                let groups = self.logs.text_open || self.logs.view == model::View::Key;
                self.logs.text_open = false;
                self.logs.text.close();
                self.logs.channels = list;
                self.logs.all_channels = true;
                if groups {
                    self.logs_set_view(model::View::Groups);
                }
                self.logs_sync_range();
                self.logs_start(window, cx);
            }
            LogsAction::AllLevels => self.logs_change(cx, |c| c.toggle_all_levels()),
            LogsAction::Refresh => {
                match text_refresh(self.logs.text_open, self.logs.text.path.is_some()) {
                    TextRefresh::List => {
                        self.text_action(text::TextAction::Entries, window, cx);
                    }
                    TextRefresh::File => {
                        if let Some(path) = self.logs.text.path.clone() {
                            self.text_action(text::TextAction::Open(path), window, cx);
                        }
                    }
                    TextRefresh::None => {
                        if self.logs.file.is_some() {
                            return;
                        }
                        self.logs_sync_range();
                        self.logs_start(window, cx);
                    }
                }
            }
            LogsAction::Cancel => {
                self.logs.cancel.store(true, Ordering::Relaxed);
                if self.logs.reading {
                    self.logs.partial = true;
                }
                self.logs.generation = self.logs.generation.wrapping_add(1);
                self.logs.reading = false;
                if self.logs.next_events.is_some() {
                    self.logs_recompute(cx);
                }
            }
            LogsAction::Older => {
                let Some(oldest) = self.logs.events.iter().map(|event| event.time).min() else {
                    return;
                };
                if !self.logs.more || self.logs.range.0.is_some_and(|from| oldest < from) {
                    return;
                }
                self.logs.range.1 = older_end(oldest, self.logs.range.1);
                self.logs.older = true;
                self.logs_live_stop();
                self.logs_start(window, cx);
            }
            LogsAction::Level(level) => self.logs_change(cx, |c| c.toggle_level(level)),
            LogsAction::Audit(audit) => self.logs_change(cx, |c| c.toggle_audit(audit)),
            LogsAction::Only(tag) => self.logs_change(cx, |c| only(c, tag)),
            LogsAction::RemoveTag(index) => {
                let tags = self.logs.conditions.tags();
                if let Some(tag) = tags.get(index).cloned() {
                    self.logs_change(cx, |c| c.remove(&tag));
                }
            }
            LogsAction::Clear => {
                self.logs_change(cx, |c| c.clear());
                if self.page == "logs" {
                    self.logs_set_query(String::new(), window, cx);
                }
            }
            LogsAction::Related(name, related) => {
                self.logs_related(name, related, window, cx);
            }
            LogsAction::Zoom(range) => {
                if range.is_some() {
                    self.logs_live_stop();
                }
                self.logs_change(cx, |c| c.zoom = range);
            }
            LogsAction::Select(row) => self.logs_select(row),
            LogsAction::Move(by) => {
                let len = row_count(self.logs.view, &self.logs.shown);
                self.logs_select(model::step(len, self.logs.selected, by));
            }
            LogsAction::NextError(forward) => {
                let found = match self.logs.view {
                    model::View::Groups => model::next_error_groups(
                        &self.logs.shown.groups,
                        self.logs.selected,
                        forward,
                    ),
                    model::View::All => model::next_error(
                        &self.logs.events,
                        &self.logs.shown.rows,
                        self.logs.selected,
                        forward,
                    ),
                    model::View::Key => None,
                };
                if let Some(row) = found {
                    self.logs_select(Some(row));
                }
            }

            LogsAction::OpenGroup(row) => {
                if self.logs.view != model::View::Groups {
                    return;
                }
                let (id, provider, target) = {
                    let Some(group) = self.logs.shown.groups.get(row) else {
                        return;
                    };
                    (
                        group.id,
                        group.provider.to_string(),
                        model::group_related(
                            &group.channel,
                            &group.provider,
                            group.subject.as_deref(),
                        ),
                    )
                };
                let before = self.logs.begin_item_view();
                push_unique(&mut self.logs.conditions.narrow.ids, (id, id));
                push_unique(&mut self.logs.conditions.narrow.providers, provider);
                if let Some((name, related)) = target {
                    self.logs.conditions.related = Some((name, related));
                }
                self.logs_set_view(model::View::All);
                self.logs.mark_item_view(before);
                self.logs_recompute(cx);
            }
            LogsAction::Tab(tab) => self.logs.tab = tab,
            LogsAction::Reveal => {
                let file = self.logs.file.clone();
                self.logs.revealed = self
                    .logs
                    .selected_event()
                    .map(|event| key_in(file.as_deref(), event));
            }
            LogsAction::Live(on) => {
                if on {
                    let blocked = live::reason(
                        self.logs.file.as_deref(),
                        self.logs.period,
                        self.logs.conditions.zoom,
                        self.logs.older,
                    );
                    if blocked.is_none() {
                        self.logs_live_start(window, cx);
                        self.logs_start(window, cx);
                    }
                } else {
                    self.logs_live_stop();
                    cx.notify();
                }
            }
            LogsAction::JumpTop => {
                let _ = self.logs.live.take_anchor();
                self.logs.live.new_events = 0;
                self.logs.live.at_top = true;
                self.logs.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            LogsAction::FindBodies => self.logs_find_start(window, cx),
            LogsAction::CancelFind => {
                let had = self.logs.search.clear();
                if had {
                    self.logs_recompute(cx);
                }
                cx.notify();
            }
            LogsAction::KeyTopic(topic) => self.logs_open_topic(topic, window, cx),
            LogsAction::KeyRecent(index) => self.logs_open_recent(index, window, cx),
            LogsAction::Elevate(key) => self.logs_elevate(key, window, cx),
            LogsAction::TextOpen => {
                self.logs_close_dialogs(window, cx);
                if self.logs.search.clear() {
                    self.logs_recompute(cx);
                }
                self.logs.text_open = true;
                self.logs.text.close();
                self.text_action(text::TextAction::Entries, window, cx);
            }
            LogsAction::OpenFile => self.logs_pick_open(window, cx),
            LogsAction::CloseFile => self.logs_close_file(window, cx),
            LogsAction::SaveCsv => self.logs_save_csv(window, cx),
            LogsAction::SaveEvtx => self.logs_save_evtx(window, cx),
            LogsAction::OpenFilter => self.logs_open_filter(window, cx),
            LogsAction::FilterProvider(name) => self.logs_toggle_provider(name, cx),
            LogsAction::FilterApply => self.logs_apply_filter(window, cx),
            LogsAction::FilterClose => self.logs_close_filter(window, cx),
            LogsAction::Zone(zone) => {
                if self.logs.zone != zone {
                    self.logs.zone = zone;
                    cx.notify();
                }
            }
            LogsAction::PresetSave => self.logs_save_preset(window, cx),
            LogsAction::PresetApply(name) => self.logs_apply_preset(&name, window, cx),
            LogsAction::PresetDelete(name) => self.logs_delete_preset(&name, cx),
            LogsAction::OtherOpen => self.logs_open_other(window, cx),
            LogsAction::OtherClose => self.logs_close_other(window, cx),
            LogsAction::OtherPick(name) => {
                self.logs_close_other(window, cx);
                push_unique(&mut self.logs.other_picked, name.clone());
                self.logs_action(LogsAction::Channels(vec![name]), window, cx);
            }
            LogsAction::OtherConfirm => self.logs_confirm_other(window, cx),
            LogsAction::Around(time) => {
                let before = self.logs.begin_item_view();
                if self.logs.view == model::View::Groups {
                    let (view, key) = around_target(&self.logs, time);
                    self.logs_set_view(view);
                    self.logs.pending_select = key;
                }
                self.logs_change(cx, |c| c.around(time));
                self.logs.mark_item_view(before);
            }
            LogsAction::HelpPick(choice) => self.logs_help_pick(choice, window, cx),
        }
    }
    pub(in crate::frontend) fn logs_visible(&mut self, rows: Range<usize>) {
        let at_top = rows.start == 0;
        self.logs.live.at_top = at_top;
        let tracks = model::Sort::tracks_top(self.logs.view, self.logs.all_sort);
        if at_top && tracks && self.logs.selected.is_none() {
            self.logs.live.new_events = 0;
        }
        let key = key_at(
            self.logs.view,
            &self.logs.events,
            &self.logs.shown,
            rows.start,
        );
        self.logs.live.see_top(key);
        if self.logs.messages.is_none() {
            return;
        }
        let range = (rows.start, rows.end);
        if self.logs.last_range == Some(range) {
            return;
        }
        let positions =
            rows.filter_map(|row| row_event_index(self.logs.view, &self.logs.shown, row));
        let keys = wanted_keys_in(
            self.logs.file.as_deref(),
            &self.logs.events,
            positions,
            &self.logs.texts,
            self.logs.revealed.as_ref(),
        );
        self.logs.pending = keys.iter().cloned().collect();
        self.logs.last_range = Some(range);
        if let Some(messages) = &self.logs.messages {
            messages.texts(keys);
        }
        if let Some(wake) = &self.logs.wake {
            let _ = wake.try_send(Signal::Wake);
        }
    }
    pub(in crate::frontend) fn logs_text<'a>(&'a self, event: &Event) -> Option<&'a str> {
        shown_text_in(
            self.logs.file.as_deref(),
            &self.logs.texts,
            event,
            self.logs.revealed.as_ref(),
        )
    }
    #[allow(dead_code)] // Called by the page view for the selected detail.
    pub(in crate::frontend) fn logs_detail(&self) -> Option<&Detail> {
        if self.logs_hidden() {
            return None;
        }
        let event = self.logs.selected_event()?;
        let event_key = key_in(self.logs.file.as_deref(), event);
        let (key, result) = self.logs.detail.as_ref()?;
        if key != &event_key {
            return None;
        }
        result.as_ref().ok()
    }
    #[allow(dead_code)] // Called by the page view to show why a body is hidden.
    pub(in crate::frontend) fn logs_hidden(&self) -> bool {
        self.logs.selected_event().is_some_and(|event| {
            security_hidden_in(
                self.logs.file.as_deref(),
                self.logs.revealed.as_ref(),
                event,
            )
        })
    }
}
#[cfg(test)]
mod tests {
    use super::model::{Conditions, Period, Shown, View};
    use super::{
        F5Action, LogsAction, LogsState, MainViewEffect, Signal, TextRefresh, Waited,
        accept_result, around_target, close_file_noop, closes_file, elevate_period, f5_plan,
        key_at, key_failed, key_in, key_loading, key_of, live_failed, older_end, reselect,
        security_hidden, security_hidden_in, shown_text, shown_text_in, text_refresh, wanted_keys,
        wanted_keys_in,
    };
    use crate::admin::LogPeriod;
    use goodgood_core::event_log::{Event, Failure, Level, known, related};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn f5_refreshes_only_the_logs_views_that_can_be_reread() {
        assert_eq!(
            f5_plan("logs", false, false, false, false),
            F5Action::Refresh
        );
        assert_eq!(
            f5_plan("logs", true, false, false, false),
            F5Action::Refresh
        );
        assert_eq!(
            f5_plan("processes", false, false, false, false),
            F5Action::None
        );
        assert_eq!(f5_plan("logs", false, true, false, false), F5Action::None);
        assert_eq!(f5_plan("logs", false, false, true, false), F5Action::None);
        assert_eq!(f5_plan("logs", false, false, false, true), F5Action::None);
    }
    fn event(channel: &str, record: u64) -> Event {
        Event {
            record,
            time: 1,
            id: 1,
            level: Level::Error,
            audit: None,
            channel: channel.into(),
            provider: "Disk".into(),
            data: "".into(),
            file: None,
        }
    }
    #[test]
    fn live_failures_keep_other_channels_running_until_all_fail() {
        let channels = vec!["System".to_owned(), "Application".to_owned()];
        let mut failures = Vec::new();
        let first = live_failed(&mut failures, &channels, "System".into(), Failure::Denied);
        assert!(!first);
        assert_eq!(failures, [("System".to_owned(), Failure::Denied)]);
        let second = live_failed(
            &mut failures,
            &channels,
            "Application".into(),
            Failure::Missing,
        );
        assert!(second);
        assert_eq!(failures.len(), 2);
    }

    #[test]
    fn a_closed_channel_ends_the_answer_loop() {
        assert!(Waited::from_signal(None).ends());
        assert!(Waited::Closed.ends());
        assert!(!Waited::from_signal(Some(Signal::Wake)).ends());
        assert!(!Waited::Tick.ends());
    }
    #[test]
    fn a_closed_key_reader_channel_stops_reading_and_shows_a_failure() {
        assert!(key_loading(true));
        assert!(!key_loading(false));
        assert!(key_failed(false, false));
        assert!(!key_failed(true, false));
        assert!(!key_failed(false, true));
    }
    #[test]
    fn older_is_turned_on_and_cleared_by_syncing_the_range() {
        let mut state = LogsState {
            older: true,
            period: Period::Week,
            ..Default::default()
        };
        state.sync_range(100);
        assert!(!state.older);
        assert_eq!(state.range, Period::Week.range(100));
        state.older = true;
        state.period = Period::Custom(10, 20);
        state.sync_range(100);
        assert!(!state.older && state.range == (Some(10), 20));
        assert_eq!(
            super::live::reason(None, Period::Week, None, true),
            Some(super::live::Blocked::Older)
        );
        assert!(close_file_noop(&LogsAction::CloseFile, false));
        assert!(!close_file_noop(&LogsAction::CloseFile, true));
    }
    #[test]
    fn a_custom_period_restarts_as_the_shortest_covering_period() {
        let day = 86_400_000;
        let now = 100 * day;
        let cases = [
            (now - day, LogPeriod::Day),
            (now - 7 * day, LogPeriod::Week),
            (now - 30 * day, LogPeriod::Month),
            (now - 31 * day, LogPeriod::All),
        ];
        for (from, want) in cases {
            assert_eq!(elevate_period(Period::Custom(from, now), now), want);
        }
        assert_eq!(elevate_period(Period::Week, now), LogPeriod::Week);
    }
    #[test]
    fn a_revealed_event_does_not_open_another_security_event_in_its_row() {
        let old = event("Security", 10);
        let next = event("Security", 11);
        let before = [old.clone()];
        let after = [next.clone()];
        let row = Shown {
            rows: vec![0],
            ..Shown::default()
        };
        let old_key = key_at(View::All, &before, &row, 0);
        assert_eq!(
            old_key.as_ref().map(|(c, r)| (&**c, *r)),
            Some(("Security", 10))
        );
        let moved = old_key
            .as_ref()
            .and_then(|(c, r)| reselect(View::All, &after, &row, Some((&**c, *r))));
        assert_eq!(moved, None);
        let mut texts = HashMap::new();
        texts.insert(key_of(&next), Some("body".into()));
        assert_eq!(shown_text(&texts, &next, Some(&key_of(&old))), None);
    }
    #[test]
    fn the_next_range_ends_before_the_current_end_when_oldest_reaches_it() {
        assert_eq!(older_end(100, 200), 100);
        assert_eq!(older_end(200, 200), 199);
        assert_eq!(older_end(300, 200), 199);
    }
    #[test]
    fn a_lowercase_security_channel_withholds_its_text() {
        let private = event("security", 10);
        let mut texts = HashMap::new();
        texts.insert(key_of(&private), Some("secret".into()));
        assert!(security_hidden(None, &private));
        assert_eq!(shown_text(&texts, &private, None), None);
    }
    #[test]
    fn late_generations_are_discarded() {
        assert!(accept_result(3, 3, 7, 7));
        assert!(!accept_result(4, 3, 7, 7));
        assert!(!accept_result(3, 3, 8, 7));
    }
    #[test]
    fn refresh_reloads_the_install_log_view_being_shown() {
        assert_eq!(text_refresh(false, false), TextRefresh::None);
        assert_eq!(text_refresh(false, true), TextRefresh::None);
        assert_eq!(text_refresh(true, false), TextRefresh::List);
        assert_eq!(text_refresh(true, true), TextRefresh::File);
    }
    #[test]
    fn pending_events_are_chosen_until_applied() {
        let old = Arc::new(vec![event("System", 10)]);
        let new = Arc::new(vec![event("System", 11)]);
        let mut state = LogsState {
            events: old.clone(),
            ..Default::default()
        };
        assert!(Arc::ptr_eq(&state.events_to_recompute(), &old));
        state.next_events = Some(new.clone());
        assert!(Arc::ptr_eq(&state.events_to_recompute(), &new));
        state.set_data(new.clone(), Arc::new(Shown::default()));
        assert!(state.next_events.is_none());
        assert!(Arc::ptr_eq(&state.events, &new));
        assert!(Arc::ptr_eq(&state.events_to_recompute(), &new));
    }
    #[test]
    fn selection_follows_the_same_event_and_clears_when_it_is_gone() {
        let events = [event("System", 10), event("Security", 10)];
        let shown = Shown {
            rows: vec![1, 0],
            ..Shown::default()
        };
        let find = |key| reselect(View::All, &events, &shown, key);
        assert_eq!(find(Some(("System", 10))), Some(1));
        assert_eq!(find(Some(("Security", 10))), Some(0));
        assert_eq!(find(Some(("System", 11))), None);
        assert_eq!(find(None), None);
    }
    #[test]
    fn texts_already_held_are_not_asked_for_again() {
        let events = [event("System", 10), event("System", 11)];
        let mut texts = HashMap::new();
        texts.insert(key_of(&events[0]), Some("known".into()));
        let keys = wanted_keys(&events, [0, 1, 1].into_iter(), &texts);
        assert_eq!(keys, [key_of(&events[1])]);
    }
    #[test]
    fn security_text_is_withheld_until_revealed() {
        let private = event("Security", 10);
        let other_security = event("Security", 11);
        let other = event("System", 11);
        let mut texts = HashMap::new();
        texts.insert(key_of(&private), Some("secret".into()));
        texts.insert(key_of(&other_security), Some("hidden".into()));
        texts.insert(key_of(&other), Some("public".into()));
        let revealed = key_of(&private);
        assert_eq!(shown_text(&texts, &private, None), None);
        assert_eq!(
            shown_text(&texts, &private, Some(&revealed)),
            Some("secret")
        );
        assert_eq!(shown_text(&texts, &other_security, Some(&revealed)), None);
        assert_eq!(
            shown_text(&texts, &other_security, Some(&key_of(&other_security))),
            Some("hidden")
        );
        assert_eq!(shown_text(&texts, &other, None), Some("public"));
    }
    #[test]
    fn a_security_event_in_a_file_uses_the_file_key_and_is_withheld() {
        let private = event("Security", 10);
        let file = Path::new("saved.evtx");
        let mut texts = HashMap::new();
        texts.insert(key_in(Some(file), &private), Some("secret".into()));
        assert!(security_hidden_in(Some(file), None, &private));
        assert_eq!(shown_text_in(Some(file), &texts, &private, None), None);
        let channel_key = key_in(None, &private);
        assert!(security_hidden_in(Some(file), Some(&channel_key), &private));
        let revealed = key_in(Some(file), &private);
        assert_eq!(
            shown_text_in(Some(file), &texts, &private, Some(&revealed)),
            Some("secret")
        );
    }
    #[test]
    fn actions_that_leave_the_file_view_close_the_file() {
        let related = related::service("Print").expect("related");
        assert!(closes_file(&LogsAction::Channels(vec!["System".into()])));
        assert!(closes_file(&LogsAction::AllChannels));
        assert!(closes_file(&LogsAction::Related("Print".into(), related)));
        assert!(closes_file(&LogsAction::KeyTopic(known::Topic::LogCleared)));
        assert!(closes_file(&LogsAction::KeyRecent(0)));
        assert!(closes_file(&LogsAction::TextOpen));
        assert!(closes_file(&LogsAction::View(View::Key)));
        assert!(!closes_file(&LogsAction::Period(Period::Day)));
        assert!(!closes_file(&LogsAction::Refresh));
        assert!(!closes_file(&LogsAction::View(View::All)));
        assert!(!closes_file(&LogsAction::View(View::Groups)));
        assert!(!closes_file(&LogsAction::OpenFilter));
        assert!(!closes_file(&LogsAction::FilterProvider("Disk".into())));
        assert!(!closes_file(&LogsAction::FilterApply));
        assert!(!closes_file(&LogsAction::Around(10)));
    }
    fn topic_state(topic: known::Topic) -> LogsState {
        let mut state = LogsState {
            view: View::Key,
            conditions: Conditions {
                query: "disk".into(),
                ..Conditions::default()
            },
            ..LogsState::default()
        };
        let before = state.begin_item_view();
        let (channels, conditions) = super::key::topic_conditions(topic);
        state.view = View::All;
        state.channels = channels;
        state.conditions = conditions;
        state.selected = Some(0);
        state.revealed = Some(key_of(&event("System", 10)));
        state.detail = Some((key_of(&event("System", 10)), Err(Failure::Missing)));
        state.pending_select = Some(("System".into(), 10));
        state.mark_item_view(before);
        state
    }
    #[test]
    fn going_back_from_an_item_view_returns_to_the_view_it_was_opened_from() {
        let mut state = LogsState {
            view: View::Groups,
            ..Default::default()
        };
        let before = state.begin_item_view();
        assert_eq!(before.view, View::Groups);
        state.view = View::All;
        state.mark_item_view(before);
        assert_eq!(state.item_origin_view(), Some(View::Groups));
        assert!(state.in_item_view());
        state.return_page = Some("audit".into());
        state.show_main_view(View::Groups, false);
        assert_eq!(state.view, View::Groups);
        assert!(state.return_page.is_none());
        assert!(!state.in_item_view());

        // The view before the item is what Back switches to.
        let mut state = LogsState::default();
        let before = state.begin_item_view();
        state.view = View::All;
        state.mark_item_view(before);
        let origin = state.item_origin_view().expect("origin view");
        state.show_main_view(origin, false);
        assert_eq!(state.view, View::Key);
    }

    #[test]
    fn marking_a_new_item_view_forgets_the_page_the_old_one_came_from() {
        let mut state = LogsState {
            return_page: Some("audit".into()),
            ..Default::default()
        };
        let before = state.begin_item_view();
        state.mark_item_view(before);
        assert!(state.return_page.is_none());
    }

    #[test]
    fn returning_from_a_topic_card_restores_the_main_view_and_clears_details() {
        let mut state = topic_state(known::Topic::LogCleared);
        let effect = state.show_main_view(View::Key, false);
        assert_eq!(state.view, View::Key);
        assert_eq!(state.channels, ["System", "Application"]);
        assert_eq!(state.period, Period::Week);
        assert_eq!(
            state.conditions,
            Conditions {
                query: "disk".into(),
                ..Conditions::default()
            }
        );
        assert_eq!(state.selected, None);
        assert_eq!(state.detail, None);
        assert_eq!(state.revealed, None);
        assert_eq!(state.pending_select, None);
        assert!(effect.start && effect.sync_range && effect.query_changed);
        assert!(!effect.recompute);
    }
    #[test]
    fn choosing_the_open_all_view_from_a_group_returns_to_the_unfiltered_list() {
        let original = Conditions {
            levels: vec![Level::Error],
            ..Conditions::default()
        };
        let mut state = LogsState {
            view: View::Groups,
            conditions: original.clone(),
            ..LogsState::default()
        };
        let before = state.begin_item_view();
        state.conditions.narrow.ids.push((7031, 7031));
        state
            .conditions
            .narrow
            .providers
            .push("Service Control Manager".into());
        state.view = View::All;
        state.mark_item_view(before);
        let effect = state.show_main_view(View::All, false);
        assert_eq!(state.view, View::All);
        assert_eq!(state.conditions, original);
        assert!(effect.recompute);
        assert!(!effect.start && !effect.sync_range && !effect.query_changed);
    }
    #[test]
    fn returning_from_related_logs_restores_the_previous_filters_and_sources() {
        let mut state = LogsState {
            view: View::Groups,
            channels: vec!["System".into(), "Application".into()],
            period: Period::Week,
            conditions: Conditions {
                query: "svc".into(),
                ..Conditions::default()
            },
            ..LogsState::default()
        };
        let original = state.conditions.clone();
        let before = state.begin_item_view();
        state.view = View::All;
        state.period = Period::Month;
        state.channels = vec!["System".into()];
        let related = related::service("Print").expect("related");
        state.conditions = Conditions::for_related("Print".into(), related);
        state.mark_item_view(before);
        let effect = state.show_main_view(View::All, false);
        assert_eq!(state.view, View::All);
        assert_eq!(state.conditions, original);
        assert_eq!(state.channels, ["System", "Application"]);
        assert_eq!(state.period, Period::Week);
        assert!(effect.start && effect.sync_range && effect.query_changed);
    }
    #[test]
    fn returning_from_around_restores_the_previous_period_scope() {
        let mut state = LogsState {
            view: View::All,
            conditions: Conditions {
                levels: vec![Level::Error],
                ..Conditions::default()
            },
            ..LogsState::default()
        };
        let original = state.conditions.clone();
        state.selected = Some(1);
        let before = state.begin_item_view();
        state.conditions.around(1_000);
        state.mark_item_view(before);
        let effect = state.show_main_view(View::All, false);
        assert_eq!(state.conditions, original);
        assert_eq!(state.selected, None);
        assert!(effect.recompute && !effect.start);
    }
    #[test]
    fn filters_changed_after_opening_an_item_are_kept_when_returning() {
        let mut state = topic_state(known::Topic::LogCleared);
        state.conditions.toggle_level(Level::Information);
        let edited = state.conditions.clone();
        let effect = state.show_main_view(View::All, false);
        assert_eq!(state.view, View::All);
        assert_eq!(state.conditions, edited);
        assert_eq!(state.channels, ["Security", "System"]);
        assert_eq!(effect, MainViewEffect::default());
    }
    #[test]
    fn choosing_a_view_closes_the_installation_log_view() {
        let mut state = LogsState::default();
        state.begin_text_file(PathBuf::from("setup.log"));
        assert!(state.text_open);
        assert!(!state.text.recent.is_empty());
        let effect = state.show_main_view(View::Key, false);
        assert!(!state.text_open);
        assert!(!state.text.recent.is_empty());
        assert_eq!(state.view, View::Key);
        assert!(effect.start && effect.sync_range);
    }
    #[test]
    fn choosing_a_view_closes_a_selected_event_detail() {
        let mut state = LogsState {
            view: View::All,
            selected: Some(2),
            detail: Some((key_of(&event("System", 10)), Err(Failure::Missing))),
            revealed: Some(key_of(&event("System", 10))),
            ..LogsState::default()
        };
        let effect = state.show_main_view(View::All, false);
        assert_eq!(state.view, View::All);
        assert_eq!(state.selected, None);
        assert_eq!(state.detail, None);
        assert_eq!(state.revealed, None);
        assert_eq!(effect, MainViewEffect::default());
    }
    #[test]
    fn a_saved_file_keeps_its_own_view_until_it_is_closed() {
        let mut state = LogsState {
            view: View::Groups,
            conditions: Conditions {
                query: "disk".into(),
                ..Conditions::default()
            },
            ..LogsState::default()
        };
        let original = state.conditions.clone();
        let before = state.begin_item_view();
        state.conditions.narrow.ids.push((7031, 7031));
        state.view = View::All;
        state.mark_item_view(before);
        state.open_file(PathBuf::from("saved.evtx"));
        let effect = state.show_main_view(View::Groups, false);
        assert!(state.file.is_some());
        assert_eq!(state.view, View::Groups);
        assert_eq!(state.conditions, Conditions::default());
        assert_eq!(effect, MainViewEffect::default());
        state.close_file();
        assert_eq!(state.view, View::All);
        assert_eq!(state.conditions.narrow.ids, [(7031, 7031)]);
        state.show_main_view(View::Groups, false);
        assert_eq!(state.view, View::Groups);
        assert_eq!(state.conditions, original);
    }
    #[test]
    fn actions_that_change_the_view_stop_live_and_cancel_its_thread() {
        let actions = [
            LogsAction::View(View::Key),
            LogsAction::Period(Period::Day),
            LogsAction::Channels(vec!["System".into()]),
            LogsAction::Zoom(Some((1, 2))),
            LogsAction::TextOpen,
            LogsAction::OpenFile,
            LogsAction::CloseFile,
            LogsAction::Around(10),
        ];
        let mut state = LogsState::default();
        for action in &actions {
            let cancel = Arc::new(AtomicBool::new(false));
            state.live.start(cancel.clone());
            state.stop_live_for(action);
            assert!(!state.live.on, "{action:?}");
            assert!(cancel.load(Ordering::Relaxed), "{action:?}");
        }
        state.live.start(Arc::new(AtomicBool::new(false)));
        state.stop_live_for(&LogsAction::View(View::Key));
        state.stop_live_for(&LogsAction::View(View::All));
        assert!(!state.live.on);
        let cancel = Arc::new(AtomicBool::new(false));
        state.live.start(cancel.clone());
        state.stop_live_for(&LogsAction::View(View::All));
        state.stop_live_for(&LogsAction::View(View::Groups));
        state.stop_live_for(&LogsAction::FilterApply);
        assert!(state.live.on && !cancel.load(Ordering::Relaxed));
    }
    #[test]
    fn hidden_security_bodies_are_not_requested_until_revealed() {
        let field = event("System", 11);
        let secret = event("Security", 10);
        let events = [field.clone(), secret.clone()];
        let empty = HashMap::new();
        let hidden = wanted_keys_in(None, &events, [0, 1].into_iter(), &empty, None);
        assert_eq!(hidden, [key_of(&field)]);
        let revealed = Some(key_of(&secret));
        let keys = wanted_keys_in(None, &events, [0, 1].into_iter(), &empty, revealed.as_ref());
        assert_eq!(keys, [key_of(&field), key_of(&secret)]);
    }
    #[test]
    fn cancel_keeps_the_oldest_read_while_a_new_read_discards_it() {
        let mut state = LogsState::default();
        let token = state.next_oldest();
        state.generation = state.generation.wrapping_add(1);
        assert!(state.accept_oldest(token, vec![("System".into(), Ok(Some(5)))]));
        let next = state.next_oldest();
        assert!(!state.accept_oldest(token, vec![]));
        assert!(!state.left().accept_oldest(next, vec![]));
    }
    #[test]
    fn around_in_groups_picks_the_groups_last_event_and_all_view() {
        let events = [event("System", 10), event("System", 11)];
        let groups = goodgood_core::event_log::list::groups(&events, &[0, 1], 0, 30);
        let state = LogsState {
            view: View::Groups,
            events: Arc::new(events.to_vec()),
            shown: Arc::new(Shown {
                groups,
                ..Shown::default()
            }),
            ..LogsState::default()
        };
        assert_eq!(
            around_target(&state, 1),
            (View::All, Some(("System".into(), 10)))
        );
    }
    #[test]
    fn a_recompute_keeps_a_newer_live_batch_pending() {
        let old = Arc::new(vec![event("System", 10)]);
        let newer = Arc::new(vec![event("System", 11)]);
        let mut state = LogsState {
            events: old.clone(),
            next_events: Some(newer.clone()),
            ..Default::default()
        };
        state.set_data(old, Arc::new(Shown::default()));
        assert!(matches!(state.next_events.as_ref(), Some(next) if Arc::ptr_eq(next, &newer)));
        state.set_data(newer.clone(), Arc::new(Shown::default()));
        assert!(state.next_events.is_none());
    }
}
