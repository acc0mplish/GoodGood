//! Opening saved event logs and saving the current view and conditions.
use super::*;
use goodgood_core::event_log::csv;
use goodgood_core::event_log::filter::{self, Invalid};
use goodgood_core::event_log::{Filter, Source};
use std::path::{Path, PathBuf};

impl LogsState {
    /// Shows a saved file over the page, remembering this PC's state first.
    #[cfg(test)]
    pub(super) fn open_file(&mut self, path: PathBuf) {
        self.open_files(vec![path]);
    }

    /// Shows one or more saved event log files merged by time. The page's own
    /// channels, period, conditions and view are kept until the files close.
    pub(super) fn open_files(&mut self, paths: Vec<PathBuf>) {
        let Some(first) = paths.first().cloned() else {
            return;
        };
        self.stop_live();
        let _ = self.search.clear();
        if self.file.is_none() {
            self.saved = Some(model::SavedView {
                channels: std::mem::take(&mut self.channels),
                all_channels: self.all_channels,
                period: self.period,
                conditions: std::mem::take(&mut self.conditions),
                view: self.view,
            });
        }
        self.file = Some(first);
        self.files = paths;
        self.period = model::Period::All;
        self.conditions = model::Conditions::default();
        self.channels.clear();
        self.all_channels = false;
        self.latest = None;
        if self.view == model::View::Key {
            self.view = model::View::Groups;
        }
        self.clear_view();
    }

    /// Switches to a text log file view, stopping live updates regardless of file state.
    pub(super) fn begin_text_file(&mut self, path: PathBuf) {
        self.stop_live();
        self.next_oldest();
        self.text_open = true;
        self.text.close();
        self.text.remember(path);
    }

    /// Closes the file and puts this PC's channels, period, conditions and view back.
    pub(super) fn close_file(&mut self) {
        self.stop_live();
        let _ = self.search.clear();
        self.file = None;
        self.files.clear();
        self.latest = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.generation = self.generation.wrapping_add(1);
        if let Some(saved) = self.saved.take() {
            self.channels = saved.channels;
            self.all_channels = saved.all_channels;
            self.period = saved.period;
            self.conditions = saved.conditions;
            self.view = saved.view;
        }
        self.clear_view();
    }

    fn clear_view(&mut self) {
        self.events = Arc::new(Vec::new());
        self.shown = Arc::new(model::Shown::default());
        self.more = false;
        self.failures.clear();
        self.selected = None;
        self.detail = None;
        self.revealed = None;
        self.texts.clear();
        self.pending.clear();
        self.pending_full = None;
        self.last_range = None;
        self.next_events = None;
        self.key_summary = None;
    }

    /// The fresh state after leaving the page; an open file is closed first.
    pub(super) fn left(mut self) -> Self {
        self.close_file();
        let (view, period, tab) = (self.view, self.period, self.tab);
        let (groups_sort, all_sort) = (self.groups_sort, self.all_sort);
        let channels = std::mem::take(&mut self.channels);
        let all_channels = self.all_channels;
        let conditions = std::mem::take(&mut self.conditions);
        let generation = self.generation.wrapping_add(1);
        let oldest_seq = self.oldest_seq.wrapping_add(1);
        let session = self.session.wrapping_add(1);
        let recent = std::mem::take(&mut self.text.recent);
        let other_picked = std::mem::take(&mut self.other_picked);
        let item_return = self.item_return.take();
        let presets = std::mem::take(&mut self.presets);
        let zone = self.zone;
        let (text_generation, follow_run) = self.text.sequence();
        let search_session = self.search.session;
        let live_session = self.live.session;
        let mut next = Self {
            view,
            period,
            groups_sort,
            all_sort,
            channels,
            all_channels,
            conditions,
            tab,
            generation,
            oldest_seq,
            session,
            ..Default::default()
        };
        next.other_picked = other_picked;
        next.item_return = item_return;
        next.presets = presets;
        next.zone = zone;
        next.text.recent = recent;
        next.text.inherit(text_generation, follow_run);
        next.search.session = search_session;
        next.live.session = live_session;
        next
    }

    pub(in crate::frontend) fn source(&self, channel: &str) -> Source {
        source(self.file.as_deref(), channel)
    }
}

/// The one place a read, body or details source is chosen: a file when open.
pub(super) fn source(file: Option<&Path>, channel: &str) -> Source {
    match file {
        Some(path) => Source::File(path.to_path_buf()),
        None => Source::Channel(channel.to_owned()),
    }
}

pub(super) fn key(file: Option<&Path>, event: &Event) -> Key {
    Key::of(&source(file, &event.channel), event)
}

/// Event log files are chosen by extension, ignoring case; other files are text logs.
fn is_event_log(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("evtx"))
}

/// A `.evtx` export needs one channel, or the open file itself.
pub(super) fn can_save_evtx(file: Option<&Path>, channels: &[String]) -> bool {
    file.is_some() || channels.len() == 1
}

/// The current conditions as a Windows event log query.
pub(super) fn export_query(
    conditions: &model::Conditions,
    range: (Option<i64>, i64),
) -> Result<String, Invalid> {
    let (from, to) = match conditions.zoom {
        Some((from, to)) => (Some(from), Some(to)),
        None => (range.0, Some(range.1)),
    };
    let narrow = &conditions.narrow;
    let filter = Filter {
        levels: conditions.levels.clone(),
        audits: conditions.audits.clone(),
        ids: narrow.ids.clone(),
        without_ids: narrow.without_ids.clone(),
        providers: narrow.providers.clone(),
        without_providers: narrow.without_providers.clone(),
        from,
        to,
    };
    filter::xpath(&filter)
}

/// Search text and related-log conditions cannot be written as Windows queries.
pub(super) fn search_ignored(conditions: &model::Conditions) -> bool {
    !conditions.query.trim().is_empty() || conditions.related.is_some()
}

impl Desktop {
    pub(super) fn logs_pick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.logs_spawn_command("logs_pick_open", json!({}), window, cx);
    }

    /// Opens event log file(s) over the page or a text log in the installation
    /// log view. Several `.evtx` files are merged by time.
    pub(in crate::frontend) fn logs_file_open_many(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs_close_dialogs(window, cx);
        let evtx: Vec<PathBuf> = paths
            .iter()
            .filter(|path| is_event_log(path))
            .cloned()
            .collect();
        if !evtx.is_empty() {
            self.logs_event_files_open(evtx, window, cx);
        } else if let Some(path) = paths.into_iter().next() {
            self.logs_text_file_open(path, window, cx);
        }
    }

    pub(in crate::frontend) fn logs_file_open(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs_file_open_many(vec![path], window, cx);
    }

    fn logs_event_files_open(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs.open_files(paths);
        self.logs.text_open = false;
        self.logs.text.close();
        self.logs_set_query(String::new(), window, cx);
        self.logs_sync_range();
        self.logs_start(window, cx);
    }

    fn logs_text_file_open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.logs_drop_file(window, cx);
        self.logs.begin_text_file(path.clone());
        self.text_open(path, cx);
    }

    /// Closes an open file before another action sets its own view and conditions.
    pub(super) fn logs_drop_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.logs.file.is_none() {
            return;
        }
        self.logs.close_file();
        let query = self.logs.conditions.query.clone();
        self.logs_set_query(query, window, cx);
    }

    pub(super) fn logs_close_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.logs.file.is_none() {
            return;
        }
        self.logs_drop_file(window, cx);
        self.logs_sync_range();
        self.logs_start(window, cx);
    }

    fn logs_spawn_command(
        &mut self,
        command: &'static str,
        args: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = self.host.clone();
        let (sender, receiver) = smol::channel::unbounded::<Result<Value, Value>>();
        std::thread::spawn(move || {
            let result = crate::dispatch::invoke(&host, command, args);
            let _ = sender.try_send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(result) = receiver.recv().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.logs_command_done(command, result, window, cx);
                });
            }
        })
        .detach();
    }

    fn logs_command_done(
        &mut self,
        command: &'static str,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            "logs_pick_open" => {
                if let Ok(value) = &result
                    && self.page == "logs"
                {
                    let paths: Vec<PathBuf> = match value {
                        Value::String(path) => vec![PathBuf::from(path)],
                        Value::Array(items) => items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(PathBuf::from)
                            .collect(),
                        _ => Vec::new(),
                    };
                    if !paths.is_empty() {
                        self.logs_file_open_many(paths, window, cx);
                    }
                }
            }
            "logs_save_csv" | "logs_save_evtx" => self.logs_saved(result),
            _ => {}
        }
        cx.notify();
    }

    fn logs_saved(&mut self, result: Result<Value, Value>) {
        let Ok(value) = result else {
            self.notify_toast(widgets::ToastKind::Error, label("logs.file.error.unknown"));
            return;
        };
        match value.get("state").and_then(Value::as_str) {
            Some("cancelled") => {}
            Some("saved") => {
                self.notify_toast(widgets::ToastKind::Success, label("logs.file.saved"));
            }
            Some("failed") => {
                let reason = value.get("reason").and_then(Value::as_str).unwrap_or("");
                let code = value
                    .get("code")
                    .and_then(Value::as_u64)
                    .and_then(|code| u32::try_from(code).ok());
                self.notify_toast(widgets::ToastKind::Error, saved_failure(reason, code));
            }
            _ => self.notify_toast(widgets::ToastKind::Error, label("logs.file.error.unknown")),
        }
    }

    pub(in crate::frontend) fn logs_can_save_evtx(&self) -> bool {
        self.logs.files.len() <= 1 && can_save_evtx(self.logs.file.as_deref(), &self.logs.channels)
    }

    pub(super) fn logs_save_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.logs.view;
        let events = self.logs.events.clone();
        let shown = self.logs.shown.clone();
        let name = save_name(self.logs.file.as_deref(), &self.logs.channels, "csv");
        let host = self.host.clone();
        let zone = self.logs.zone;
        let (sender, receiver) = smol::channel::unbounded::<Result<Value, Value>>();
        std::thread::spawn(move || {
            let text = |key: &str| label(key);
            let time = move |ms: i64| csv_time(ms, zone);
            let content = match view {
                model::View::All => csv::events(&events, &shown.rows, &text, &time),
                model::View::Groups => csv::groups(&events, &shown.groups, &text, &time),
                model::View::Key => csv::events(&events, &shown.rows, &text, &time),
            };
            let args = json!({"name": name, "content": content});
            let result = crate::dispatch::invoke(&host, "logs_save_csv", args);
            let _ = sender.try_send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(result) = receiver.recv().await {
                let _ = this.update_in(cx, |this, _, cx| {
                    this.logs_saved(result);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn logs_save_evtx(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.logs_can_save_evtx() {
            return;
        }
        let query = match export_query(&self.logs.conditions, self.logs.range) {
            Ok(query) => query,
            Err(_) => {
                self.notify_toast(widgets::ToastKind::Error, label("logs.file.error.query"));
                cx.notify();
                return;
            }
        };
        let file = self
            .logs
            .file
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let channel = if file.is_some() {
            None
        } else {
            self.logs.channels.first().cloned()
        };
        let name = save_name(self.logs.file.as_deref(), &self.logs.channels, "evtx");
        let mut body = label("logs.file.confirmOriginal");
        if search_ignored(&self.logs.conditions) {
            body.push('\n');
            body.push_str(&label("logs.file.confirmSearchIgnored"));
        }
        let title = label("logs.file.saveEvtxTitle");
        let confirm = label("logs.file.save");
        self.ask(
            title,
            body,
            confirm,
            false,
            move |this, window, cx| {
                let args = json!({
                    "name": name.clone(),
                    "channel": channel.clone(),
                    "file": file.clone(),
                    "query": query.clone(),
                });
                this.logs_spawn_command("logs_save_evtx", args, window, cx);
            },
            window,
            cx,
        );
    }
}

fn saved_failure(reason: &str, code: Option<u32>) -> String {
    match (reason, code) {
        ("denied", _) => label("logs.file.error.denied"),
        ("missing", _) => label("logs.file.error.missing"),
        ("query", _) => label("logs.file.error.query"),
        ("sameFile", _) => label("logs.file.error.sameFile"),
        ("invalid", _) => label("logs.file.error.invalid"),
        _ => match code {
            Some(code) => tr!(
                "logs.file.error.other",
                code = theme::count(f64::from(code))
            ),
            None => label("logs.file.error.unknown"),
        },
    }
}

fn save_name(file: Option<&Path>, channels: &[String], extension: &str) -> String {
    let base = file
        .and_then(Path::file_stem)
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .map(str::to_owned)
        .or_else(|| channels.first().filter(|_| channels.len() == 1).cloned())
        .unwrap_or_else(|| "logs".to_owned());
    format!("{base}.{extension}")
}

fn csv_time(ms: i64, zone: model::LogZone) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)) else {
        return ms.to_string();
    };
    let local = value.to_offset(zone.offset_at(ms));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute(),
        local.second()
    )
}

#[cfg(test)]
mod tests {
    use super::{can_save_evtx, csv_time, export_query, is_event_log};
    use crate::frontend::logs::LogsState;
    use crate::frontend::logs::model::{Conditions, Period, View};
    use goodgood_core::event_log::Level;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn native_state() -> LogsState {
        LogsState {
            channels: vec!["System".into()],
            period: Period::Week,
            conditions: Conditions {
                query: "disk".into(),
                ..Conditions::default()
            },
            ..LogsState::default()
        }
    }

    #[test]
    fn opening_a_file_uses_defaults_and_closing_restores_the_page() {
        let mut state = native_state();
        let conditions = state.conditions.clone();
        state.open_file(PathBuf::from("saved.evtx"));
        assert_eq!(state.file.as_deref(), Some(Path::new("saved.evtx")));
        assert_eq!(state.period, Period::All);
        assert_eq!(state.conditions, Conditions::default());
        assert!(state.channels.is_empty());
        state.close_file();
        assert!(state.file.is_none());
        assert_eq!(state.period, Period::Week);
        assert_eq!(state.channels, ["System"]);
        assert_eq!(state.conditions, conditions);
    }

    #[test]
    fn opening_a_file_bundles_the_key_view_and_closing_restores_it() {
        let mut state = native_state();
        assert_eq!(state.view, View::Key);
        state.open_file(PathBuf::from("saved.evtx"));
        assert_eq!(state.view, View::Groups);
        state.close_file();
        assert_eq!(state.view, View::Key);
    }

    #[test]
    fn leaving_the_page_closes_the_file_and_keeps_the_native_views() {
        let mut state = native_state();
        let conditions = state.conditions.clone();
        state.open_file(PathBuf::from("saved.evtx"));
        assert!(state.conditions.query.is_empty());
        let left = state.left();
        assert!(left.file.is_none());
        assert_eq!(left.period, Period::Week);
        assert_eq!(left.channels, ["System"]);
        assert_eq!(left.conditions, conditions);
        assert_eq!(left.conditions.query, "disk");
    }

    #[test]
    fn leaving_keeps_text_generations_and_sessions_running() {
        let mut state = native_state();
        state.text.close();
        state.search.clear();
        state.live.start(Arc::new(AtomicBool::new(false)));
        let (text_generation, follow_run) = state.text.sequence();
        let search_session = state.search.session;
        let live_session = state.live.session;
        let left = state.left();
        assert!(text_generation > 0 && follow_run > 0);
        assert_eq!(left.text.sequence(), (text_generation, follow_run));
        assert_eq!(left.search.session, search_session.wrapping_add(1));
        assert_eq!(left.live.session, live_session.wrapping_add(1));
    }

    #[test]
    fn opening_closing_and_leaving_stop_live_and_cancel_its_thread() {
        let mut state = native_state();
        let cancel = Arc::new(AtomicBool::new(false));
        state.live.start(cancel.clone());
        state.open_file(PathBuf::from("saved.evtx"));
        assert!(!state.live.on && cancel.load(Ordering::Relaxed));
        let cancel = Arc::new(AtomicBool::new(false));
        state.live.start(cancel.clone());
        state.close_file();
        assert!(!state.live.on && cancel.load(Ordering::Relaxed));
        let mut state = native_state();
        let cancel = Arc::new(AtomicBool::new(false));
        state.live.start(cancel.clone());
        let left = state.left();
        assert!(!left.live.on && cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn opening_a_text_file_stops_live_even_without_an_event_file() {
        let mut state = native_state();
        let cancel = Arc::new(AtomicBool::new(false));
        state.live.start(cancel.clone());
        let token = state.next_oldest();
        state.begin_text_file(PathBuf::from("setup.log"));
        assert!(state.text_open);
        assert!(!state.live.on && cancel.load(Ordering::Relaxed));
        assert!(!state.accept_oldest(token, vec![]));
    }

    #[test]
    fn evtx_export_needs_one_channel_or_an_open_file() {
        let system = vec!["System".to_owned()];
        let two = vec!["System".to_owned(), "Application".to_owned()];
        assert!(can_save_evtx(Some(Path::new("saved.evtx")), &[]));
        assert!(can_save_evtx(None, &system));
        assert!(!can_save_evtx(None, &two));
        assert!(!can_save_evtx(None, &[]));
    }

    #[test]
    fn file_extension_decides_event_log_or_text_ignoring_case() {
        assert!(is_event_log(Path::new("saved.evtx")));
        assert!(is_event_log(Path::new(r"C:\logs\SAVED.EVTX")));
        assert!(is_event_log(Path::new("Saved.EvTx")));
        assert!(!is_event_log(Path::new("saved.log")));
        assert!(!is_event_log(Path::new("saved.txt")));
        assert!(!is_event_log(Path::new("saved")));
        assert!(!is_event_log(Path::new("saved.evtx.log")));
    }

    #[test]
    fn an_evtx_query_carries_the_period_and_levels() {
        let conditions = Conditions {
            levels: vec![Level::Error],
            audits: Vec::new(),
            ..Conditions::default()
        };
        let query = export_query(&conditions, (Some(0), 1_000)).expect("query");
        assert!(query.contains("Level=2"), "{query}");
        assert!(query.contains("TimeCreated"), "{query}");
        assert!(query.contains("1970-01-01T00:00:00.000Z"), "{query}");
        assert!(query.contains("1970-01-01T00:00:01.000Z"), "{query}");
    }

    #[test]
    fn opening_several_files_keeps_every_path_and_restores_native_state() {
        let mut state = native_state();
        state.open_files(vec![PathBuf::from("a.evtx"), PathBuf::from("b.evtx")]);
        assert_eq!(state.file.as_deref(), Some(Path::new("a.evtx")));
        assert_eq!(state.files.len(), 2);
        assert_eq!(state.period, Period::All);
        assert!(state.channels.is_empty());
        state.close_file();
        assert!(state.files.is_empty());
        assert!(state.file.is_none());
        assert_eq!(state.period, Period::Week);
        assert_eq!(state.channels, ["System"]);
    }

    #[test]
    fn csv_times_follow_the_selected_zone() {
        let ms = 946_684_800_000;
        assert_eq!(
            csv_time(ms, crate::frontend::logs::model::LogZone::Utc),
            "2000-01-01 00:00:00"
        );
        assert_eq!(
            csv_time(ms, crate::frontend::logs::model::LogZone::Fixed(9 * 3600)),
            "2000-01-01 09:00:00"
        );
        assert_eq!(
            csv_time(ms, crate::frontend::logs::model::LogZone::Fixed(-5 * 3600)),
            "1999-12-31 19:00:00"
        );
    }
}
