//! The key events view: cards, log retention and recent key events.
use super::*;
use crate::frontend::logs::key as key_model;
use crate::frontend::logs::key_failed;

const THREE_COLUMNS: f32 = 1200.;
const TWO_COLUMNS: f32 = 900.;
const CARD_MIN_HEIGHT: f32 = 104.;

impl Desktop {
    pub(in crate::frontend) fn logs_key_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let filter = self.logs_filter(self.logs.reading, &self.logs.shown, cx);
        let Some(summary) = self.logs.key_summary.clone() else {
            let mut blank = div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center();
            blank = if key_failed(self.logs.reading, false) {
                blank
                    .text_color(p.caution)
                    .child(label("logs.failure.read"))
            } else {
                blank
                    .gap(px(10.))
                    .text_color(p.muted)
                    .child(self.spinner(20., p.accent))
                    .child(label("logs.loading"))
            };
            let page = div().size_full().min_h_0().flex().flex_col();
            return page.child(filter).child(blank).into_any_element();
        };
        let width = window.viewport_size().width;
        let columns = if width >= px(THREE_COLUMNS) {
            3
        } else if width >= px(TWO_COLUMNS) {
            2
        } else {
            1
        };
        let mut page = div().size_full().min_h_0().flex().flex_col();
        page = page.child(filter);
        if summary.security_denied {
            page = page.child(self.key_banner(&p, cx));
        }
        let mut grid = div().grid().grid_cols(columns).gap(px(10.));
        grid = grid.px(px(12.)).pt(px(10.));
        for card in &summary.cards {
            grid = grid.child(self.key_card(card, &p, cx));
        }
        grid = grid.child(self.key_retention(&summary.retention, &p));
        let scroll = window.use_keyed_state("logs-key-scroll", cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx).clone();
        let mut content = div().id("logs-key-content").track_scroll(&scroll);
        content = content.flex_1().min_h_0().overflow_y_scroll();
        content = content.flex().flex_col().gap(px(12.)).pb(px(12.));
        content = content.child(grid).child(self.key_recent(&summary, &p, cx));
        page.child(content).into_any_element()
    }

    fn key_banner(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut banner = div().flex_shrink_0().mx(px(12.)).mt(px(8.));
        banner = banner
            .px(px(12.))
            .py(px(7.))
            .flex()
            .items_center()
            .gap(px(8.));
        banner = banner
            .border_1()
            .border_color(p.caution.opacity(0.5))
            .rounded(px(6.));
        banner = banner
            .bg(p.caution.opacity(0.08))
            .child(icon("WarningIcon", p.caution).size(px(16.)));
        let mut text = div()
            .flex_1()
            .min_w_0()
            .text_size(theme::font(12.))
            .text_color(p.ink);
        text = text.child(label("logs.key.banner"));
        banner = banner
            .child(text)
            .child(self.logs_elevate_button("logs-key-elevate", true, cx));
        banner.into_any_element()
    }

    fn key_card(&self, card: &key_model::Card, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let topic = card.topic;
        let (glyph, color) = key_look(topic, p);
        let lit = key_card_lit(card.value.as_ref().ok().map(|counts| counts.count));
        let color = if lit { color } else { p.muted };
        let mut body = div().flex().flex_col().gap(px(6.));
        let mut head = div().flex().items_center().gap(px(8.));
        let title = label(&format!("logEvents.topic.{}", topic.key()));
        head = head.child(icon(glyph, color).size(px(16.)));
        head = head.child(div().font_weight(theme::LABEL_WEIGHT).child(title));
        body = body.child(head);
        let note = |text: String, color: Hsla, size: f32| {
            div()
                .text_size(theme::font(size))
                .text_color(color)
                .child(text)
        };
        match &card.value {
            Ok(c) => {
                body = body.child(note(theme::count(c.count as f64), p.ink, 24.));
                if c.subjects > 0 {
                    let subjects =
                        tr!("logs.key.subjects", count = theme::count(c.subjects as f64));
                    body = body.child(note(subjects, p.muted, 12.));
                }
                if let Some(t) = c.last {
                    let last = tr!("logs.key.last", time = short_time(t, self.logs.zone));
                    body = body.child(note(last, p.muted, 12.));
                }
                if let Some(hint) = key_model::zero_hint(topic, &card.value) {
                    body = body.child(note(label(hint), p.muted, 11.));
                }
                if !card.unread.is_empty() {
                    let mut names = Vec::new();
                    for name in &card.unread {
                        names.push(channel_name(name));
                    }
                    let unread = tr!("logs.key.unread", channels = names.join(", "));
                    body = body.child(note(unread, p.caution, 11.));
                }
                if card.partial {
                    body = body.child(note(label("logs.key.partial"), p.caution, 11.));
                }
                if card.incomplete()
                    && let Some((from, to)) = card.range
                {
                    let range = tr!(
                        "logs.key.readRange",
                        from = short_time(from, self.logs.zone),
                        to = short_time(to, self.logs.zone)
                    );
                    body = body.child(note(range, p.caution, 11.));
                }
            }
            Err(failure) => {
                let text = if *failure == Failure::Denied {
                    label("logs.key.denied")
                } else {
                    failure_text(failure)
                };
                body = body.child(note(text, p.caution, 14.));
            }
        }
        let mut box_ = div().id(SharedString::from(format!("logs-key-card-{}", topic.key())));
        box_ = box_
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(12.))
            .text_color(p.ink);
        box_ = box_
            .min_h(px(CARD_MIN_HEIGHT))
            .border_1()
            .border_color(p.stroke);
        box_ = box_.rounded(px(8.)).bg(p.layer).cursor_pointer();
        box_ = box_.hover(move |s| s.bg(p.hover));
        box_ = box_.on_click(cx.listener(move |this, _, window, cx| {
            this.act(Action::Logs(LogsAction::KeyTopic(topic)), window, cx)
        }));
        box_.child(body).into_any_element()
    }

    fn key_retention(&self, retention: &key_model::Retention, p: &Palette) -> AnyElement {
        let border = if retention.short {
            p.caution.opacity(0.6)
        } else {
            p.stroke
        };
        let look = if retention.short {
            ("WarningIcon", p.caution)
        } else {
            ("HistoryIcon", p.muted)
        };
        let mut body = div().flex().flex_col().gap(px(6.));
        let mut head = div().flex().items_center().gap(px(8.));
        head = head.child(icon(look.0, look.1).size(px(16.)));
        head = head.child(
            div()
                .font_weight(theme::LABEL_WEIGHT)
                .child(label("logs.key.retention")),
        );
        body = body.child(head);
        for (channel, oldest, short) in &retention.channels {
            let value = match oldest {
                Ok(Some(t)) => short_time(*t, self.logs.zone),
                Ok(None) => label("logs.key.noEvents"),
                Err(Failure::Denied) => label("logs.key.denied"),
                Err(f) => failure_text(f),
            };
            let color = if *short { p.caution } else { p.ink };
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(theme::font(12.));
            row = row.child(div().text_color(p.muted).child(channel_name(channel)));
            row = row.child(div().text_color(color).child(value));
            body = body.child(row);
        }
        if retention.short {
            body = body.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.caution)
                    .child(label("logs.key.short")),
            );
        }
        let mut card = div().flex().flex_col().p(px(12.));
        card = card
            .min_h(px(CARD_MIN_HEIGHT))
            .border_1()
            .border_color(border);
        card = card.rounded(px(8.)).bg(p.layer).text_color(p.ink);
        card.child(body).into_any_element()
    }

    fn key_recent(
        &self,
        summary: &key_model::Summary,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cell = |w: Option<f32>, text: String, color: Hsla| {
            let d = div()
                .flex_shrink_0()
                .truncate()
                .text_color(color)
                .child(text);
            match w {
                Some(w) => d.w(px(w)),
                None => d.flex_1().min_w_0(),
            }
        };
        let mut table = div().flex().flex_col().border_1().border_color(p.stroke);
        table = table
            .rounded(px(8.))
            .bg(p.layer)
            .overflow_hidden()
            .text_size(theme::font(12.));
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(CELL_GAP))
            .h(px(HEADER_HEIGHT));
        head = head
            .px(px(10.))
            .border_b_1()
            .border_color(p.stroke)
            .text_size(theme::font(11.));
        head = head.child(cell(Some(TIME_WIDTH), label("logs.column.time"), p.muted));
        head = head.child(cell(Some(120.), label("logs.key.kind"), p.muted));
        head = head.child(cell(None, label("logs.column.content"), p.muted));
        head = head.child(cell(
            Some(SOURCE_WIDTH),
            label("logs.column.source"),
            p.muted,
        ));
        table = table.child(head);
        if summary.recent.is_empty() {
            table = table.child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .text_color(p.muted)
                    .child(label("logs.key.noEvents")),
            );
        }
        for (index, event) in summary.recent.iter().enumerate() {
            let kind = known::topic(event)
                .map(|t| label(&format!("logEvents.topic.{}", t.key())))
                .unwrap_or_default();
            let name = known::key(event)
                .map(|k| label(&format!("logEvents.name.{k}")))
                .unwrap_or_else(|| event.id.to_string());
            let subject = known::subject(event).map(visible);
            let content = key_model::recent_text(&event.channel, &name, subject.as_deref());
            let content = visible(&content);
            let provider = visible(&event.provider);
            let mut row = div().id(("logs-key-recent", index)).h(px(ROW_HEIGHT));
            row = row
                .flex()
                .items_center()
                .gap(px(CELL_GAP))
                .px(px(10.))
                .cursor_pointer();
            row = row.hover(move |s| s.bg(p.hover));
            row = row.on_click(cx.listener(move |this, _, window, cx| {
                this.act(Action::Logs(LogsAction::KeyRecent(index)), window, cx)
            }));
            row = row.child(cell(
                Some(TIME_WIDTH),
                short_time(event.time, self.logs.zone),
                p.muted,
            ));
            row = row.child(cell(Some(120.), kind, p.ink));
            row = row.child(cell(None, content.into_owned(), p.ink));
            row = row.child(cell(Some(SOURCE_WIDTH), provider.into_owned(), p.muted));
            table = table.child(row);
        }
        let mut out = div()
            .flex_shrink_0()
            .mx(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.));
        out = out.child(
            div()
                .text_size(theme::font(14.))
                .font_weight(theme::LABEL_WEIGHT)
                .text_color(p.ink)
                .child(label("logs.key.recent")),
        );
        out.child(table).into_any_element()
    }
}

fn key_look(topic: known::Topic, p: &Palette) -> (&'static str, Hsla) {
    match topic {
        known::Topic::LogonFailed => ("LockIcon", p.danger),
        known::Topic::LockedOut => ("UserIcon", p.caution),
        known::Topic::LogCleared => ("TrashIcon", p.caution),
        known::Topic::ServiceStopped => ("StopIcon", p.danger),
        known::Topic::ServiceInstalled => ("DownloadIcon", p.accent),
        known::Topic::AppFailed => ("EndIcon", p.danger),
        known::Topic::Restarted => ("RestartIcon", p.danger),
    }
}

fn key_card_lit(count: Option<usize>) -> bool {
    matches!(count, Some(count) if count > 0)
}

#[cfg(test)]
mod tests {
    use super::key_card_lit;

    #[test]
    fn only_a_readable_card_with_events_keeps_its_icon_color() {
        assert!(key_card_lit(Some(1)));
        assert!(key_card_lit(Some(42)));
        assert!(!key_card_lit(Some(0)));
        assert!(!key_card_lit(None));
    }
}
