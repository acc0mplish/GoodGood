//! Installation logs: known files, their lines and the selected line's detail.
use super::helpers::short_time;
use super::*;
use crate::frontend::logs::text::{
    HIGHLIGHTER_COLORS, Highlighter, Notice, TextAction, TextFailure,
};
use goodgood_core::event_log::codes::{self, Kind};
use goodgood_core::text_log::files::Access;
use goodgood_core::text_log::line::{self, Format, Severity};
use gpui_kit::base::SelectableText;
use std::ops::Range;

const LEVEL_WIDTH: f32 = 28.;
const TIME_WIDTH: f32 = 150.;
const ROW_HEIGHT: f32 = 30.;
const DETAIL_MAX: f32 = 160.;
const MOST_CODES: usize = 3;

#[derive(Debug, PartialEq, Eq)]
struct Columns {
    severity: Option<Severity>,
    time: String,
    content: String,
}

fn columns(format: Format, line: &str) -> Columns {
    let parts = line::parse(format, line);
    Columns {
        severity: parts.severity,
        time: parts.time.to_owned(),
        content: parts.message.to_owned(),
    }
}

/// Shortens leading spaces and tabs for the table without changing the source line.
fn reduce_indent(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars();
    let mut kept = 0;
    for ch in rest.by_ref() {
        if ch == ' ' || ch == '\t' {
            if kept < 4 {
                out.push(' ');
                kept += 1;
            }
        } else {
            out.push(ch);
            break;
        }
    }
    out.extend(rest);
    out
}

fn origin_of(spans: &[(usize, usize, usize, usize)], byte: usize) -> Option<(usize, usize)> {
    let index = spans.partition_point(|&(low_start, _, _, _)| low_start <= byte);
    let &(low_start, low_end, start, end) = spans.get(index.checked_sub(1)?)?;
    (low_start <= byte && byte < low_end).then_some((start, end))
}

/// Byte ranges of every case-insensitive match of `query` in `line`.
fn highlight_ranges(line: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() || line.is_empty() {
        return Vec::new();
    }
    let needle: String = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut lowered = String::with_capacity(line.len());
    let mut spans = Vec::new();
    for (start, ch) in line.char_indices() {
        let low_start = lowered.len();
        lowered.extend(ch.to_lowercase());
        spans.push((low_start, lowered.len(), start, start + ch.len_utf8()));
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut from = 0;
    while let Some(rest) = lowered.get(from..) {
        let Some(offset) = rest.find(&needle) else {
            break;
        };
        let Some(start) = from.checked_add(offset) else {
            break;
        };
        let Some(end) = start.checked_add(needle.len()) else {
            break;
        };
        let Some((orig_start, _)) = origin_of(&spans, start) else {
            break;
        };
        let Some((_, orig_end)) = end.checked_sub(1).and_then(|last| origin_of(&spans, last))
        else {
            break;
        };
        match ranges.last_mut() {
            Some(last) if orig_start < last.end => last.end = last.end.max(orig_end),
            _ => ranges.push(orig_start..orig_end),
        }
        from = end;
    }
    ranges
}

/// Splits overlapping highlight spans into non-overlapping ranges; a higher
/// priority wins where ranges overlap.
fn combine_ranges(spans: Vec<(Range<usize>, u8, u8)>) -> Vec<(Range<usize>, u8)> {
    let mut points: Vec<usize> = Vec::new();
    for (range, _, _) in &spans {
        if range.start < range.end {
            points.push(range.start);
            points.push(range.end);
        }
    }
    points.sort_unstable();
    points.dedup();
    let mut out: Vec<(Range<usize>, u8)> = Vec::new();
    for pair in points.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        let mut best: Option<(u8, u8)> = None;
        for (range, style, priority) in &spans {
            if range.start <= start
                && end <= range.end
                && best.is_none_or(|(kept, _)| *priority > kept)
            {
                best = Some((*priority, *style));
            }
        }
        if let Some((_, style)) = best {
            if let Some(last) = out.last_mut()
                && last.1 == style
                && last.0.end == start
            {
                last.0.end = end;
            } else {
                out.push((start..end, style));
            }
        }
    }
    out
}

/// Style 0 is the search highlight; 1 + colour is a custom highlighter colour.
fn text_highlights(
    line: &str,
    query: &str,
    highlighters: &[Highlighter],
) -> Vec<(Range<usize>, u8)> {
    let mut spans = Vec::new();
    for range in highlight_ranges(line, query) {
        spans.push((range, 0, 1));
    }
    let mut priority = 2u8;
    for highlighter in highlighters {
        if let Highlighter::Keyword { pattern, color } = highlighter {
            for range in highlight_ranges(line, pattern) {
                spans.push((range, 1 + (color % HIGHLIGHTER_COLORS), priority));
            }
            priority = priority.saturating_add(1);
        }
    }
    combine_ranges(spans)
}

fn highlight_style(style: u8, p: &Palette) -> HighlightStyle {
    let background = if style == 0 {
        p.accent.opacity(0.35)
    } else {
        let colors = [p.accent, p.danger, p.caution, p.good, p.network];
        colors[(style as usize - 1) % colors.len()].opacity(0.32)
    };
    HighlightStyle {
        background_color: Some(background),
        ..Default::default()
    }
}

fn highlighted(text: String, query: &str, highlighters: &[Highlighter], p: &Palette) -> StyledText {
    let ranges = text_highlights(&text, query, highlighters);
    StyledText::new(SharedString::from(text)).with_highlights(
        ranges
            .into_iter()
            .map(|(range, style)| (range, highlight_style(style, p))),
    )
}

fn find_codes(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 10 <= bytes.len() && out.len() < MOST_CODES {
        let boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let header = bytes[i] == b'0' && matches!(bytes[i + 1], b'x' | b'X');
        let hex = bytes[i + 2..i + 10].iter().all(u8::is_ascii_hexdigit);
        let tail = bytes.get(i + 10).is_none_or(|b| !b.is_ascii_hexdigit());
        if boundary && header && hex && tail {
            out.extend(text.get(i..i + 10).map(str::to_owned));
            i += 10;
        } else {
            i += 1;
        }
    }
    out
}

fn code_kind(code: u32) -> Kind {
    match code {
        0xC000_0000..=0xCFFF_FFFF => Kind::NtStatus,
        0x8000_0000..=0x8FFF_FFFF | 0x4000_0000..=0x4FFF_FFFF => Kind::Hresult,
        _ => Kind::Win32,
    }
}

fn explain(text: &str) -> Vec<String> {
    find_codes(text)
        .into_iter()
        .filter_map(|code| {
            let value = codes::parse(&code)?;
            let meaning = codes::describe(code_kind(value), value)?;
            Some(tr!("logs.text.code", code = code, text = meaning))
        })
        .collect()
}

fn access_text(access: &Access) -> Option<String> {
    match access {
        Access::Denied => Some(label("logs.failure.denied")),
        Access::Missing => Some(label("logs.failure.missing")),
        Access::Unreadable => Some(label("logs.text.failure.unreadable")),
        Access::Ready { .. } => None,
    }
}

fn failure_text(failure: &TextFailure) -> String {
    match failure {
        TextFailure::Denied => label("logs.failure.denied"),
        TextFailure::Missing => label("logs.failure.missing"),
        TextFailure::Unreadable => label("logs.text.failure.unreadable"),
        TextFailure::NotText => label("logs.text.failure.notText"),
    }
}

fn text_owns_key(page: &str, open: bool, searching: bool, key: &str) -> bool {
    page == "logs" && open && !searching && matches!(key, "up" | "down")
}

fn text_box(text: impl IntoElement, size: f32, color: Hsla) -> Div {
    let box_ = div().text_size(theme::font(size));
    box_.text_color(color).child(text)
}

fn note(text: impl Into<SharedString> + IntoElement, color: Hsla) -> Div {
    let box_ = div().flex_shrink_0();
    box_.text_color(color).child(text)
}

fn centered(text: String, p: Palette) -> AnyElement {
    let box_ = div().flex_1().min_h_0();
    let box_ = box_.flex().items_center().justify_center();
    let box_ = box_.text_size(theme::font(13.)).text_color(p.muted);
    box_.child(text).into_any_element()
}

impl Desktop {
    pub(super) fn logs_text_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let filter = self.logs_filter(false, &model::Shown::default(), cx);
        let body = self.logs_text_body(window, cx);
        let card = div().min_w_0().flex_1().min_h_0().flex().flex_col();
        let card = card.border_1().border_color(p.stroke).rounded(px(8.));
        let card = card.bg(p.layer).overflow_hidden().child(body);
        let pane = div().flex_1().min_h_0().flex();
        let pane = pane.mx(px(12.)).mt(px(8.)).mb(px(12.));
        let page = div().size_full().min_h_0().flex().flex_col();
        page.child(filter)
            .child(pane.child(card))
            .into_any_element()
    }

    pub(in crate::frontend) fn text_key(
        &mut self,
        key: &str,
        searching: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != "logs" || !self.logs.text_open {
            return false;
        }
        let file = self.logs.text.path.is_some();
        if text_owns_key(&self.page, true, searching, key) {
            if file {
                let by = if key == "up" { -1 } else { 1 };
                self.text_action(TextAction::Move(by), window, cx);
            }
            return true;
        }
        if file && matches!(key, "f3" | "enter") {
            let action = TextAction::Find {
                problem: false,
                forward: !shift,
            };
            self.text_action(action, window, cx);
            return true;
        }
        false
    }

    fn logs_text_body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if self.logs.text.path.is_none() {
            return self.text_list_view(cx);
        }
        let state = &self.logs.text;
        let message = if let Some(failure) = &state.failure {
            Some(failure_text(failure))
        } else if state.busy {
            Some(label("logs.loading"))
        } else if state.lines == 0 {
            Some(label("logs.text.fileEmpty"))
        } else {
            None
        };
        let mut column = div().size_full().min_h_0().flex().flex_col();
        column = column.child(self.text_head(window, cx));
        if let Some(text) = message {
            return column.child(centered(text, p)).into_any_element();
        }
        let selected = state.selected;
        let highlighters_open = state.highlighters_open;
        let show_matches = !self.query.is_empty();
        let mut body = column.child(self.text_table(cx));
        if highlighters_open {
            body = body.child(self.text_highlighters_panel(window, cx));
        }
        if show_matches {
            body = body.child(self.text_matches_panel(cx));
        }
        body.when_some(selected, |d, row| d.child(self.text_detail(row, cx)))
            .into_any_element()
    }

    fn text_head(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let state = &self.logs.text;
        let Some(path) = state.path.as_ref() else {
            return div().into_any_element();
        };
        let full = path.display().to_string();
        let name = path
            .file_name()
            .map(|part| part.to_string_lossy().into_owned());
        let name = name.unwrap_or_else(|| full.clone());
        let back = self.btn_small("logs-text-back", label("logs.text.back"), None, Tone::Plain);
        let dispatch =
            cx.listener(|this, _, window, cx| this.text_action(TextAction::Close, window, cx));
        let back = back.on_click(dispatch);
        let title = div().flex_1().min_w_0();
        let title = title.truncate().font_weight(theme::LABEL_WEIGHT);
        let title = title.child(name).id("logs-text-title");
        let title = title.tooltip(move |window, cx| widgets::tooltip(full.clone(), window, cx));
        let count = tr!("logs.text.lines", count = theme::count(state.lines as f64));
        let prev = self.text_problem_button(false, cx);
        let next = self.text_problem_button(true, cx);
        let follow_label = label("logs.text.follow");
        let follow_text = note(follow_label.clone(), p.muted);
        let follow = state.follow;
        let follow_switch = gpui_kit::component::switch::Switch::new(ElementId::Name(
            SharedString::from("logs-text-follow"),
        ))
        .checked(follow)
        .accessibility_label(follow_label)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.text_action(TextAction::Follow(!follow), window, cx)
        }));
        let bookmarked = state
            .selected
            .is_some_and(|row| state.bookmarks.contains(&row));
        let bookmark_label = label(if bookmarked {
            "logs.text.bookmark.remove"
        } else {
            "logs.text.bookmark.add"
        });
        let bookmark = self
            .btn_small("logs-text-bookmark", bookmark_label, None, Tone::Plain)
            .disabled(state.selected.is_none())
            .on_click(cx.listener(|this, _, window, cx| {
                this.text_action(TextAction::Bookmark(None), window, cx)
            }));
        let has_bookmarks = !state.bookmarks.is_empty();
        let previous_bookmark = self
            .btn_small(
                "logs-text-bookmark-previous",
                label("logs.text.bookmark.previous"),
                None,
                Tone::Plain,
            )
            .disabled(!has_bookmarks)
            .on_click(cx.listener(|this, _, window, cx| {
                this.text_action(TextAction::BookmarkStep { forward: false }, window, cx)
            }));
        let next_bookmark = self
            .btn_small(
                "logs-text-bookmark-next",
                label("logs.text.bookmark.next"),
                None,
                Tone::Plain,
            )
            .disabled(!has_bookmarks)
            .on_click(cx.listener(|this, _, window, cx| {
                this.text_action(TextAction::BookmarkStep { forward: true }, window, cx)
            }));
        let only_label = label("logs.text.bookmark.only");
        let only_text = note(only_label.clone(), p.muted);
        let bookmark_only = state.bookmark_only;
        let only_switch = gpui_kit::component::switch::Switch::new(ElementId::Name(
            SharedString::from("logs-text-bookmark-only"),
        ))
        .checked(bookmark_only)
        .accessibility_label(only_label)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.text_action(TextAction::BookmarkOnly(!bookmark_only), window, cx)
        }));
        let highlighters_open = state.highlighters_open;
        let highlighters_active = highlighters_open || !state.highlighters.is_empty();
        let highlighters = self
            .btn_small(
                "logs-text-highlighters",
                label("logs.text.highlighters.label"),
                Some("SparkleIcon"),
                if highlighters_active {
                    Tone::Accent
                } else {
                    Tone::Plain
                },
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.text_action(TextAction::HighlightersOpen(!highlighters_open), window, cx)
            }));
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.));
        row = row
            .border_b_1()
            .border_color(p.stroke)
            .text_size(theme::font(12.));
        row = row.child(back).child(title);
        if let Some(notice) = state.notice {
            let key = match notice {
                Notice::NoMore => "logs.text.notice.noMore",
                Notice::Replaced => "logs.text.notice.replaced",
            };
            row = row.child(note(label(key), p.muted));
        }
        if state.cut {
            let cut = tr!("logs.text.cut", count = theme::count(state.lines as f64));
            row = row.child(note(cut, p.caution));
        }
        let count = note(count, p.muted);
        row.child(count)
            .child(prev)
            .child(next)
            .child(follow_text)
            .child(follow_switch)
            .child(bookmark)
            .child(previous_bookmark)
            .child(next_bookmark)
            .child(only_text)
            .child(only_switch)
            .child(highlighters)
            .into_any_element()
    }

    fn text_highlighters_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let highlighters = &self.logs.text.highlighters;
        let error_on = highlighters.contains(&Highlighter::Error);
        let warning_on = highlighters.contains(&Highlighter::Warning);
        let error_button = self
            .btn_small(
                "logs-text-highlighter-error",
                label("logs.text.highlighters.error"),
                None,
                if error_on { Tone::Accent } else { Tone::Plain },
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.text_action(TextAction::ToggleErrorHighlighter, window, cx)
            }));
        let warning_button = self
            .btn_small(
                "logs-text-highlighter-warning",
                label("logs.text.highlighters.warning"),
                None,
                if warning_on {
                    Tone::Accent
                } else {
                    Tone::Plain
                },
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.text_action(TextAction::ToggleWarningHighlighter, window, cx)
            }));
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(6.))
            .border_b_1()
            .border_color(p.stroke)
            .text_size(theme::font(12.))
            .child(note(label("logs.text.highlighters.label"), p.muted))
            .child(error_button)
            .child(warning_button);
        if let Some(state) = self.forms.get("logsTextHighlighter") {
            row = row.child(div().w(px(180.)).child(self.text_field(
                state,
                widgets::input(state),
                widgets::Field::Boxed,
                label("logs.text.highlighters.hint").into(),
                true,
                window,
                cx,
            )));
        }
        let add = self
            .btn_small(
                "logs-text-highlighter-add",
                label("logs.text.highlighters.add"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.text_action(TextAction::AddHighlighter, window, cx)
            }));
        row = row.child(add);
        for (index, highlighter) in highlighters.iter().enumerate() {
            if let Highlighter::Keyword { pattern, color } = highlighter {
                let colors = [p.accent, p.danger, p.caution, p.good, p.network];
                let swatch = colors[(*color as usize) % colors.len()];
                let remove = self
                    .btn_small(
                        format!("logs-text-highlighter-remove-{index}"),
                        pattern.clone(),
                        Some("CloseIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.text_action(TextAction::RemoveHighlighter(index), window, cx)
                    }));
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(div().size(px(8.)).rounded(px(2.)).bg(swatch))
                        .child(remove),
                );
            }
        }
        row.into_any_element()
    }

    fn text_matches_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let state = &self.logs.text;
        let matches = state.matches.clone();
        let collapsed = state.matches_collapsed;
        let scanning = state.matches_scanning;
        let cut = state.matches_cut;
        let selected = state.selected;
        let highlighters = state.highlighters.clone();
        let query = self.query.clone();
        let owner = cx.entity().downgrade();
        let count = matches.len();
        let toggle = self
            .btn_small(
                "logs-text-matches-toggle",
                label(if collapsed {
                    "logs.text.matches.expand"
                } else {
                    "logs.text.matches.collapse"
                }),
                Some(if collapsed {
                    "ChevronUp"
                } else {
                    "ChevronDown"
                }),
                Tone::Ghost,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.text_action(TextAction::MatchesCollapsed(!collapsed), window, cx)
            }));
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(5.))
            .text_size(theme::font(12.))
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(tr!(
                        "logs.text.matches.title",
                        count = theme::count(count as f64)
                    )),
            );
        if scanning {
            bar = bar.child(note(label("logs.text.matches.scanning"), p.muted));
        }
        if cut {
            bar = bar.child(note(
                tr!("logs.text.matches.cut", count = theme::count(count as f64)),
                p.caution,
            ));
        }
        bar = bar.child(div().ml_auto().child(toggle));
        let panel = div()
            .id("logs-text-matches")
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.stroke)
            .child(bar);
        if collapsed {
            return panel.into_any_element();
        }
        if matches.is_empty() {
            return panel
                .child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label(if scanning {
                            "logs.text.matches.scanning"
                        } else {
                            "logs.text.matches.none"
                        })),
                )
                .into_any_element();
        }
        let scroll = self.logs.text.matches_scroll.clone();
        let list = uniform_list(
            "logs-text-matches-rows",
            matches.len(),
            move |range: Range<usize>, _, cx| {
                let mono = theme::mono_font(cx);
                range
                    .filter_map(|index| {
                        let (line, text) = matches.get(index)?;
                        let line_number = *line;
                        let selected_line = selected == Some(line_number);
                        let click = owner.clone();
                        let text = highlighted(text.clone(), &query, &highlighters, &p);
                        let row = div()
                            .id(("logs-text-match", index))
                            .w_full()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .overflow_hidden()
                            .text_size(theme::font(12.))
                            .font_family(mono.clone())
                            .text_color(p.ink)
                            .cursor_pointer()
                            .when(selected_line, |r| r.bg(p.hover_strong))
                            .when(!selected_line, |r| r.hover(move |s| s.bg(p.hover)))
                            .on_click(move |_, window, cx| {
                                if let Some(view) = click.upgrade() {
                                    view.update(cx, |this, cx| {
                                        this.text_action(TextAction::Jump(line_number), window, cx);
                                    });
                                }
                            })
                            .child(
                                div()
                                    .w(px(72.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_color(p.faint)
                                    .font_features(theme::tabular())
                                    .child(theme::count((line_number + 1) as f64)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(text_box(text, 12., p.ink)),
                            );
                        Some(row)
                    })
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&scroll);
        panel
            .child(div().h(px(168.)).child(list))
            .into_any_element()
    }

    fn text_problem_button(&self, next: bool, cx: &mut Context<Self>) -> Button {
        let (id, key, forward) = if next {
            ("logs-text-next-problem", "logs.text.nextProblem", true)
        } else {
            ("logs-text-prev-problem", "logs.text.previousProblem", false)
        };
        let button = self.btn_small(id, label(key), None, Tone::Plain);
        button.on_click(cx.listener(move |this, _, window, cx| {
            let action = TextAction::Find {
                problem: true,
                forward,
            };
            this.text_action(action, window, cx)
        }))
    }

    fn text_list_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let state = &self.logs.text;
        if state.busy && state.entries.is_empty() && state.recent.is_empty() {
            return centered(label("logs.loading"), p);
        }
        let has_any = !state.recent.is_empty()
            || state
                .entries
                .iter()
                .any(|entry| !matches!(entry.access, Access::Missing));
        if !has_any {
            return centered(label("logs.text.empty"), p);
        }
        let owner = cx.entity().downgrade();
        let list = div().id("logs-text-files").flex_1().min_h_0();
        let list = list.overflow_y_scroll().flex().flex_col();
        let mut list = list.p(px(8.)).gap(px(4.));
        for (index, path) in state.recent.iter().enumerate() {
            let target = path.clone();
            let click = owner.clone();
            let full = path.display().to_string();
            let name = path
                .file_name()
                .map(|part| part.to_string_lossy().into_owned())
                .unwrap_or_else(|| full.clone());
            let row = div()
                .id(("logs-text-recent", index))
                .flex()
                .items_center()
                .gap(px(12.));
            let row = row
                .px(px(10.))
                .py(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .tooltip(move |window, cx| widgets::tooltip(full.clone(), window, cx))
                .on_click(move |_, window, cx| {
                    if let Some(view) = click.upgrade() {
                        let action = TextAction::Open(target.clone());
                        view.update(cx, |this, cx| this.text_action(action, window, cx));
                    }
                });
            let name = text_box(name, 12., p.ink).font_weight(theme::LABEL_WEIGHT);
            let info = div().flex_1().min_w_0().flex().flex_col();
            list = list.child(row.child(info.child(name)));
        }
        let shown = state
            .entries
            .iter()
            .filter(|e| !matches!(e.access, Access::Missing));
        for (index, entry) in shown.enumerate() {
            let path = entry.path.clone();
            let click = owner.clone();
            let name = label(&format!("logs.text.known.{}", entry.known.key()));
            let full = entry.path.display().to_string();
            let row = div()
                .id(("logs-text-file", index))
                .flex()
                .items_center()
                .gap(px(12.));
            let row = row.px(px(10.)).py(px(8.)).rounded(px(4.)).cursor_pointer();
            let row = row
                .hover(move |s| s.bg(p.hover))
                .on_click(move |_, window, cx| {
                    if let Some(view) = click.upgrade() {
                        let path = path.clone();
                        let action = TextAction::Open(path);
                        view.update(cx, |this, cx| this.text_action(action, window, cx));
                    }
                });
            let name = text_box(name, 12., p.ink).font_weight(theme::LABEL_WEIGHT);
            let full = text_box(full, 11., p.muted).truncate();
            let info = div().flex_1().min_w_0().flex().flex_col().gap(px(2.));
            let info = info.child(name).child(full);
            let right = match &entry.access {
                Access::Ready { size, modified } => {
                    let col = div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(2.));
                    let bytes = theme::bytes(*size as f64, false);
                    let bytes = text_box(bytes, 12., p.muted);
                    let col = col.child(bytes.font_features(theme::tabular()));
                    if *modified > 0 {
                        let when = text_box(short_time(*modified, self.logs.zone), 11., p.faint);
                        col.child(when.font_features(theme::tabular()))
                    } else {
                        col
                    }
                }
                other => note(access_text(other).unwrap_or_default(), p.caution),
            };
            list = list.child(row.child(info).child(right));
        }
        list.into_any_element()
    }

    fn text_table(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let format = self.logs.text.format.unwrap_or(Format::Plain);
        let chosen = self.logs.text.selected;
        let query = self.query.clone();
        let owner = cx.entity().downgrade();
        let base = self.logs.text.scroll.0.borrow().base_handle.clone();
        let total = self.logs.text.lines;
        let mono = theme::mono_font(cx);
        let highlighters = self.logs.text.highlighters.clone();
        let error_rows = highlighters.contains(&Highlighter::Error);
        let warning_rows = highlighters.contains(&Highlighter::Warning);
        let bookmark_only = self.logs.text.bookmark_only;
        let bookmarks: Arc<Vec<usize>> =
            Arc::new(self.logs.text.bookmarks.iter().copied().collect());
        let bookmarked: Arc<HashSet<usize>> = Arc::new(bookmarks.iter().copied().collect());
        let count = if bookmark_only {
            bookmarks.len()
        } else {
            total
        };
        let list = uniform_list(
            "logs-text-rows",
            count,
            move |range: Range<usize>, _, cx| {
                if let Some(entity) = owner.upgrade() {
                    entity.update(cx, |this, cx| {
                        this.text_visible(range.clone(), bookmark_only, cx)
                    });
                }
                let mono = mono.clone();
                let query = query.clone();
                let highlighters = highlighters.clone();
                let bookmarks = bookmarks.clone();
                let bookmarked = bookmarked.clone();
                range
                    .filter_map(|index| {
                        let line_index = if bookmark_only {
                            *bookmarks.get(index)?
                        } else {
                            index
                        };
                        let line = owner
                            .read_with(&*cx, |this, _| {
                                this.logs.text.rows.get(&line_index).cloned()
                            })
                            .unwrap_or_default();
                        let selected = chosen == Some(line_index);
                        let click = owner.clone();
                        let mut row = div().id(("logs-text-row", index)).w_full();
                        row = row.role(Role::ListBoxOption).aria_selected(selected);
                        row = row
                            .h(px(ROW_HEIGHT))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .overflow_hidden()
                            .text_size(theme::font(12.));
                        row = row.font_family(mono.clone()).text_color(p.ink);
                        row = row
                            .cursor_pointer()
                            .when(selected, |r| r.bg(p.hover_strong));
                        row = row.when(!selected, |row| row.hover(move |s| s.bg(p.hover)));
                        row = row.on_click(move |_, window, cx| {
                            if let Some(view) = click.upgrade() {
                                let action = TextAction::Select(Some(line_index));
                                view.update(cx, |this, cx| this.text_action(action, window, cx));
                            }
                        });
                        let Some(line) = line else {
                            return Some(row);
                        };
                        let cols = columns(format, &line);
                        if !selected {
                            if error_rows && cols.severity == Some(Severity::Error) {
                                row = row.bg(p.danger.opacity(0.10));
                            } else if warning_rows && cols.severity == Some(Severity::Warning) {
                                row = row.bg(p.caution.opacity(0.10));
                            }
                        }
                        let (glyph, color) = match cols.severity {
                            Some(Severity::Error) => ("EndIcon", p.danger),
                            Some(Severity::Warning) => ("WarningIcon", p.caution),
                            _ => ("", p.muted),
                        };
                        let icon_cell = div().w(px(LEVEL_WIDTH)).flex_shrink_0();
                        let icon_cell = if glyph.is_empty() {
                            icon_cell
                        } else {
                            icon_cell.child(icon(glyph, color).size(px(15.)))
                        };
                        let bookmark_cell = div().w(px(14.)).flex_shrink_0();
                        let bookmark_cell = if bookmarked.contains(&line_index) {
                            bookmark_cell.child(icon("StarFilledIcon", p.accent).size(px(12.)))
                        } else {
                            bookmark_cell
                        };
                        let time_cell = div().w(px(TIME_WIDTH)).flex_shrink_0().truncate();
                        let time = highlighted(cols.time, &query, &highlighters, &p);
                        let time_cell = time_cell.child(text_box(time, 12., p.muted));
                        let error = cols.severity == Some(Severity::Error);
                        let ink = if error { p.danger } else { p.ink };
                        let text_cell = div().flex_1().min_w_0().truncate();
                        let content = reduce_indent(&cols.content);
                        let content = highlighted(content, &query, &highlighters, &p);
                        let text_cell = text_cell.child(text_box(content, 12., ink));
                        Some(
                            row.child(icon_cell)
                                .child(bookmark_cell)
                                .child(time_cell)
                                .child(text_cell),
                        )
                    })
                    .collect::<Vec<_>>()
            },
        )
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&self.logs.text.scroll);
        let box_ = div().relative().flex_1().min_h_0().child(list);
        box_.child(scrollbar::scrollbar("logs-text-scrollbar", &base, p.dark))
            .into_any_element()
    }

    fn text_detail(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let line = self.logs.text.rows.get(&row).cloned();
        let copy = self.btn_small(
            "logs-text-copy",
            label("logs.details.copy"),
            Some("CopyIcon"),
            Tone::Plain,
        );
        let copy = copy.disabled(line.is_none()).on_click(
            cx.listener(|this, _, window, cx| this.text_action(TextAction::Copy, window, cx)),
        );
        let head = div().flex().items_center().px(px(12.)).py(px(6.));
        let head = head.border_b_1().border_color(p.stroke).child(copy);
        let mut column = div().px(px(12.)).py(px(8.)).flex().flex_col().gap(px(6.));
        if let Some(line) = line {
            let id = SharedString::from(format!("logs-text-detail-{row}"));
            let body = div().font_family(theme::mono_font(cx));
            let body = body.text_size(theme::font(12.)).text_color(p.ink);
            let content = SelectableText::new(ElementId::Name(id), line.clone());
            column = column.child(body.child(content.into_any_element()));
            let explanations = explain(&line);
            if !explanations.is_empty() {
                let title = text_box(label("logs.details.codes"), 11., p.muted);
                column = column.child(title);
                for text in explanations {
                    column = column.child(text_box(text, 12., p.muted));
                }
            }
        } else {
            column = column.child(text_box(label("logs.loading"), 12., p.muted));
        }
        let scroll = scrollbar::fresh_handle("logs-text-detail", row as u64);
        let body = div()
            .id("logs-text-detail")
            .flex_shrink_0()
            .max_h(px(DETAIL_MAX));
        let body = body.overflow_y_scroll().track_scroll(&scroll).child(column);
        let panel = div().flex_shrink_0().border_t_1().border_color(p.stroke);
        panel.child(head).child(body).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        columns, find_codes, highlight_ranges, reduce_indent, text_highlights, text_owns_key,
    };
    use crate::frontend::logs::text::Highlighter;
    use goodgood_core::text_log::line::{Format, Severity};

    #[test]
    fn table_rows_keep_at_most_four_indent_columns() {
        assert_eq!(reduce_indent("plain"), "plain");
        assert_eq!(reduce_indent("  two"), "  two");
        assert_eq!(reduce_indent("      six"), "    six");
        assert_eq!(reduce_indent("\t\tbody"), "  body");
        assert_eq!(reduce_indent(" \t \t \tbody"), "    body");
        assert_eq!(reduce_indent(""), "");
    }

    #[test]
    fn columns_split_parsed_plain_and_blank_lines() {
        let line = "2026-12-25 08:00:01, Error MOUPG Failed to apply";
        let split = columns(Format::Servicing, line);
        assert_eq!(split.time, "2026-12-25 08:00:01");
        assert_eq!(split.severity, Some(Severity::Error));
        assert_eq!(split.content, "Failed to apply");
        let p = columns(Format::Plain, "just text");
        assert_eq!(
            (p.time.as_str(), p.severity, p.content.as_str()),
            ("", None, "just text")
        );
        let b = columns(Format::Servicing, "   ");
        assert_eq!(
            (b.time.as_str(), b.severity, b.content.as_str()),
            ("", None, "")
        );
    }

    #[test]
    fn codes_finds_at_most_three_eight_digit_hex_values() {
        assert!(find_codes("no codes here").is_empty());
        let one = find_codes("failed with 0x80070005 here");
        assert_eq!(one.first().map(String::as_str), Some("0x80070005"));
        let four = "0x11111111 0x22222222 0x33333333 0x44444444";
        let found = find_codes(four);
        assert_eq!(found.len(), 3);
        assert_eq!(found.first().map(String::as_str), Some("0x11111111"));
        assert_eq!(found.last().map(String::as_str), Some("0x33333333"));
        assert!(find_codes("0x123456789").is_empty());
    }

    #[test]
    fn text_view_takes_arrow_keys_from_event_selection() {
        let owns = text_owns_key;
        assert!(owns("logs", true, false, "up") && owns("logs", true, false, "down"));
        assert!(!owns("logs", false, false, "up") && !owns("logs", true, true, "up"));
        assert!(!owns("logs", true, false, "enter") && !owns("audit", true, false, "down"));
    }

    #[test]
    fn highlights_korean_text_on_char_boundaries() {
        let line = "설치 로그 시작: 로그";
        let ranges = highlight_ranges(line, "로그");
        assert_eq!(ranges.len(), 2);
        for range in ranges {
            assert!(line.is_char_boundary(range.start));
            assert!(line.is_char_boundary(range.end));
            assert_eq!(line.get(range), Some("로그"));
        }
    }

    #[test]
    fn highlights_case_insensitive_matches() {
        let line = "Error: FAILED";
        assert_eq!(highlight_ranges(line, "error"), vec![0..5]);
        assert_eq!(highlight_ranges(line, "failed"), vec![7..13]);
        assert!(highlight_ranges(line, "missing").is_empty());
    }

    #[test]
    fn highlight_ranges_do_not_overlap() {
        let ranges = highlight_ranges("aaaa", "aa");
        assert_eq!(ranges, vec![0..2, 2..4]);
        for pair in ranges.windows(2) {
            assert!(pair[0].end <= pair[1].start);
        }
        assert_eq!(highlight_ranges("aaaaa", "aa"), vec![0..2, 2..4]);
    }

    #[test]
    fn highlight_survives_lowercase_length_changes() {
        let line = "İİ";
        let lowered = highlight_ranges(line, "i");
        assert_eq!(lowered.len(), 2);
        for range in &lowered {
            assert!(line.is_char_boundary(range.start) && line.is_char_boundary(range.end));
        }
        let exact = highlight_ranges(line, "İ");
        assert_eq!(exact.len(), 2);
        for range in exact {
            assert_eq!(line.get(range), Some("İ"));
        }
        let single = highlight_ranges("İstanbul", "i");
        assert_eq!(single, vec![0..2]);
    }

    #[test]
    fn empty_query_highlights_nothing() {
        assert!(highlight_ranges("any line", "").is_empty());
        assert!(highlight_ranges("", "line").is_empty());
        assert!(highlight_ranges("abc", "").is_empty());
    }

    #[test]
    fn multiple_highlighters_split_and_prioritize_ranges() {
        let highlighters = vec![
            Highlighter::Keyword {
                pattern: "FAIL".into(),
                color: 1,
            },
            Highlighter::Error,
            Highlighter::Keyword {
                pattern: "ERROR".into(),
                color: 2,
            },
        ];
        let ranges = text_highlights("Error FAILED here", "error", &highlighters);
        assert_eq!(ranges, vec![(0..5, 3), (6..10, 2)]);
        for pair in ranges.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }
        assert_eq!(
            text_highlights("a FAIL b", "", &highlighters),
            vec![(2..6, 2)]
        );
        assert!(text_highlights("plain", "missing", &highlighters).is_empty());
        // Two patterns overlapping each other keep the later one.
        let overlapping = vec![
            Highlighter::Keyword {
                pattern: "abc".into(),
                color: 0,
            },
            Highlighter::Keyword {
                pattern: "bcd".into(),
                color: 3,
            },
        ];
        let ranges = text_highlights("abcd", "", &overlapping);
        assert_eq!(ranges, vec![(0..1, 1), (1..4, 4)]);
    }
}
