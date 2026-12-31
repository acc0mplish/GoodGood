//! The logs page: its filter row, condition tags and all-events table.
mod details;
mod filter;
mod groups;
mod io;
mod key;
mod other;
mod text;
use super::super::logs::{ChannelCache, LogsAction, is_security, live, model, search};
use super::*;
use goodgood_core::event_log::detail::visible;
use goodgood_core::event_log::list::Tally;
use goodgood_core::event_log::reader::MOST;
use goodgood_core::event_log::{Audit, Event, Failure, Level, known};
use std::ops::Range;
use widgets::Tone;

const ROW_HEIGHT: f32 = 30.;
const HEADER_HEIGHT: f32 = 26.;
const CELL_GAP: f32 = 8.;
const LEVEL_WIDTH: f32 = 28.;
const TIME_WIDTH: f32 = 150.;
const SOURCE_WIDTH: f32 = 180.;
const ID_WIDTH: f32 = 56.;
const GROUP_COUNT_WIDTH: f32 = 72.;
const GROUP_TREND_WIDTH: f32 = 110.;
const WIDE_MIN: f32 = 1200.;

mod helpers {
    use super::*;

    pub(super) fn short_time(ms: i64, zone: model::LogZone) -> String {
        let Ok(value) = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)) else {
            return label("format.missing");
        };
        let v = value.to_offset(zone.offset_at(ms));
        let date = format!("{:02}-{:02}", u8::from(v.month()), v.day());
        format!("{date} {:02}:{:02}:{:02}", v.hour(), v.minute(), v.second())
    }

    pub(super) fn channel_name(channel: &str) -> String {
        let key = format!("logs.channel.{channel}");
        let text = label(&key);
        if text == key {
            channel.to_owned()
        } else {
            text
        }
    }

    pub(super) fn channel_choice(channels: &[String]) -> Option<usize> {
        let has = |name: &str| channels.iter().any(|c| c.as_str() == name);
        let key = (
            has("System"),
            has("Application"),
            channels.iter().any(|c| is_security(c)),
            channels.len(),
        );
        match key {
            (true, true, false, 2) => Some(0),
            (true, false, false, 1) => Some(1),
            (false, true, false, 1) => Some(2),
            (false, false, true, 1) => Some(3),
            _ => None,
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum ChannelLabel {
        TextLog,
        Key,
        Channels(Option<usize>),
    }

    pub(super) fn channel_label(text_open: bool, channels: &[String]) -> ChannelLabel {
        if text_open {
            ChannelLabel::TextLog
        } else {
            ChannelLabel::Channels(channel_choice(channels))
        }
    }

    pub(super) fn channel_label_for(open: bool, key: bool, channels: &[String]) -> ChannelLabel {
        if key && !open {
            ChannelLabel::Key
        } else {
            channel_label(open, channels)
        }
    }

    pub(super) fn security_denied(
        file: bool,
        channels: &[String],
        failures: &[(String, Failure)],
    ) -> bool {
        !file
            && !channels.is_empty()
            && channels.iter().all(|c| is_security(c))
            && failures
                .iter()
                .any(|(c, f)| is_security(c) && *f == Failure::Denied)
    }

    pub(super) fn channels_text(channels: &[String]) -> String {
        match channel_choice(channels) {
            Some(0) => label("logs.channels.both"),
            Some(1) => label("logs.channel.System"),
            Some(2) => label("logs.channel.Application"),
            Some(3) => label("logs.channel.Security"),
            _ => channels
                .iter()
                .map(|c| channel_name(c))
                .collect::<Vec<_>>()
                .join(" · "),
        }
    }

    pub(super) fn failure_text(failure: &Failure) -> String {
        match failure {
            Failure::Denied => label("logs.failure.denied"),
            Failure::Missing => label("logs.failure.missing"),
            Failure::Query => label("logs.failure.query"),
            Failure::Other(code) => tr!("logs.failure.other", code = *code),
        }
    }

    pub(super) fn tally_total(tally: &Tally) -> usize {
        tally.levels.iter().sum::<usize>() + tally.success + tally.failure
    }

    pub(super) fn rows_shown(view: model::View, shown: &model::Shown) -> usize {
        if view == model::View::All {
            shown.rows.len()
        } else {
            shown.groups.len()
        }
    }

    pub(super) fn multi_channel(file: bool, channels: &[String], shown: &model::Shown) -> bool {
        if file {
            shown.event_channels.len() > 1
        } else {
            channels.len() > 1
        }
    }

    /// More unread channels than fit as rows: the list folds behind a count.
    pub(super) fn folded_failures(failures: &[(String, Failure)]) -> bool {
        failures.len() > 6
    }

    /// The unread channels shown as rows: all when unfolded, none while folded.
    pub(super) fn visible_failures(
        failures: &[(String, Failure)],
        open: bool,
    ) -> &[(String, Failure)] {
        if folded_failures(failures) && !open {
            &[]
        } else {
            failures
        }
    }

    /// A channel was blocked by permissions.
    pub(super) fn permission_denied(failures: &[(String, Failure)]) -> bool {
        failures
            .iter()
            .any(|(_, failure)| *failure == Failure::Denied)
    }

    pub(super) fn level_look(event: &Event, p: &Palette) -> (&'static str, Hsla, &'static str) {
        match event.audit {
            Some(Audit::Failure) => ("LockIcon", p.danger, "failure"),
            Some(Audit::Success) => ("CheckIcon", p.good, "success"),
            None => match event.level {
                Level::Critical => ("CriticalIcon", p.danger, "critical"),
                Level::Error => ("EndIcon", p.danger, "error"),
                Level::Warning => ("WarningIcon", p.caution, "warning"),
                Level::Information => ("InfoIcon", p.muted, "information"),
                Level::Verbose => ("MoreIcon", p.faint, "verbose"),
            },
        }
    }

    pub(super) fn group_look(
        group: &goodgood_core::event_log::list::Group,
        newest: &Event,
        p: &Palette,
    ) -> (&'static str, Hsla) {
        match model::group_kind(group.rank, newest.audit) {
            "critical" => ("CriticalIcon", p.danger),
            "failure" => ("LockIcon", p.danger),
            "error" => ("EndIcon", p.danger),
            "warning" => ("WarningIcon", p.caution),
            "information" => ("InfoIcon", p.muted),
            _ => ("MoreIcon", p.faint),
        }
    }

    pub(super) fn security_content(event: &Event) -> (String, bool) {
        match known::key(event) {
            Some(key) => (label(&format!("logEvents.name.{key}")), false),
            None => (label("logs.securityHint"), true),
        }
    }

    pub(super) fn one_line(text: &str) -> String {
        const LIMIT: usize = 300;
        let mut out = String::new();
        let mut count = 0;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if count > 0 {
                if count + 1 >= LIMIT {
                    break;
                }
                out.push(' ');
                count += 1;
            }
            for ch in line.chars().take(LIMIT - count) {
                out.push(ch);
                count += 1;
            }
            if count == LIMIT {
                break;
            }
        }
        out
    }

    pub(super) fn content(this: &Desktop, event: &Event) -> (String, bool) {
        if is_security(&event.channel) {
            return security_content(event);
        }
        if let Some(text) = this.logs_text(event) {
            let shown = visible(text);
            let line = one_line(&shown);
            if !line.is_empty() {
                return (line, false);
            }
        }
        (one_line(&visible(&event.data)), true)
    }

    pub(super) fn tag_name(tag: &model::Tag, zone: model::LogZone) -> String {
        match tag {
            model::Tag::Id(a, b) if a == b => tr!("logs.tag.id", value = a),
            model::Tag::Id(a, b) => tr!("logs.tag.idRange", from = a, to = b),
            model::Tag::WithoutId(id) => tr!("logs.tag.withoutId", value = id),
            model::Tag::Provider(name) => tr!("logs.tag.provider", name = name.as_str()),
            model::Tag::WithoutProvider(name) => {
                tr!("logs.tag.withoutProvider", name = name.as_str())
            }
            model::Tag::Zoom(from, to) => tr!(
                "logs.tag.zoom",
                from = short_time(*from, zone),
                to = short_time(*to, zone)
            ),
            model::Tag::Related(name) => {
                tr!("logs.tag.related", name = name.as_str())
            }
        }
    }
}
use helpers::*;

pub(super) fn empty_find_bodies(query: &str, running: bool, finished: bool) -> bool {
    !running && !finished && search::words(query).is_some()
}

impl Desktop {
    pub(in crate::frontend) fn logs_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.logs.text_open {
            return self.logs_text_view(window, cx);
        }
        if self.logs.view == model::View::Key {
            return self.logs_key_view(window, cx);
        }
        let p = self.palette;
        let shown = self.logs.shown.clone();
        let events = self.logs.events.clone();
        let pending = self.logs.reading && self.logs.events.is_empty();
        let rows = rows_shown(self.logs.view, &shown);
        let wide = window.viewport_size().width >= px(WIDE_MIN);
        let tags = self.logs.conditions.tags();
        let mut failures = self.logs.failures.clone();
        failures.extend(self.logs.live_failures.iter().cloned());
        if let Some(failure) = &self.logs.live.failure
            && self.logs.live_failures.is_empty()
        {
            failures.push(failure.clone());
        }
        let security_denied =
            security_denied(self.logs.file.is_some(), &self.logs.channels, &failures);
        let filter = self.logs_filter(pending, &shown, cx);
        let bar = if security_denied {
            None
        } else {
            groups::bars(self, window, cx)
        };
        let body = if self.logs.file.is_some() && events.is_empty() && !failures.is_empty() {
            self.logs_file_failure(&failures)
        } else if security_denied {
            self.logs_denied(p, cx)
        } else if rows == 0 {
            self.logs_empty(pending, cx)
        } else if self.logs.view == model::View::All {
            self.logs_all_rows(&events, &shown, wide, cx)
        } else {
            groups::list(self, window, cx).into_any_element()
        };
        let details = self.logs_details(window, cx);
        let pane_width = self.audit_pane_width(window);
        let new_events = self.logs.live.new_events;
        let mut card = div().min_w_0().flex_1().min_h_0().flex().flex_col();
        card = card
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .bg(p.layer);
        card = card.overflow_hidden();
        if new_events > 0 {
            let jump = self.btn_small(
                "logs-new-events",
                tr!(
                    "logs.live.newEvents",
                    count = theme::count(new_events as f64)
                ),
                None,
                Tone::Plain,
            );
            let jump = jump.on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::JumpTop), window, cx)
            }));
            card = card.child(
                div()
                    .flex()
                    .justify_center()
                    .px(px(12.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .child(jump),
            );
        }
        if !security_denied {
            card = card.child(self.logs_header(p, wide, cx));
        }
        card = card.child(body);
        if self.logs.more {
            card = card.child(self.logs_more(p, &shown, cx));
        }
        let pane = |details: AnyElement| {
            div()
                .w(px(pane_width))
                .h_full()
                .min_h_0()
                .flex_shrink_0()
                .border_l_1()
                .border_color(p.stroke)
                .child(details)
        };
        let banner = self.logs_file_banner(&shown, cx);
        let item_banner = self.logs_item_banner(cx);
        let mut page = div().size_full().min_h_0().flex().flex_col();
        page = page.when_some(banner, |page, banner| page.child(banner));
        page = page.when_some(item_banner, |page, banner| page.child(banner));
        page = page.child(filter);
        if !tags.is_empty() {
            page = page.child(self.logs_tags(&tags, p, cx));
        }
        if !failures.is_empty()
            && !security_denied
            && (self.logs.file.is_none() || !events.is_empty())
        {
            page = page.child(self.logs_failures(&failures, p, cx));
        }
        page.children(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(8.))
                    .mx(px(12.))
                    .mt(px(8.))
                    .mb(px(12.))
                    .child(card)
                    .when_some(details, |d, details| d.child(pane(details))),
            )
            .into_any_element()
    }

    fn logs_filter(
        &self,
        pending: bool,
        shown: &model::Shown,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let channels = &self.logs.channels;
        let all_channels = self.logs.all_channels;
        let pick = channel_label_for(
            self.logs.text_open,
            self.logs.view == model::View::Key,
            channels,
        );
        let options = [
            (
                "logs.channels.both",
                vec!["System".to_owned(), "Application".to_owned()],
            ),
            ("logs.channel.System", vec!["System".to_owned()]),
            ("logs.channel.Application", vec!["Application".to_owned()]),
            ("logs.channel.Security", vec!["Security".to_owned()]),
        ];
        let mut names: Vec<String> = options
            .iter()
            .flat_map(|(_, list)| list.iter().cloned())
            .collect();
        let mut items: Vec<MenuItem> = vec![
            MenuItem::new(
                label("logs.channels.all"),
                Action::Logs(LogsAction::AllChannels),
            )
            .checked(all_channels),
        ];
        items.extend(options.into_iter().enumerate().map(|(i, (name, list))| {
            let action = Action::Logs(LogsAction::Channels(list));
            let checked = !all_channels && pick == ChannelLabel::Channels(Some(i));
            MenuItem::new(label(name), action).checked(checked)
        }));
        let mut extras: Vec<String> = Vec::new();
        if let Some(available) = &self.logs.available_channels {
            extras.extend(
                crate::frontend::logs::filter::frequent_channels(available)
                    .into_iter()
                    .map(str::to_owned),
            );
        }
        extras.extend(self.logs.other_picked.iter().cloned());
        for name in extras {
            if names.iter().any(|kept| kept.eq_ignore_ascii_case(&name)) {
                continue;
            }
            names.push(name.clone());
            let checked = channels.len() == 1
                && channels
                    .first()
                    .is_some_and(|kept| kept.eq_ignore_ascii_case(&name));
            items.push(
                MenuItem::new(
                    channel_name(&name),
                    Action::Logs(LogsAction::Channels(vec![name])),
                )
                .checked(checked),
            );
        }
        items.push(MenuItem::new(
            label("logs.menu.other"),
            Action::Logs(LogsAction::OtherOpen),
        ));
        let install = MenuItem::new(label("logs.text.title"), Action::Logs(LogsAction::TextOpen));
        items.push(MenuItem::separator());
        items.push(install.checked(self.logs.text_open));
        let button = if all_channels {
            label("logs.channels.all")
        } else {
            match &pick {
                ChannelLabel::TextLog => label("logs.text.title"),
                ChannelLabel::Key => label("logs.key.pick"),
                ChannelLabel::Channels(_) => channels_text(channels),
            }
        };
        let channel_dd = if self.logs.file.is_some() {
            None
        } else {
            Some(self.drop_down("logs-channels", button, items, cx))
        };
        if self.logs.text_open {
            let row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .border_b_1()
                .border_color(p.stroke);
            return row.children(channel_dd).into_any_element();
        }
        let file = self.logs.file.is_some();
        let periods = [
            ("logs.period.day", model::Period::Day),
            ("logs.period.week", model::Period::Week),
            ("logs.period.month", model::Period::Month),
            ("logs.period.all", model::Period::All),
        ];
        let mut items: Vec<MenuItem> = periods
            .into_iter()
            .map(|(name, period)| {
                let name = if file && period == model::Period::All {
                    label("logs.file.periodAll")
                } else {
                    label(name)
                };
                let action = Action::Logs(LogsAction::Period(period));
                MenuItem::new(name, action).checked(self.logs.period == period)
            })
            .collect();
        items.push(MenuItem::new(
            label("logs.period.custom"),
            Action::Logs(LogsAction::OpenFilter),
        ));
        let period_text = io::period_text(self.logs.period, file, self.logs.zone);
        let period_dd = self.drop_down("logs-period", period_text, items, cx);
        let zone = self.logs.zone;
        let mut zone_items = vec![
            MenuItem::new(
                label("logs.zone.local"),
                Action::Logs(LogsAction::Zone(model::LogZone::Local)),
            )
            .checked(zone == model::LogZone::Local),
            MenuItem::new(
                label("logs.zone.utc"),
                Action::Logs(LogsAction::Zone(model::LogZone::Utc)),
            )
            .checked(zone == model::LogZone::Utc),
            MenuItem::separator(),
        ];
        for seconds in model::COMMON_ZONE_OFFSETS {
            zone_items.push(
                MenuItem::new(
                    model::offset_text(seconds),
                    Action::Logs(LogsAction::Zone(model::LogZone::Fixed(seconds))),
                )
                .checked(zone == model::LogZone::Fixed(seconds)),
            );
        }
        let zone_text = match zone {
            model::LogZone::Local => label("logs.zone.local"),
            model::LogZone::Utc => label("logs.zone.utc"),
            model::LogZone::Fixed(seconds) => model::offset_text(seconds),
        };
        let zone_dd = self.drop_down("logs-zone", zone_text, zone_items, cx);
        let narrow = &self.logs.conditions.narrow;
        let filter_active = !narrow.ids.is_empty()
            || !narrow.without_ids.is_empty()
            || !narrow.providers.is_empty()
            || !narrow.without_providers.is_empty()
            || matches!(self.logs.period, model::Period::Custom(..));
        let filter_button = Button::new(SharedString::from("logs-filter-open"))
            .h(px(30.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(4.))
            .border_1()
            .border_color(if filter_active {
                p.accent.opacity(0.5)
            } else {
                p.stroke
            })
            .bg(if filter_active {
                p.accent.opacity(0.12)
            } else {
                p.control_face
            })
            .text_size(theme::font(12.))
            .text_color(if filter_active { p.ink } else { p.muted })
            .hover(move |s| s.bg(p.control_hover).text_color(p.ink))
            .accessibility_label(label("logs.filter"))
            .child(icon("FilterIcon", if filter_active { p.accent } else { p.muted }).size(px(14.)))
            .child(label("logs.filter"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::OpenFilter), window, cx)
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if self.logs.view == model::View::Key {
            let row = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.));
            return row
                .border_b_1()
                .border_color(p.stroke)
                .children(channel_dd)
                .child(period_dd)
                .child(zone_dd)
                .into_any_element();
        }
        let live_on = self.logs.live.on;
        let live_blocked = live::reason(
            self.logs.file.as_deref(),
            self.logs.period,
            self.logs.conditions.zoom,
            self.logs.older,
        );
        let mut live_button = Button::new(SharedString::from("logs-live"))
            .h(px(30.))
            .px(px(9.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .border_color(if live_on {
                p.good.opacity(0.5)
            } else {
                p.stroke
            })
            .bg(if live_on {
                p.good.opacity(0.12)
            } else {
                p.control_face
            })
            .text_size(theme::font(12.))
            .text_color(if live_on { p.ink } else { p.muted })
            .hover(move |s| s.bg(p.control_hover).text_color(p.ink))
            .accessibility_label(label("logs.live.toggle"))
            .child(label("logs.live.toggle"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Live(!live_on)), window, cx)
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(reason) = live_blocked
            && !live_on
        {
            live_button = live_button.disabled(true);
            let tip = match reason {
                live::Blocked::File => label("logs.live.blocked.file"),
                live::Blocked::Custom => label("logs.live.blocked.custom"),
                live::Blocked::Zoom => label("logs.live.blocked.zoom"),
                live::Blocked::Older => label("logs.live.blocked.older"),
            };
            live_button =
                live_button.tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx));
        }
        let count_button = |id: String,
                            glyph: &'static str,
                            color: Hsla,
                            kind: &str,
                            count: usize,
                            on: bool,
                            action: LogsAction| {
            let name = label(&format!("logs.level.{kind}"));
            let number = (!pending).then(|| theme::count(count as f64));
            let text = number
                .as_ref()
                .map_or_else(|| name.clone(), |n| format!("{name} {n}"));
            let mut b = Button::new(SharedString::from(id)).h(px(30.)).px(px(9.));
            b = b
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .border_1();
            b = b.border_color(if on { color.opacity(0.5) } else { p.stroke });
            b = b.bg(if on {
                color.opacity(0.12)
            } else {
                p.control_face
            });
            b = b
                .text_size(theme::font(12.))
                .text_color(if on { p.ink } else { p.muted });
            b = b.hover(move |s| s.bg(p.control_hover).text_color(p.ink));
            let number_cell = div().text_color(p.faint).font_features(theme::tabular());
            b.accessibility_label(text)
                .child(icon(glyph, color).size(px(14.)).flex_shrink_0())
                .child(name)
                .when_some(number, |b, n| b.child(number_cell.child(n)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Logs(action.clone()), window, cx)
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let tally = shown.tally;
        let total = tally_total(&tally);
        let mut buttons: Vec<Button> = vec![count_button(
            "logs-level-all".into(),
            "ListIcon",
            p.accent,
            "all",
            total,
            self.logs.conditions.all_levels_selected(),
            LogsAction::AllLevels,
        )];
        let security = self.logs.channels.iter().any(|c| is_security(c));
        let only_security = security && self.logs.channels.iter().all(|c| is_security(c));
        if !only_security {
            for (kind, glyph, color, level) in [
                ("critical", "CriticalIcon", p.danger, Level::Critical),
                ("error", "EndIcon", p.danger, Level::Error),
                ("warning", "WarningIcon", p.caution, Level::Warning),
                ("information", "InfoIcon", p.muted, Level::Information),
                ("verbose", "MoreIcon", p.faint, Level::Verbose),
            ] {
                let count = tally.levels.get(level as usize).copied().unwrap_or(0);
                let on = self.logs.conditions.levels.contains(&level);
                buttons.push(count_button(
                    format!("logs-level-{kind}"),
                    glyph,
                    color,
                    kind,
                    count,
                    on,
                    LogsAction::Level(level),
                ));
            }
        }
        if security {
            for (kind, glyph, color, audit, count) in [
                (
                    "failure",
                    "LockIcon",
                    p.danger,
                    Audit::Failure,
                    tally.failure,
                ),
                (
                    "success",
                    "CheckIcon",
                    p.good,
                    Audit::Success,
                    tally.success,
                ),
            ] {
                if count > 0 {
                    let on = self.logs.conditions.audits.contains(&audit);
                    buttons.push(count_button(
                        format!("logs-audit-{kind}"),
                        glyph,
                        color,
                        kind,
                        count,
                        on,
                        LogsAction::Audit(audit),
                    ));
                }
            }
        }
        let summary = (!pending).then(|| match self.logs.view {
            model::View::All => tr!(
                "logs.count",
                total = theme::count(total as f64),
                shown = theme::count(shown.rows.len() as f64)
            ),
            model::View::Groups => tr!(
                "logs.countGroups",
                total = theme::count(total as f64),
                shown = theme::count(shown.rows.len() as f64),
                groups = theme::count(shown.groups.len() as f64)
            ),
            model::View::Key => String::new(),
        });
        let mut right = div()
            .ml_auto()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.));
        if let Some(text) = summary {
            right = right.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(text),
            );
        }
        if let Some(status) = self.logs_reading_status(cx) {
            right = right.child(status);
        }
        if search::words(&self.logs.conditions.query).is_some() {
            if self.logs.search.running {
                right = right.child(div().text_size(theme::font(12.)).text_color(p.muted).child(
                    tr!(
                        "logs.searchBodies.progress",
                        done = theme::count(self.logs.search.done as f64),
                        total = theme::count(self.logs.search.total as f64)
                    ),
                ));
                if self.logs.search.security {
                    right = right.child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("logs.searchBodies.security")),
                    );
                }
                let cancel = self.btn_small(
                    "logs-search-cancel",
                    label("logs.searchBodies.cancel"),
                    None,
                    Tone::Plain,
                );
                let cancel = cancel.on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Logs(LogsAction::CancelFind), window, cx)
                }));
                right = right.child(cancel);
            } else {
                if self.logs.search.security {
                    right = right.child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("logs.searchBodies.security")),
                    );
                }
                if let Some(result) = self.logs.search.outcome() {
                    let text = match result {
                        search::Finished::Empty => label("logs.searchBodies.none"),
                        search::Finished::Found(count) => {
                            tr!("logs.searchBodies.more", count = theme::count(count as f64))
                        }
                    };
                    let note = div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(text);
                    right = right.child(note);
                } else {
                    let find = self.btn_small(
                        "logs-search-bodies",
                        label("logs.searchBodies.start"),
                        None,
                        Tone::Plain,
                    );
                    let find = find.on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Logs(LogsAction::FindBodies), window, cx)
                    }));
                    right = right.child(find);
                }
            }
            if self.logs.search.capped {
                right = right.child(div().text_size(theme::font(12.)).text_color(p.muted).child(
                    tr!(
                        "logs.searchBodies.capped",
                        count = theme::count(search::MOST as f64)
                    ),
                ));
            }
        }
        let mut row = div().flex().flex_wrap().items_center().gap(px(8.));
        row = row
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.stroke);
        row = row
            .children(channel_dd)
            .children(buttons)
            .child(period_dd)
            .child(zone_dd)
            .child(filter_button)
            .child(live_button)
            .child(right);
        row.into_any_element()
    }

    fn logs_reading_status(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let (text, color) = if self.logs.reading {
            let count = theme::count(self.logs.events.len() as f64);
            (tr!("logs.reading", count = count), p.muted)
        } else if self.logs.partial {
            (label("logs.key.partial"), p.caution)
        } else {
            return None;
        };
        let mut status = div().flex().items_center().gap(px(8.)).child(
            div()
                .text_size(theme::font(12.))
                .text_color(color)
                .child(text),
        );
        if self.logs.reading {
            let cancel = self
                .btn_small(
                    "logs-reading-cancel",
                    label("common.cancel"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Logs(LogsAction::Cancel), window, cx)
                }));
            status = status.child(cancel);
        }
        Some(status)
    }

    fn logs_tags(&self, tags: &[model::Tag], p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
        row = row.px(px(12.)).mt(px(8.));
        for (index, tag) in tags.iter().enumerate() {
            let x = Button::new(SharedString::from(format!("logs-tag-{index}")));
            let x = x
                .w(px(18.))
                .h(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.));
            let x = x
                .text_color(p.muted)
                .accessibility_label(label("logs.removeTag"))
                .hover(move |s| s.bg(p.hover).text_color(p.ink))
                .child(icon("CloseIcon", p.muted).size(px(12.)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Logs(LogsAction::RemoveTag(index)), window, cx)
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            let mut pill = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .pl(px(8.));
            pill = pill
                .pr(px(3.))
                .border_1()
                .border_color(p.stroke)
                .rounded_full();
            pill = pill
                .bg(p.control_face)
                .text_size(theme::font(12.))
                .text_color(p.ink);
            row = row.child(pill.child(tag_name(tag, self.logs.zone)).child(x));
        }
        let clear = self.btn_small("logs-clear-all", label("logs.clearAll"), None, Tone::Ghost);
        let clear =
            clear.on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Clear), window, cx)
            }));
        row.child(div().flex_1()).child(clear).into_any_element()
    }

    fn logs_level_header(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let sort = match self.logs.view {
            model::View::All => self.logs.all_sort,
            _ => self.logs.groups_sort,
        };
        let active = sort.column == model::SortColumn::Level;
        let text = label("logs.column.level");
        let direction = if sort.ascending {
            "logs.sort.ascending"
        } else {
            "logs.sort.descending"
        };
        let aria = if active {
            format!("{text}, {}", label(direction))
        } else {
            text
        };
        let tip = aria.clone();
        let (glyph, color, size) = if active {
            let glyph = if sort.ascending {
                "ChevronUp"
            } else {
                "ChevronDown"
            };
            (glyph, p.muted, 10.)
        } else {
            ("TransferIcon", p.faint, 12.)
        };
        div()
            .id("logs-sort-level")
            .w(px(LEVEL_WIDTH))
            .flex_shrink_0()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(aria)
            .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
            .hover(move |s| s.text_color(p.ink))
            .on_click(cx.listener(|this, _, window, cx| {
                let action = LogsAction::Sort(model::SortColumn::Level);
                this.act(Action::Logs(action), window, cx)
            }))
            .child(icon(glyph, color).size(px(size)).flex_shrink_0())
            .into_any_element()
    }

    fn logs_sort_header(
        &self,
        id: &'static str,
        column: model::SortColumn,
        text: String,
        width: f32,
        right: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let sort = match self.logs.view {
            model::View::All => self.logs.all_sort,
            _ => self.logs.groups_sort,
        };
        let active = sort.column == column;
        let direction = label(if sort.ascending {
            "logs.sort.ascending"
        } else {
            "logs.sort.descending"
        });
        let aria = if active {
            format!("{text}, {direction}")
        } else {
            text.clone()
        };
        let mut cell = div()
            .id(id)
            .w(px(width))
            .flex_shrink_0()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(aria)
            .hover(move |s| s.text_color(p.ink))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Sort(column)), window, cx)
            }));
        if right {
            cell = cell.justify_end().pr(px(12.));
        }
        cell = cell.child(div().truncate().child(text));
        if active {
            let glyph = if sort.ascending {
                "ChevronUp"
            } else {
                "ChevronDown"
            };
            cell = cell.child(icon(glyph, p.muted).size(px(10.)).flex_shrink_0());
        }
        cell.into_any_element()
    }

    fn logs_header(&self, p: Palette, wide: bool, cx: &mut Context<Self>) -> Div {
        let fixed = |w: f32| div().w(px(w)).flex_shrink_0().min_w_0().truncate();
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(CELL_GAP))
            .h(px(HEADER_HEIGHT));
        row = row
            .px(px(10.))
            .border_b_1()
            .border_color(p.stroke)
            .text_color(p.muted);
        row = row
            .text_size(theme::font(11.))
            .child(self.logs_level_header(p, cx));
        if self.logs.view == model::View::Groups {
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(label("logs.column.content")),
                )
                .child(self.logs_sort_header(
                    "logs-sort-count",
                    model::SortColumn::Count,
                    label("logs.column.count"),
                    GROUP_COUNT_WIDTH,
                    true,
                    cx,
                ));
            if wide {
                row = row.child(fixed(GROUP_TREND_WIDTH).child(label("logs.column.trend")));
            }
            return row
                .child(self.logs_sort_header(
                    "logs-sort-last",
                    model::SortColumn::Last,
                    label("logs.column.last"),
                    TIME_WIDTH,
                    false,
                    cx,
                ))
                .child(fixed(ID_WIDTH).text_right().child(label("logs.column.id")));
        }
        row = row.child(self.logs_sort_header(
            "logs-sort-time",
            model::SortColumn::Time,
            label("logs.column.time"),
            TIME_WIDTH,
            false,
            cx,
        ));
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(label("logs.column.content")),
        );
        if wide {
            row = row.child(fixed(SOURCE_WIDTH).child(label("logs.column.source")));
        }
        row.child(fixed(ID_WIDTH).text_right().child(label("logs.column.id")))
    }

    fn logs_failures(
        &self,
        failures: &[(String, Failure)],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut box_ = div().flex().flex_col().gap(px(4.)).px(px(12.)).mt(px(8.));
        box_ = box_.text_size(theme::font(12.)).text_color(p.ink);
        let mark = icon("WarningIcon", p.danger).size(px(14.)).flex_shrink_0();
        // All logs hold many channels that need administrator rights: fold the
        // list and let the visitor open it to see every channel and reason.
        let folded = folded_failures(failures);
        if folded {
            let open = self.logs.failures_open;
            let toggle = Button::new(SharedString::from("logs-unread-toggle"))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .role(Role::Button)
                .aria_expanded(open)
                .accessibility_label(label(if open {
                    "common.collapse"
                } else {
                    "common.expand"
                }))
                .child(mark.clone())
                .child(tr!(
                    "logs.unreadChannels",
                    count = theme::count(failures.len() as f64)
                ))
                .child(icon(if open { "ChevronUp" } else { "ChevronDown" }, p.muted).size(px(12.)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.logs.failures_open = !this.logs.failures_open;
                    cx.notify();
                }));
            box_ = box_.child(toggle);
        }
        if !folded || self.logs.failures_open {
            for (channel, failure) in visible_failures(failures, self.logs.failures_open) {
                let name = div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(channel_name(channel));
                let reason = div().text_color(p.muted).child(failure_text(failure));
                box_ = box_.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(mark.clone())
                        .child(name)
                        .child(reason),
                );
            }
        }
        if permission_denied(failures) {
            let mut actions = div().flex().flex_wrap().items_center().gap(px(6.));
            actions = actions.child(
                self.btn_small(
                    "logs-open-permission",
                    label("logs.openPermission"),
                    Some("ShieldIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.locate_setting("privilege", "administrator", window, cx)
                })),
            );
            actions = actions.child(self.logs_elevate_button("logs-unread-elevate", false, cx));
            box_ = box_.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .ml(px(20.))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(label("logs.permissionHint")),
                    )
                    .child(actions),
            );
        }
        box_.into_any_element()
    }

    fn logs_empty(&self, pending: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if pending {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .child(label("logs.loading"))
                .into_any_element();
        }
        let clear = self.btn_small("logs-empty-clear", label("logs.clear"), None, Tone::Plain);
        let clear =
            clear.on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Clear), window, cx)
            }));
        let mut oldest = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .min_h(px(54.))
            .text_size(theme::font(12.))
            .text_color(p.muted);
        if let Some(list) = &self.logs.oldest {
            for (channel, value) in list {
                let detail = match value {
                    Ok(Some(time)) => tr!("logs.oldest", time = short_time(*time, self.logs.zone)),
                    Ok(None) => label("logs.key.noEvents"),
                    Err(failure) => failure_text(failure),
                };
                let row = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(channel_name(channel))
                    .child(detail);
                oldest = oldest.child(row);
            }
        }
        let find = empty_find_bodies(
            &self.logs.conditions.query,
            self.logs.search.running,
            self.logs.search.outcome().is_some(),
        );
        let find = find.then(|| {
            let button = self.btn_small(
                "logs-empty-find-bodies",
                label("logs.searchBodies.start"),
                None,
                Tone::Plain,
            );
            button.on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::FindBodies), window, cx)
            }))
        });
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .text_color(p.muted)
            .child(label("logs.empty"))
            .child(clear)
            .when_some(find, |d, find| d.child(find))
            .child(oldest)
            .into_any_element()
    }

    fn logs_all_rows(
        &self,
        events: &Arc<Vec<Event>>,
        shown: &Arc<model::Shown>,
        wide: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let multi = multi_channel(self.logs.file.is_some(), &self.logs.channels, shown);
        let chosen = self.logs.selected;
        let zone = self.logs.zone;
        let owner = cx.entity().downgrade();
        let (events, rows) = (events.clone(), shown.clone());
        let base = self.logs.scroll.0.borrow().base_handle.clone();
        let list = uniform_list(
            "logs-rows",
            rows.rows.len(),
            move |range: Range<usize>, _, cx| {
                if let Some(entity) = owner.upgrade() {
                    entity.update(cx, |this, _| this.logs_visible(range.clone()));
                }
                let tabular = theme::tabular();
                range
                    .filter_map(|index| {
                        let event = rows.rows.get(index).and_then(|&i| events.get(i))?;
                        let (glyph, color, _) = level_look(event, &p);
                        let (text, faint) = owner
                            .read_with(&*cx, |t, _| content(t, event))
                            .unwrap_or_default();
                        let channel = channel_name(&event.channel);
                        let channel = visible(&channel);
                        let provider = visible(&event.provider);
                        let source = if multi {
                            format!("{channel} · {provider}")
                        } else {
                            provider.into_owned()
                        };
                        let icon_cell = div()
                            .w(px(LEVEL_WIDTH))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center();
                        let time_cell = div()
                            .w(px(TIME_WIDTH))
                            .flex_shrink_0()
                            .truncate()
                            .text_color(p.muted)
                            .font_features(tabular.clone())
                            .child(short_time(event.time, zone));
                        let text_cell = div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(faint, |d| d.text_color(p.faint))
                            .child(text);
                        let id_cell = div()
                            .w(px(ID_WIDTH))
                            .flex_shrink_0()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .text_color(p.muted)
                            .font_features(tabular.clone())
                            .child(event.id.to_string());
                        let selected = chosen == Some(index);
                        let click = owner.clone();
                        let (menu_owner, menu_provider, menu_id, menu_time) = (
                            owner.clone(),
                            event.provider.to_string(),
                            event.id,
                            event.time,
                        );
                        let mut row = div()
                            .id(("logs-row", index))
                            .w_full()
                            .role(Role::ListBoxOption)
                            .aria_selected(selected)
                            .h(px(ROW_HEIGHT))
                            .flex()
                            .items_center()
                            .gap(px(CELL_GAP))
                            .px(px(10.));
                        row = row
                            .overflow_hidden()
                            .text_size(theme::font(12.))
                            .text_color(p.ink)
                            .cursor_pointer()
                            .when(selected, |row| row.bg(p.hover_strong))
                            .when(!selected, |row| row.hover(move |s| s.bg(p.hover)))
                            .on_click(move |_, window, cx| {
                                if let Some(view) = click.upgrade() {
                                    view.update(cx, |this, cx| {
                                        this.act(
                                            Action::Logs(LogsAction::Select(Some(index))),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Right,
                                move |mouse: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(view) = menu_owner.upgrade() {
                                        let provider = menu_provider.clone();
                                        view.update(cx, |this, cx| {
                                            this.logs_open_row_menu(
                                                menu_id,
                                                provider,
                                                menu_time,
                                                None,
                                                mouse.position,
                                                window,
                                                cx,
                                            )
                                        });
                                    }
                                },
                            );
                        row = row.child(icon_cell.child(icon(glyph, color).size(px(15.))));
                        row = row.child(time_cell).child(text_cell);
                        if wide {
                            row = row.child(
                                div()
                                    .w(px(SOURCE_WIDTH))
                                    .flex_shrink_0()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.muted)
                                    .child(source),
                            );
                        }
                        Some(row.child(id_cell))
                    })
                    .collect::<Vec<_>>()
            },
        )
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&self.logs.scroll);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(scrollbar::scrollbar("logs-scrollbar", &base, p.dark))
            .into_any_element()
    }

    fn logs_elevate_button(&self, id: &'static str, key: bool, cx: &mut Context<Self>) -> Button {
        let button = self.btn(
            id,
            label("logs.key.elevate"),
            Some("ShieldIcon"),
            Tone::Accent,
        );
        button
            .flex_shrink_0()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Elevate(key)), window, cx)
            }))
    }

    fn logs_denied(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut box_ = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center();
        box_ = box_
            .gap(px(10.))
            .text_color(p.muted)
            .child(icon("LockIcon", p.caution).size(px(24.)));
        box_ = box_.child(label("logs.failure.denied"));
        box_.child(self.logs_elevate_button("logs-denied-elevate", false, cx))
            .into_any_element()
    }

    fn logs_more(&self, p: Palette, shown: &model::Shown, cx: &mut Context<Self>) -> AnyElement {
        let count = theme::count(MOST as f64);
        let latest = tr!(
            "logs.more.latest",
            count = count,
            time = short_time(shown.from, self.logs.zone)
        );
        let older = tr!("logs.more.older", count = count);
        let older = self.btn_small("logs-older", older, None, Tone::Plain);
        let older =
            older.on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Older), window, cx)
            }));
        let mut bar = div().flex_shrink_0().flex().items_center().gap(px(8.));
        bar = bar
            .px(px(12.))
            .py(px(6.))
            .border_t_1()
            .border_color(p.stroke);
        bar.text_size(theme::font(12.))
            .text_color(p.muted)
            .child(div().flex_1().min_w_0().truncate().child(latest))
            .child(older)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::empty_find_bodies;
    use super::helpers::{
        ChannelLabel, channel_label, channel_label_for, failure_text, folded_failures,
        multi_channel, one_line, permission_denied, security_denied, visible_failures,
    };
    use crate::frontend::logs::model::Shown;
    use goodgood_core::event_log::Failure;

    #[test]
    fn the_empty_view_offers_body_search_only_before_a_search_starts() {
        assert!(empty_find_bodies("disk", false, false));
        assert!(!empty_find_bodies("", false, false));
        assert!(!empty_find_bodies("   ", false, false));
        assert!(!empty_find_bodies("id:7 channel:System", false, false));
        assert!(!empty_find_bodies("disk", true, false));
        assert!(!empty_find_bodies("disk", false, true));
    }

    #[test]
    fn joins_lines_and_trims_whitespace() {
        assert_eq!(one_line("first\n\nsecond\n  \nthird"), "first second third");
        assert_eq!(one_line("  first  \n\t second "), "first second");
        assert_eq!(one_line(""), "");
        assert_eq!(one_line("\n \n\t"), "");
    }

    #[test]
    fn stops_at_three_hundred_chars() {
        let text = "가".repeat(320);
        let line = one_line(&text);
        assert_eq!(line.chars().count(), 300);
        assert!(line.chars().all(|ch| ch == '가'));
    }

    #[test]
    fn the_install_log_is_the_only_choice_selected_when_open() {
        let both = vec!["System".to_owned(), "Application".to_owned()];
        assert_eq!(channel_label(true, &both), ChannelLabel::TextLog);
        assert_eq!(channel_label(false, &both), ChannelLabel::Channels(Some(0)));
        let none: Vec<String> = Vec::new();
        assert_eq!(channel_label(false, &none), ChannelLabel::Channels(None));
        assert_eq!(channel_label(true, &none), ChannelLabel::TextLog);
    }

    #[test]
    fn the_key_view_offers_to_pick_a_log_without_checking_a_channel() {
        let both = vec!["System".to_owned(), "Application".to_owned()];
        assert_eq!(channel_label_for(false, true, &both), ChannelLabel::Key);
        assert_eq!(channel_label_for(true, true, &both), ChannelLabel::TextLog);
        assert_eq!(
            channel_label_for(false, false, &both),
            ChannelLabel::Channels(Some(0))
        );
    }

    #[test]
    fn failure_codes_have_no_digit_separators() {
        crate::catalog::register();
        let text = failure_text(&Failure::Other(4317));
        assert!(text.contains("4317"), "{text}");
        assert!(!text.contains("4,317"), "{text}");
    }

    #[test]
    fn a_file_or_empty_channels_never_shows_security_denied() {
        let channels = vec!["Security".to_owned()];
        let failures = vec![("Security".to_owned(), Failure::Denied)];
        assert!(security_denied(false, &channels, &failures));
        assert!(!security_denied(true, &channels, &failures));
        assert!(!security_denied(false, &[], &failures));
        assert!(!security_denied(false, &channels, &[]));
    }

    #[test]
    fn unread_channels_fold_only_when_there_are_many_and_open_to_all_names() {
        let failures = |count: usize| -> Vec<(String, Failure)> {
            (0..count)
                .map(|index| (format!("Channel-{index}"), Failure::Denied))
                .collect()
        };
        for count in [0, 1, 6] {
            let list = failures(count);
            assert!(!folded_failures(&list));
            assert_eq!(visible_failures(&list, false).len(), count);
            assert_eq!(visible_failures(&list, true).len(), count);
        }
        let list = failures(7);
        assert!(folded_failures(&list));
        assert!(visible_failures(&list, false).is_empty());
        assert_eq!(visible_failures(&list, true), list.as_slice());
        assert!(permission_denied(&list));
        assert!(!permission_denied(&failures(0)));
        assert!(!permission_denied(&[(
            "System".to_owned(),
            Failure::Missing
        )]));
    }

    #[test]
    fn a_saved_file_with_several_channels_names_them_in_rows() {
        let two = Shown {
            event_channels: vec!["Application".into(), "System".into()],
            ..Shown::default()
        };
        let one = Shown {
            event_channels: vec!["System".into()],
            ..Shown::default()
        };
        let live_two = vec!["System".into(), "Application".into()];
        let live_one = vec!["System".into()];
        assert!(multi_channel(true, &[], &two));
        assert!(!multi_channel(true, &[], &one));
        assert!(multi_channel(false, &live_two, &one));
        assert!(!multi_channel(false, &live_one, &two));
    }
}
