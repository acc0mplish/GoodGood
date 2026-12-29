//! The rule preview and the rule events dialogs of the settings page.
//!
//! The preview shows what a rule would do to the programs running now and
//! changes nothing: the host works it out when the user opens the dialog or
//! asks again, never from the sampler. The events dialog lists what the rules
//! did lately and polls the host every two seconds while it is open and the
//! window is visible. Both dialogs keep typed replies and build the text of
//! the rows in view only, so a long list costs nothing while it is not drawn.
use super::*;
use goodgood_core::actions::Priority;
use goodgood_core::rules::events::{EventKind, EventsView, RING_CAPACITY, Route, RuleEvent};
use goodgood_core::rules::preview::{Change, PreviewRow, ProcessorSet, RulePreview, Verdict};
use std::ops::Range;

/// Both dialogs share this width and distance from the window's edges.
pub(super) const DIALOG_WIDTH: f32 = 880.;
/// The events dialog's: six columns, two of them sentences.
pub(super) const EVENTS_WIDTH: f32 = 1100.;
pub(super) const DIALOG_EDGE: f32 = 16.;
/// How often the events are asked for again while the dialog is open.
const REFRESH: Duration = Duration::from_secs(2);
/// How long a request may take before another is allowed to start.
const STALLED: Duration = Duration::from_secs(30);
const HEADER_HEIGHT: f32 = 28.;
const EVENT_ROW_HEIGHT: f32 = 28.;
/// A preview row has the program and its number on two lines, and the
/// changes on up to two.
const PREVIEW_ROW_HEIGHT: f32 = 46.;
const CELL_GAP: f32 = 8.;
const ROW_PAD: f32 = 8.;
/// What the dialog's other parts take of its width: the border, the body's
/// padding and the scrollbar's gutter.
const CHROME_WIDTH: f32 = 2. + 48. + scrollbar::SIZE;
/// What the other parts take of its height, so that the list is given the
/// rest of the window.
const CHROME_HEIGHT: f32 = 330.;
const MIN_LIST_HEIGHT: f32 = 140.;
const MAX_LIST_HEIGHT: f32 = 460.;

// ------------------------------------------------------------------ columns

/// How wide a column is.
#[derive(Clone, Copy)]
enum Width {
    /// Its preferred width; it gives way down to `min` when the room is short.
    Fixed(f32),
    /// A share of what the fixed columns leave, by weight.
    Flex(f32),
}

#[derive(Clone, Copy)]
struct Col {
    /// The locale key of its heading.
    label: &'static str,
    width: Width,
    min: f32,
    /// 0 never leaves; of the others, the highest goes first when the room
    /// is short.
    drop: u8,
}

const fn col(label: &'static str, width: Width, min: f32, drop: u8) -> Col {
    Col {
        label,
        width,
        min,
        drop,
    }
}

static PREVIEW_COLUMNS: [Col; 3] = [
    col(
        "settings.rules.preview.columns.process",
        Width::Flex(1.),
        120.,
        0,
    ),
    col(
        "settings.rules.preview.columns.result",
        Width::Fixed(170.),
        110.,
        0,
    ),
    col(
        "settings.rules.preview.columns.changes",
        Width::Flex(2.),
        170.,
        0,
    ),
];

static EVENT_COLUMNS: [Col; 6] = [
    col(
        "settings.rules.events.columns.time",
        Width::Fixed(170.),
        130.,
        0,
    ),
    col(
        "settings.rules.events.columns.rule",
        Width::Flex(1.),
        110.,
        0,
    ),
    col(
        "settings.rules.events.columns.process",
        Width::Fixed(90.),
        70.,
        1,
    ),
    col(
        "settings.rules.events.columns.result",
        Width::Fixed(190.),
        120.,
        0,
    ),
    // What was set and how it was applied are the columns read for an
    // answer: they take the room the others leave, not a width of their own
    // that a long sentence outgrows.
    col(
        "settings.rules.events.columns.actions",
        Width::Flex(7.),
        100.,
        3,
    ),
    col(
        "settings.rules.events.columns.route",
        Width::Flex(4.),
        90.,
        2,
    ),
];

/// The columns that fit in `available` px, with their widths: when the room
/// is short, the columns that can go (`Col::drop`) go one at a time, the
/// highest first, until the rest fit at their least widths; what is left over
/// goes to the fixed columns up to their preferred widths and then, by weight,
/// to the flexible ones. The columns that cannot go keep their least widths
/// even when they do not fit: their cells cut their text short.
fn layout(columns: &[Col], available: f32) -> Vec<(usize, f32)> {
    let gaps = |count: usize| CELL_GAP * count.saturating_sub(1) as f32;
    let need =
        |shown: &[usize]| shown.iter().map(|&at| columns[at].min).sum::<f32>() + gaps(shown.len());
    let mut shown: Vec<usize> = (0..columns.len()).collect();
    while need(&shown) > available {
        let Some(position) = shown
            .iter()
            .enumerate()
            .filter(|&(_, &at)| columns[at].drop > 0)
            .max_by_key(|&(position, &at)| (columns[at].drop, position))
            .map(|(position, _)| position)
        else {
            break;
        };
        shown.remove(position);
    }
    let mut widths: Vec<f32> = shown.iter().map(|&at| columns[at].min).collect();
    let mut spare = (available - gaps(shown.len()) - widths.iter().sum::<f32>()).max(0.);
    for (position, &at) in shown.iter().enumerate() {
        if let Width::Fixed(preferred) = columns[at].width {
            let grow = (preferred - widths[position]).clamp(0., spare);
            widths[position] += grow;
            spare -= grow;
        }
    }
    let weight: f32 = shown
        .iter()
        .filter_map(|&at| match columns[at].width {
            Width::Flex(weight) => Some(weight),
            Width::Fixed(_) => None,
        })
        .sum();
    if weight > 0. {
        for (position, &at) in shown.iter().enumerate() {
            if let Width::Flex(share) = columns[at].width {
                widths[position] += spare * share / weight;
            }
        }
    }
    shown.into_iter().zip(widths).collect()
}

/// The room the cells of a list have in a window `viewport` px wide.
fn list_width(viewport: f32) -> f32 {
    list_width_for(viewport, DIALOG_WIDTH)
}

/// The same for a dialog `dialog` px wide.
fn list_width_for(viewport: f32, dialog: f32) -> f32 {
    let dialog = dialog.min(viewport - 2. * DIALOG_EDGE);
    (dialog - CHROME_WIDTH - 2. * ROW_PAD).max(0.)
}

/// The list's height: what its rows need, within what the window leaves.
fn list_height(viewport: f32, rows: usize, row_height: f32) -> f32 {
    let room = (viewport - CHROME_HEIGHT).clamp(MIN_LIST_HEIGHT, MAX_LIST_HEIGHT);
    (HEADER_HEIGHT + rows as f32 * row_height + 2.).clamp(MIN_LIST_HEIGHT.min(room), room)
}

// -------------------------------------------------------------------- texts

fn digits(value: u64) -> String {
    crate::regional::digits(&value.to_string())
}

/// A plan's name among the plans that were read, when it is one of them and
/// its name is not blank.
fn named_plan<'a>(plans: &'a [Value], guid: &str) -> Option<&'a str> {
    plans
        .iter()
        .find(|plan| text(plan, "guid") == guid)
        .map(|plan| text(plan, "name"))
        .filter(|name| !name.is_empty())
}

/// Runs of consecutive numbers as `(first, last)`.
fn ranges(numbers: &[u8]) -> Vec<(u8, u8)> {
    let mut sorted = numbers.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut runs: Vec<(u8, u8)> = Vec::new();
    for number in sorted {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == number => *last = number,
            _ => runs.push((number, number)),
        }
    }
    runs
}

/// `0–3, 6`: processors as runs.
fn processors_text(set: &ProcessorSet) -> String {
    let list = ranges(&set.processors)
        .into_iter()
        .map(|(first, last)| match last - first {
            0 => first.to_string(),
            1 => format!("{first}, {last}"),
            _ => format!("{first}–{last}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    if set.group == 0 {
        list
    } else {
        tr!(
            "settings.rules.preview.group",
            group = set.group,
            processors = list
        )
    }
}

fn priority_key(priority: Priority) -> &'static str {
    match priority {
        Priority::Idle => "idle",
        Priority::BelowNormal => "belowNormal",
        Priority::Normal => "normal",
        Priority::AboveNormal => "aboveNormal",
        Priority::High => "high",
        Priority::Realtime => "realtime",
    }
}

fn priority_text(priority: Priority) -> String {
    label(&format!("processes.priority.{}", priority_key(priority)))
}

fn on_off(on: bool) -> String {
    label(if on {
        "settings.rules.preview.on"
    } else {
        "settings.rules.preview.off"
    })
}

fn change_text(change: &Change) -> String {
    match change {
        Change::Priority { from, to } => tr!(
            "settings.rules.preview.change.priority",
            from = from.map_or_else(
                || label("settings.rules.preview.change.unknownClass"),
                priority_text
            ),
            to = priority_text(*to)
        ),
        Change::Efficiency { from, to } => tr!(
            "settings.rules.preview.change.efficiency",
            from = on_off(*from),
            to = on_off(*to)
        ),
        Change::Affinity { from, to } => tr!(
            "settings.rules.preview.change.affinity",
            from = processors_text(from),
            to = processors_text(to)
        ),
        Change::CpuCap { percent } => {
            tr!("settings.rules.preview.change.cpuCap", percent = percent)
        }
    }
}

/// What a preview row says will change, on one line.
fn changes_text(row: &PreviewRow) -> String {
    let mut parts: Vec<String> = row.changes.iter().map(change_text).collect();
    if row.affinity_unsupported {
        parts.push(label("settings.rules.preview.change.affinityUnsupported"));
    }
    if parts.is_empty() {
        return label("settings.rules.preview.change.none");
    }
    parts.join(&label("settings.rules.preview.separator"))
}

fn verdict_key(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::WillChange => "willChange",
        Verdict::AlreadySet => "alreadySet",
        Verdict::ViaService => "viaService",
        Verdict::LikelyDenied => "likelyDenied",
        Verdict::LikelyFailed => "likelyFailed",
        Verdict::Unsupported => "unsupported",
        Verdict::Unknown => "unknown",
    }
}

fn kind_key(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Applied => "applied",
        EventKind::Denied => "denied",
        EventKind::Unsupported => "unsupported",
        EventKind::Failed => "failed",
        EventKind::PowerApplied => "powerApplied",
        EventKind::PowerReleased => "powerReleased",
        EventKind::PowerUserChanged => "powerUserChanged",
        EventKind::PowerFailed => "powerFailed",
        EventKind::PowerSuperseded => "powerSuperseded",
    }
}

fn route_key(route: Route) -> &'static str {
    match route {
        Route::Local => "local",
        Route::Service => "service",
        Route::LocalFallback => "localFallback",
    }
}

/// What the event's rule tried to change, as a list.
fn attempted_text(event: &RuleEvent) -> String {
    let Some(attempted) = event.attempted else {
        return label("format.missing");
    };
    let names: Vec<String> = [
        (attempted.priority, "priority"),
        (attempted.efficiency, "efficiency"),
        (attempted.affinity, "affinity"),
        (attempted.cpu_cap, "cpuCap"),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, key)| label(&format!("settings.rules.events.action.{key}")))
    .collect();
    if names.is_empty() {
        label("format.missing")
    } else {
        names.join(&label("settings.rules.events.action.separator"))
    }
}

/// Whose process the event is about: its number, how many more of the same
/// round it stands for, or nothing for a power request.
fn process_text(event: &RuleEvent) -> String {
    match (event.pid, event.count) {
        (Some(pid), _) => pid.to_string(),
        (None, Some(count)) => tr!("settings.rules.events.more", count = count),
        (None, None) => label("format.missing"),
    }
}

fn is_problem(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Denied | EventKind::Failed | EventKind::PowerFailed
    )
}

/// The events that match `query` (a part of the rule's executable name or of
/// the process number), newest first, as positions in `events`, which hold
/// the oldest first.
fn order_events(events: &[RuleEvent], query: &str) -> Vec<u32> {
    let query = query.trim().to_lowercase();
    (0..events.len())
        .rev()
        .filter(|&at| {
            query.is_empty() || {
                let event = &events[at];
                event.rule_name.to_lowercase().contains(&query)
                    || event
                        .pid
                        .is_some_and(|pid| pid.to_string().contains(&query))
            }
        })
        .map(|at| at as u32)
        .collect()
}

/// Adds the events of a reply that come after the last one held, and keeps
/// at most the host's capacity, dropping the oldest.
fn merge_events(held: &mut Vec<RuleEvent>, reply: Vec<RuleEvent>) -> usize {
    let last = held.last().map_or(0, |event| event.seq);
    let before = held.len();
    held.extend(reply.into_iter().filter(|event| event.seq > last));
    let added = held.len() - before;
    if held.len() > RING_CAPACITY {
        held.drain(..held.len() - RING_CAPACITY);
    }
    added
}

// ------------------------------------------------------------------- state

enum Content {
    Loading,
    Failed(String),
    Ready(Arc<RulePreview>),
}

/// The open preview: the rule asked about and what the host answered.
pub(in crate::frontend) struct PreviewState {
    /// Tells this opening from an earlier one: a reply of another is dropped.
    generation: u64,
    rule_id: String,
    asked: Option<Instant>,
    loading: bool,
    content: Content,
    list: UniformListScrollHandle,
}

/// The open events dialog.
pub(in crate::frontend) struct EventsState {
    generation: u64,
    /// Oldest first.
    events: Arc<Vec<RuleEvent>>,
    /// The matching events, newest first, as positions in `events`.
    order: Arc<Vec<u32>>,
    query: String,
    asked: Option<Instant>,
    loading: bool,
    /// An answer has come at least once.
    loaded: bool,
    failed: Option<String>,
    list: UniformListScrollHandle,
}

impl Desktop {
    // ------------------------------------------------------------ preview

    /// Makes the state of a preview for the rule in `args`. Called as the
    /// dialog opens, before it is shown.
    pub(super) fn rule_preview_prepare(&mut self, args: &Value) {
        self.ui.rule_preview_generation += 1;
        self.ui.rule_preview = Some(PreviewState {
            generation: self.ui.rule_preview_generation,
            rule_id: text(args, "id").to_owned(),
            asked: None,
            loading: false,
            content: Content::Loading,
            list: UniformListScrollHandle::new(),
        });
    }

    /// Asks the host for the preview. Called once the dialog is shown, and
    /// again by its refresh button.
    pub(super) fn rule_preview_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.options.fixture.is_none();
        let rules = values(&self.data["settings"]["rules"]).to_vec();
        let Some(state) = self.ui.rule_preview.as_mut() else {
            return;
        };
        if state.loading && state.asked.is_some_and(|asked| asked.elapsed() < STALLED) {
            return;
        }
        let args = json!({
            "rules": rules,
            "ruleId": state.rule_id,
            "generation": state.generation,
        });
        state.loading = live;
        state.asked = Some(Instant::now());
        state.content = Content::Loading;
        if live {
            self.request("preview_rules", args, None, window, cx);
        } else if let Some(reply) = self.data.get("rulePreview").cloned() {
            // A fixture answers no request; it carries the reply itself.
            self.rule_preview_arrived(&args, Ok(reply), cx);
        }
        cx.notify();
    }

    /// The reply of `preview_rules`.
    pub(in crate::frontend) fn rule_preview_arrived(
        &mut self,
        args: &Value,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.rule_preview.as_mut() else {
            return;
        };
        if args["generation"].as_u64() != Some(state.generation) {
            return;
        }
        state.loading = false;
        state.content = match result {
            Ok(value) => match serde_json::from_value::<RulePreview>(value) {
                Ok(preview) => Content::Ready(Arc::new(preview)),
                Err(error) => Content::Failed(error.to_string()),
            },
            Err(error) => Content::Failed(
                error["message"]
                    .as_str()
                    .or_else(|| error.as_str())
                    .unwrap_or_default()
                    .to_owned(),
            ),
        };
        cx.notify();
    }

    /// What the dialog's closing leaves behind: nothing. A reply still on its
    /// way finds no state.
    pub(super) fn rule_preview_closed(&mut self) {
        self.ui.rule_preview = None;
    }

    // ------------------------------------------------------------- events

    pub(super) fn rule_events_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ui.rule_events_generation += 1;
        self.ui.rule_events = Some(EventsState {
            generation: self.ui.rule_events_generation,
            events: Arc::default(),
            order: Arc::default(),
            query: String::new(),
            asked: None,
            loading: false,
            loaded: false,
            failed: None,
            list: UniformListScrollHandle::new(),
        });
        self.form("ruleEventsSearch", "", window, cx);
        if let Some(input) = self.forms.get("ruleEventsSearch").cloned() {
            self.ui.input_subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, input, event, _window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let query = input.read(cx).value().to_string();
                        this.rule_events_query(query, cx);
                    }
                },
            ));
        }
    }

    /// Reads the events and starts the timer that keeps them current. Called
    /// once the dialog is shown.
    pub(super) fn rule_events_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(generation) = self.ui.rule_events.as_ref().map(|state| state.generation) else {
            return;
        };
        if let Some(input) = self.forms.get("ruleEventsSearch") {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        if self.options.fixture.is_some() {
            // A fixture answers no request; it carries the reply itself.
            if let Some(reply) = self.data.get("ruleEvents").cloned() {
                let args = json!({"generation": generation});
                self.rule_events_arrived(&args, Ok(reply), cx);
            }
            return;
        }
        self.rule_events_read(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                smol::Timer::after(REFRESH).await;
                let keep = this.update_in(cx, |this, window, cx| {
                    this.rule_events_tick(generation, window, cx)
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The timer: asks again while the window is shown. Ends (false) with the
    /// dialog.
    fn rule_events_tick(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let shown = self.modal.as_ref().is_some_and(|m| m.kind == "ruleEvents");
        if !self
            .ui
            .rule_events
            .as_ref()
            .is_some_and(|state| state.generation == generation)
        {
            return false;
        }
        if !shown {
            self.ui.rule_events = None;
            return false;
        }
        let visible = self
            .host
            .get_window("main")
            .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false));
        if visible {
            self.rule_events_read(window, cx);
        }
        true
    }

    fn rule_events_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.ui.rule_events.as_mut() else {
            return;
        };
        if state.loading && state.asked.is_some_and(|asked| asked.elapsed() < STALLED) {
            return;
        }
        let since = state.events.last().map_or(0, |event| event.seq);
        let args = json!({"since": since, "generation": state.generation});
        state.loading = true;
        state.asked = Some(Instant::now());
        self.request("rule_events", args, None, window, cx);
    }

    /// The reply of `rule_events`: the events after the last one held.
    pub(in crate::frontend) fn rule_events_arrived(
        &mut self,
        args: &Value,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.rule_events.as_mut() else {
            return;
        };
        if args["generation"].as_u64() != Some(state.generation) {
            return;
        }
        state.loading = false;
        state.loaded = true;
        let reply = match result {
            Ok(value) => match serde_json::from_value::<EventsView>(value) {
                Ok(reply) => reply,
                Err(error) => {
                    state.failed = Some(error.to_string());
                    cx.notify();
                    return;
                }
            },
            Err(error) => {
                state.failed = Some(
                    error["message"]
                        .as_str()
                        .or_else(|| error.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                );
                cx.notify();
                return;
            }
        };
        state.failed = None;
        let events = Arc::make_mut(&mut state.events);
        if merge_events(events, reply.events) > 0 || state.order.len() != events.len() {
            state.order = Arc::new(order_events(&state.events, &state.query));
            cx.notify();
        }
    }

    fn rule_events_query(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(state) = self.ui.rule_events.as_mut() else {
            return;
        };
        if state.query == query {
            return;
        }
        state.order = Arc::new(order_events(&state.events, &query));
        state.query = query;
        cx.notify();
    }

    pub(super) fn rule_events_closed(&mut self) {
        self.ui.rule_events = None;
    }

    // ------------------------------------------------------------- views

    /// A boxed remark above the list.
    fn rule_note(&self, text: String) -> AnyElement {
        let p = self.palette;
        div()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .child(text)
            .into_any_element()
    }

    /// A message in the place of the list, as tall as the list would be so
    /// that the dialog keeps its size.
    fn rule_panel(&self, height: f32, glyph: &str, text: String) -> Div {
        let p = self.palette;
        div()
            .h(px(height))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(24.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .child(icon(glyph, p.muted).size(px(20.)).flex_shrink_0())
            .child(
                div()
                    .max_w(px(520.))
                    .text_center()
                    .text_color(p.muted)
                    .child(text),
            )
    }

    /// The footer: a remark on the left and the close button.
    fn rule_footer(&self, id: u64, hint: String, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        self.dialog_footer()
            .line_height(relative(1.4))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::font(12.))
                    .text_color(p.faint)
                    .child(hint),
            )
            .child(
                self.btn(
                    format!("modal-{id}-close"),
                    label("common.close"),
                    None,
                    Tone::Plain,
                )
                .min_w(px(96.))
                .track_focus(&self.primary_focus(id, cx))
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            )
    }

    /// The headings of a list.
    fn rule_header(&self, heads: &'static [Col], shown: &[(usize, f32)]) -> Div {
        let p = self.palette;
        div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(CELL_GAP))
            .px(px(ROW_PAD))
            .border_b_1()
            .border_color(p.stroke)
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .children(shown.iter().map(|&(at, width)| {
                div()
                    .w(px(width))
                    .flex_shrink_0()
                    .min_w_0()
                    .truncate()
                    .child(label(heads[at].label))
            }))
    }

    /// The frame around a header and the rows in view.
    fn rule_frame(
        &self,
        scroll_id: &'static str,
        header: Div,
        rows: UniformList,
        list: &UniformListScrollHandle,
        height: f32,
    ) -> AnyElement {
        let p = self.palette;
        let base = list.0.borrow().base_handle.clone();
        div()
            .h(px(height))
            .flex()
            .flex_col()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(rows)
                    .child(scrollbar::scrollbar(scroll_id, &base, p.dark)),
            )
            .into_any_element()
    }

    /// The name of a power plan the rule asks for, as the rule cards give it.
    /// The plans are read once the rules are first shown: a preview opened
    /// before that read answers, or after it failed, names none of them.
    fn plan_name(&self, guid: &str) -> String {
        let schemes = self
            .data
            .get("powerSchemes")
            .cloned()
            .unwrap_or(Value::Null);
        named_plan(values(&schemes["plans"]), guid)
            .map(str::to_owned)
            .unwrap_or_else(|| label("settings.rules.power.unknown"))
    }

    pub(super) fn rule_preview_dialog(
        &mut self,
        dialog: Dialog,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let viewport = window.viewport_size();
        let (room, high) = (
            list_width(f32::from(viewport.width)),
            f32::from(viewport.height),
        );
        let hint = label("settings.rules.preview.estimate");
        let Some(state) = self.ui.rule_preview.as_ref() else {
            return dialog
                .child(
                    self.dialog_body(id).child(
                        div()
                            .px(px(24.))
                            .py(px(22.))
                            .child(self.dialog_title(modal.title.clone(), cx)),
                    ),
                )
                .footer(self.measure(id, 1).child(self.rule_footer(id, hint, cx)));
        };
        let rule_id = state.rule_id.clone();
        let list = state.list.clone();
        let loading = state.loading;
        let shown = layout(&PREVIEW_COLUMNS, room);
        let refresh = self
            .btn(
                format!("modal-{id}-refresh"),
                label("settings.rules.preview.refresh"),
                Some("RefreshIcon"),
                Tone::Plain,
            )
            .inert(loading)
            .on_click(cx.listener(|this, _, window, cx| this.rule_preview_read(window, cx)));

        let mut notes: Vec<AnyElement> = Vec::new();
        let mut summary: Option<String> = None;
        let body =
            match &state.content {
                Content::Loading => self
                    .rule_panel(
                        list_height(high, 3, PREVIEW_ROW_HEIGHT),
                        "InfoIcon",
                        label("settings.rules.preview.loading"),
                    )
                    .child(
                        div()
                            .mt(px(10.))
                            .w(px(180.))
                            .child(self.progress_bar(None, cx)),
                    )
                    .into_any_element(),
                Content::Failed(error) => self
                    .rule_panel(
                        list_height(high, 3, PREVIEW_ROW_HEIGHT),
                        "InfoIcon",
                        tr!("settings.rules.preview.failed", error = error),
                    )
                    .into_any_element(),
                Content::Ready(preview) => {
                    let rows: Arc<Vec<PreviewRow>> = Arc::new(
                        preview
                            .rows
                            .iter()
                            .filter(|row| row.rule_id == rule_id)
                            .cloned()
                            .collect(),
                    );
                    let rule = preview.rules.iter().find(|rule| rule.rule_id == rule_id);
                    let power: Vec<String> = preview
                        .power
                        .iter()
                        .filter(|entry| entry.rule_id == rule_id)
                        .map(|entry| {
                            let mut details: Vec<String> = Vec::new();
                            if let Some(plan) = &entry.power_plan {
                                details.push(tr!(
                                    "settings.rules.preview.power.plan",
                                    plan = self.plan_name(plan)
                                ));
                            }
                            if let Some(keep) = entry.keep_awake {
                                details.push(tr!(
                                    "settings.rules.preview.power.keepAwake",
                                    kind = label(match keep {
                                        goodgood_core::power::KeepAwake::System =>
                                            "settings.rules.keepAwake.system",
                                        goodgood_core::power::KeepAwake::Display =>
                                            "settings.rules.keepAwake.display",
                                    })
                                ));
                            }
                            tr!(
                                "settings.rules.preview.power.running",
                                details = details.join(&label("settings.rules.preview.separator"))
                            )
                        })
                        .collect();
                    let matched = rule.map_or(0, |rule| u64::from(rule.matched));
                    let mut parts = vec![tr!("settings.rules.preview.summary", count = matched)];
                    let verdicts = [
                        Verdict::WillChange,
                        Verdict::ViaService,
                        Verdict::AlreadySet,
                        Verdict::LikelyDenied,
                        Verdict::LikelyFailed,
                        Verdict::Unsupported,
                        Verdict::Unknown,
                    ];
                    for verdict in verdicts {
                        let count = rows.iter().filter(|row| row.verdict == verdict).count();
                        if count > 0 {
                            parts.push(format!(
                                "{} {}",
                                label(&format!(
                                    "settings.rules.preview.verdict.{}",
                                    verdict_key(verdict)
                                )),
                                digits(count as u64)
                            ));
                        }
                    }
                    summary = Some(parts.join(" · "));
                    if let Some(rule) = rule {
                        if rule.shadowed {
                            notes.push(self.rule_note(label("settings.rules.preview.shadowed")));
                        }
                        if rule.affinity_unsupported {
                            notes.push(self.rule_note(label(
                                "settings.rules.preview.note.affinityUnsupported",
                            )));
                        }
                        if rule.truncated {
                            notes.push(self.rule_note(tr!(
                                "settings.rules.preview.truncated",
                                shown = digits(rows.len() as u64),
                                total = digits(matched)
                            )));
                        }
                    }
                    notes.extend(power.into_iter().map(|line| self.rule_note(line)));
                    if rows.is_empty() {
                        let none = if rule.is_some_and(|rule| rule.shadowed) {
                            "settings.rules.preview.shadowedEmpty"
                        } else if rule.is_some_and(|rule| !rule.active) {
                            "settings.rules.preview.noAction"
                        } else {
                            "settings.rules.preview.empty"
                        };
                        self.rule_panel(
                            list_height(high, 2, PREVIEW_ROW_HEIGHT),
                            "InfoIcon",
                            label(none),
                        )
                        .into_any_element()
                    } else {
                        let height = list_height(high, rows.len(), PREVIEW_ROW_HEIGHT);
                        self.preview_table(rows, shown, list, height)
                    }
                }
            };
        dialog
            .child(
                self.dialog_body(id).child(
                    div()
                        .pt(px(22.))
                        .pl(px(24.))
                        .pr(px(24. + scrollbar::SIZE))
                        .pb(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .line_height(relative(1.4))
                        .child(self.dialog_title(modal.title.clone(), cx))
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .text_color(p.muted)
                                .child(label("settings.rules.preview.desc")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .child(refresh),
                        )
                        .children(summary.map(|summary| {
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(summary)
                        }))
                        .children(notes)
                        .child(body),
                ),
            )
            .footer(self.measure(id, 1).child(self.rule_footer(id, hint, cx)))
    }

    /// The rows of a preview: the program and its number, how applying the
    /// rule is expected to end, and what changes.
    fn preview_table(
        &self,
        rows: Arc<Vec<PreviewRow>>,
        shown: Vec<(usize, f32)>,
        list: UniformListScrollHandle,
        height: f32,
    ) -> AnyElement {
        let p = self.palette;
        let header = self.rule_header(&PREVIEW_COLUMNS, &shown);
        let count = rows.len();
        let items = uniform_list("rule-preview-rows", count, {
            move |range: Range<usize>, _window, _cx| {
                range
                    .filter_map(|index| {
                        let row = rows.get(index)?;
                        let verdict = match row.verdict {
                            Verdict::LikelyDenied | Verdict::LikelyFailed => p.danger,
                            Verdict::AlreadySet | Verdict::Unsupported | Verdict::Unknown => {
                                p.muted
                            }
                            _ => p.ink,
                        };
                        let cells: Vec<AnyElement> = shown
                            .iter()
                            .map(|&(at, width)| {
                                let cell = div().w(px(width)).flex_shrink_0().min_w_0();
                                match at {
                                    0 => cell
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().child(row.name.clone()))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(theme::font(11.))
                                                .text_color(p.faint)
                                                .child(tr!("details.inspect.pid", pid = row.pid)),
                                        )
                                        .into_any_element(),
                                    1 => cell
                                        .text_color(verdict)
                                        .line_clamp(2)
                                        .child(label(&format!(
                                            "settings.rules.preview.verdict.{}",
                                            verdict_key(row.verdict)
                                        )))
                                        .into_any_element(),
                                    _ => cell
                                        .line_clamp(2)
                                        .child(changes_text(row))
                                        .into_any_element(),
                                }
                            })
                            .collect();
                        Some(
                            div()
                                .id(("rule-preview-row", index))
                                .h(px(PREVIEW_ROW_HEIGHT))
                                .flex()
                                .items_center()
                                .gap(px(CELL_GAP))
                                .px(px(ROW_PAD))
                                .text_size(theme::font(12.))
                                .text_color(p.ink)
                                .hover(move |style| style.bg(p.hover))
                                .children(cells),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        })
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&list);
        self.rule_frame("rule-preview-scrollbar", header, items, &list, height)
    }

    pub(super) fn rule_events_dialog(
        &mut self,
        dialog: Dialog,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let viewport = window.viewport_size();
        let (room, high) = (
            list_width_for(f32::from(viewport.width), EVENTS_WIDTH),
            f32::from(viewport.height),
        );
        let recording = boolean(&self.data["settings"], "history");
        let hint = label(if recording {
            "settings.rules.events.recording.on"
        } else {
            "settings.rules.events.recording.off"
        });
        let Some(state) = self.ui.rule_events.as_ref() else {
            return dialog
                .child(
                    self.dialog_body(id).child(
                        div()
                            .px(px(24.))
                            .py(px(22.))
                            .child(self.dialog_title(modal.title.clone(), cx)),
                    ),
                )
                .footer(self.measure(id, 1).child(self.rule_footer(id, hint, cx)));
        };
        let events = state.events.clone();
        let order = state.order.clone();
        let list = state.list.clone();
        let filtered = !state.query.trim().is_empty();
        let shown = layout(&EVENT_COLUMNS, room);
        let search = self.forms.get("ruleEventsSearch").map(|input| {
            self.text_field(
                input,
                widgets::input(input).cleanable(true),
                Field::Boxed,
                label("settings.rules.events.search").into(),
                true,
                window,
                cx,
            )
            .flex_1()
            .min_w(px(180.))
        });
        let summary = state.loaded.then(|| {
            if filtered {
                tr!(
                    "settings.rules.events.summary.shown",
                    shown = digits(order.len() as u64),
                    total = digits(events.len() as u64)
                )
            } else {
                tr!(
                    "settings.rules.events.summary.total",
                    count = events.len() as u64
                )
            }
        });
        let body = if let Some(error) = state.failed.clone().filter(|_| events.is_empty()) {
            self.rule_panel(
                list_height(high, 3, EVENT_ROW_HEIGHT),
                "InfoIcon",
                tr!("settings.rules.events.failed", error = error),
            )
            .into_any_element()
        } else if !state.loaded {
            self.rule_panel(
                list_height(high, 3, EVENT_ROW_HEIGHT),
                "InfoIcon",
                label("settings.rules.events.loading"),
            )
            .child(
                div()
                    .mt(px(10.))
                    .w(px(180.))
                    .child(self.progress_bar(None, cx)),
            )
            .into_any_element()
        } else if order.is_empty() {
            self.rule_panel(
                list_height(high, 2, EVENT_ROW_HEIGHT),
                "InfoIcon",
                label(if events.is_empty() {
                    "settings.rules.events.empty"
                } else {
                    "settings.rules.events.noMatch"
                }),
            )
            .into_any_element()
        } else {
            let height = list_height(high, order.len(), EVENT_ROW_HEIGHT);
            self.events_table(events, order, shown, list, height)
        };
        let note = state
            .failed
            .clone()
            .filter(|_| !state.events.is_empty())
            .map(|error| self.rule_note(tr!("settings.rules.events.failed", error = error)));
        dialog
            .child(
                self.dialog_body(id).child(
                    div()
                        .pt(px(22.))
                        .pl(px(24.))
                        .pr(px(24. + scrollbar::SIZE))
                        .pb(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .line_height(relative(1.4))
                        .child(self.dialog_title(modal.title.clone(), cx))
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .text_color(p.muted)
                                .child(label("settings.rules.events.desc")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .children(search),
                        )
                        .children(summary.map(|summary| {
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(summary)
                        }))
                        .children(note)
                        .child(body),
                ),
            )
            .footer(self.measure(id, 1).child(self.rule_footer(id, hint, cx)))
    }

    /// The rows of the events: when, which rule, which process, what came of
    /// it, what the rule tried to change and who did the work.
    fn events_table(
        &self,
        events: Arc<Vec<RuleEvent>>,
        order: Arc<Vec<u32>>,
        shown: Vec<(usize, f32)>,
        list: UniformListScrollHandle,
        height: f32,
    ) -> AnyElement {
        let p = self.palette;
        let header = self.rule_header(&EVENT_COLUMNS, &shown);
        let count = order.len();
        let items = uniform_list("rule-event-rows", count, {
            move |range: Range<usize>, _window, cx| {
                let mono = theme::mono_font(cx);
                range
                    .filter_map(|index| {
                        let event = events.get(*order.get(index)? as usize)?;
                        let kind = label(&format!(
                            "settings.rules.events.kind.{}",
                            kind_key(event.kind)
                        ));
                        let route = event.route.map_or_else(
                            || label("format.missing"),
                            |route| {
                                label(&format!("settings.rules.events.route.{}", route_key(route)))
                            },
                        );
                        let when = pages::date_time(event.at as f64);
                        let full = format!("{when} · {} · {kind}", event.rule_name);
                        let cells: Vec<AnyElement> = shown
                            .iter()
                            .map(|&(at, width)| {
                                let cell = div().w(px(width)).flex_shrink_0().min_w_0().truncate();
                                match at {
                                    0 => cell
                                        .text_color(p.muted)
                                        .font_features(theme::tabular())
                                        .child(when.clone())
                                        .into_any_element(),
                                    1 => cell.child(event.rule_name.clone()).into_any_element(),
                                    2 => cell
                                        .text_color(p.muted)
                                        .when(event.pid.is_some(), |cell| {
                                            cell.font_family(mono.clone())
                                        })
                                        .child(process_text(event))
                                        .into_any_element(),
                                    3 => cell
                                        .text_color(if is_problem(event.kind) {
                                            p.danger
                                        } else {
                                            p.ink
                                        })
                                        .child(kind.clone())
                                        .into_any_element(),
                                    4 => cell
                                        .text_color(p.muted)
                                        .child(attempted_text(event))
                                        .into_any_element(),
                                    _ => cell
                                        .text_color(p.muted)
                                        .child(route.clone())
                                        .into_any_element(),
                                }
                            })
                            .collect();
                        Some(
                            div()
                                .id(("rule-event-row", index))
                                .h(px(EVENT_ROW_HEIGHT))
                                .flex()
                                .items_center()
                                .gap(px(CELL_GAP))
                                .px(px(ROW_PAD))
                                .text_size(theme::font(12.))
                                .text_color(p.ink)
                                .hover(move |style| style.bg(p.hover))
                                .tooltip(move |window, cx| {
                                    widgets::tooltip(full.clone(), window, cx)
                                })
                                .children(cells),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        })
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&list);
        self.rule_frame("rule-event-scrollbar", header, items, &list, height)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CELL_GAP, Col, DIALOG_EDGE, DIALOG_WIDTH, EVENT_COLUMNS, EVENTS_WIDTH, MAX_LIST_HEIGHT,
        MIN_LIST_HEIGHT, PREVIEW_COLUMNS, Width, layout, list_height, list_width, list_width_for,
        merge_events, named_plan, order_events, ranges,
    };
    use goodgood_core::rules::events::{EventKind, EventsView, RING_CAPACITY, RuleEvent};
    use goodgood_core::rules::preview::RulePreview;
    use serde_json::json;

    #[test]
    fn a_plan_the_rules_have_not_listed_stays_unnamed() {
        // Before the plans were read, and after a failed read, there are none.
        let guid = "381b4222-f694-41f0-9685-ff5bb260df2e";
        assert_eq!(named_plan(&[], guid), None);
        let plans = [
            json!({"guid": guid, "name": "Plan A"}),
            json!({"guid": "other", "name": ""}),
        ];
        assert_eq!(named_plan(&plans, guid), Some("Plan A"));
        assert_eq!(named_plan(&plans, "other"), None);
        assert_eq!(named_plan(&plans, "absent"), None);
    }

    fn widths(columns: &[Col], available: f32) -> Vec<(usize, f32)> {
        layout(columns, available)
    }

    fn total(shown: &[(usize, f32)]) -> f32 {
        shown.iter().map(|(_, width)| width).sum::<f32>()
            + CELL_GAP * shown.len().saturating_sub(1) as f32
    }

    fn event(seq: u64, rule: &str, pid: Option<u32>) -> RuleEvent {
        RuleEvent {
            seq,
            at: 1_800_000_000_000 + seq as i64,
            kind: EventKind::Applied,
            rule_id: format!("id-{rule}"),
            rule_name: rule.into(),
            pid,
            attempted: None,
            route: None,
            count: None,
        }
    }

    #[test]
    fn a_wide_window_shows_every_column_and_fills_the_row() {
        for columns in [&PREVIEW_COLUMNS[..], &EVENT_COLUMNS[..]] {
            let shown = widths(columns, 780.);
            assert_eq!(shown.len(), columns.len());
            assert!((total(&shown) - 780.).abs() < 0.01, "{}", total(&shown));
            // Nothing is narrower than its least width.
            assert!(shown.iter().all(|&(at, width)| width >= columns[at].min));
        }
    }

    #[test]
    fn a_narrow_window_drops_the_least_important_columns_first() {
        // Without the actions (3), route (2) and process (1) columns the
        // rest need 130 + 110 + 120 + 16 gaps = 376.
        let shown = widths(&EVENT_COLUMNS, 380.);
        let kept: Vec<usize> = shown.iter().map(|&(at, _)| at).collect();
        assert_eq!(kept, [0, 1, 3]);
        // A little more room brings the process column back before the others.
        let shown = widths(&EVENT_COLUMNS, 460.);
        let kept: Vec<usize> = shown.iter().map(|&(at, _)| at).collect();
        assert_eq!(kept, [0, 1, 2, 3]);
        for room in [380., 460.] {
            assert!(total(&widths(&EVENT_COLUMNS, room)) <= room + 0.01);
        }
    }

    #[test]
    fn the_events_dialog_leaves_room_for_what_was_set_and_how() {
        // In a window wide enough for the events dialog's own width, the two
        // columns of sentences are not left at their least widths.
        let room = list_width_for(EVENTS_WIDTH + 2. * DIALOG_EDGE, EVENTS_WIDTH);
        assert!(room > list_width(DIALOG_WIDTH + 2. * DIALOG_EDGE));
        let by = |at: usize| {
            widths(&EVENT_COLUMNS, room)
                .into_iter()
                .find(|(shown, _)| *shown == at)
                .map(|(_, width)| width)
                .unwrap()
        };
        assert!(by(4) >= 230., "{}", by(4));
        assert!(by(5) >= 165., "{}", by(5));
        // In a narrower window every column keeps at least its least width.
        for room in [500., 700., 900.] {
            for (at, width) in widths(&EVENT_COLUMNS, room) {
                assert!(width >= EVENT_COLUMNS[at].min, "{room}: {at} {width}");
            }
        }
    }

    #[test]
    fn the_columns_that_cannot_go_keep_their_least_widths_when_nothing_fits() {
        let shown = widths(&PREVIEW_COLUMNS, 100.);
        assert_eq!(shown.len(), PREVIEW_COLUMNS.len());
        for &(at, width) in &shown {
            assert_eq!(width, PREVIEW_COLUMNS[at].min);
        }
    }

    #[test]
    fn a_long_rule_name_gets_the_spare_room_by_weight() {
        let shown = widths(&PREVIEW_COLUMNS, 900.);
        let by = |at: usize| shown.iter().find(|&&(i, _)| i == at).unwrap().1;
        // The result column grows to its preferred width first; what is left
        // is shared 1 : 2 between the program and the changes.
        assert_eq!(by(1), 170.);
        let (name, changes) = (by(0) - 120., by(2) - 170.);
        assert!((changes - 2. * name).abs() < 0.01, "{name} {changes}");
        assert!(matches!(PREVIEW_COLUMNS[0].width, Width::Flex(_)));
    }

    #[test]
    fn the_list_room_follows_the_window_and_the_height_the_rows() {
        assert!(list_width(1600.) > list_width(700.));
        assert!(list_width(300.) >= 0.);
        // A short list is short, a long one stops at the window's room.
        let few = list_height(900., 2, 28.);
        let many = list_height(900., 5000, 28.);
        assert!(few < many);
        assert_eq!(many, MAX_LIST_HEIGHT);
        assert!(few >= MIN_LIST_HEIGHT);
        // A small window still gives the list its least height.
        assert_eq!(list_height(300., 5000, 28.), MIN_LIST_HEIGHT);
    }

    #[test]
    fn processors_are_told_as_runs() {
        assert_eq!(ranges(&[0, 1, 2, 3, 6, 8, 9]), [(0, 3), (6, 6), (8, 9)]);
        assert_eq!(ranges(&[5, 3, 3, 4]), [(3, 5)]);
        assert!(ranges(&[]).is_empty());
        assert_eq!(ranges(&[63]), [(63, 63)]);
    }

    #[test]
    fn events_are_filtered_newest_first() {
        let events = vec![
            event(1, "Game.exe", Some(10)),
            event(2, "tool.exe", Some(2048)),
            event(3, "game.exe", None),
        ];
        assert_eq!(order_events(&events, ""), [2, 1, 0]);
        assert_eq!(order_events(&events, "  GAME "), [2, 0]);
        assert_eq!(order_events(&events, "204"), [1]);
        assert!(order_events(&events, "nothing").is_empty());
    }

    #[test]
    fn a_reply_adds_only_events_after_the_last_one_and_is_capped() {
        let mut held = vec![event(1, "a.exe", None), event(2, "a.exe", None)];
        // Overlap is not counted twice.
        let added = merge_events(
            &mut held,
            vec![event(2, "a.exe", None), event(3, "a.exe", None)],
        );
        assert_eq!((added, held.len()), (1, 3));
        let flood: Vec<RuleEvent> = (4..4 + RING_CAPACITY as u64 + 50)
            .map(|seq| event(seq, "a.exe", None))
            .collect();
        merge_events(&mut held, flood);
        assert_eq!(held.len(), RING_CAPACITY);
        assert_eq!(held.last().unwrap().seq, 3 + RING_CAPACITY as u64 + 50);
        // The oldest were the ones dropped.
        assert!(held.first().unwrap().seq > 3);
    }

    #[test]
    fn what_the_host_sends_reads_back_into_the_dialog_types() {
        let preview: RulePreview = serde_json::from_value(json!({
            "rules": [{"ruleId": "r", "active": true, "shadowed": false, "matched": 1,
                       "truncated": false, "affinityUnsupported": false}],
            "rows": [{"ruleId": "r", "name": "game.exe", "pid": 7, "createTime": 5,
                      "verdict": "viaService",
                      "changes": [
                          {"kind": "priority", "from": "normal", "to": "high"},
                          {"kind": "efficiency", "from": false, "to": true},
                          {"kind": "affinity",
                           "from": {"group": 0, "processors": [0, 1]},
                           "to": {"group": 0, "processors": [0]}}],
                      "affinityUnsupported": false}],
            "power": [{"ruleId": "r", "powerPlan": null, "keepAwake": "display"}]
        }))
        .unwrap();
        assert_eq!(preview.rows[0].changes.len(), 3);
        let events: EventsView = serde_json::from_value(json!({
            "events": [{"seq": 3, "at": 9, "kind": "powerApplied", "ruleId": "r", "ruleName": "g.exe"},
                       {"seq": 4, "at": 10, "kind": "denied", "ruleId": "r", "ruleName": "g.exe",
                        "pid": 7, "attempted": {"priority": true, "efficiency": false, "affinity": false},
                        "route": "localFallback", "count": 3}],
            "latestSeq": 4
        }))
        .unwrap();
        assert_eq!(events.events.len(), 2);
        assert_eq!(events.latest_seq, 4);
    }
}
