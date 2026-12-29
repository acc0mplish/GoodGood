//! The selected event's details: summary, original message and XML.
use super::*;
use crate::frontend::logs::{LogsState, Tab};
use goodgood_core::event_log::codes::{self, Kind};
use goodgood_core::event_log::detail::{Detail, visible};
use gpui_kit::base::SelectableText;

const PREVIEW_LINES: usize = 6;
const FIELD_VALUE_LIMIT: usize = 200;

fn chosen_event(state: &LogsState) -> Option<&Event> {
    let row = state.selected?;
    let index = match state.view {
        model::View::Groups => state.shown.groups.get(row)?.newest,
        model::View::All => *state.shown.rows.get(row)?,
        model::View::Key => return None,
    };
    state.events.get(index)
}

fn detail_result<'a>(state: &'a LogsState, event: &Event) -> Option<&'a Result<Detail, Failure>> {
    let (key, result) = state.detail.as_ref()?;
    let same = key.source == state.source(&event.channel);
    (same && key.record == event.record && key.provider == event.provider).then_some(result)
}

fn field<'a>(detail: &'a Detail, name: &str) -> Option<&'a str> {
    let (_, value) = detail.fields.iter().find(|(key, _)| key == name)?;
    Some(value)
}

fn reason_name(event: &Event, detail: &Detail) -> Option<&'static str> {
    match event.id {
        4625 => {
            let status = field(detail, "Status").and_then(codes::parse).unwrap_or(0);
            let sub = field(detail, "SubStatus")
                .and_then(codes::parse)
                .unwrap_or(0);
            known::logon_reason(status, sub)
        }
        4776 => {
            let status = field(detail, "Status").and_then(codes::parse)?;
            known::logon_reason(status, 0)
        }
        4771 => {
            let code = field(detail, "Status").or(field(detail, "FailureCode"));
            known::kerberos_reason(code.and_then(codes::parse)?)
        }
        _ => None,
    }
}

fn logon_type_name(event: &Event, detail: &Detail) -> Option<&'static str> {
    if event.id != 4625 {
        return None;
    }
    let value = field(detail, "LogonType").and_then(codes::parse)?;
    known::logon_type(value)
}

fn exception_name(event: &Event, detail: &Detail) -> Option<&'static str> {
    if event.id != 1000 {
        return None;
    }
    let value = field(detail, "ExceptionCode").and_then(codes::parse)?;
    known::exception(value)
}

fn reasons(event: &Event, detail: &Detail) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let pairs = [
        (reason_name(event, detail), "logs.details.reason", "reason"),
        (
            logon_type_name(event, detail),
            "logs.details.logonType",
            "logonType",
        ),
        (
            exception_name(event, detail),
            "logs.details.exception",
            "exception",
        ),
    ];
    for (name, key, table) in pairs {
        if let Some(name) = name {
            out.push((label(key), label(&format!("logEvents.{table}.{name}"))));
        }
    }
    out
}

fn code_kind(name: &str) -> Option<Kind> {
    match name.to_ascii_lowercase().as_str() {
        "status" | "substatus" => Some(Kind::NtStatus),
        "errorcode" | "hresult" | "hr" => Some(Kind::Hresult),
        _ => None,
    }
}

fn code_explanations(detail: &Detail) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    for (name, value) in &detail.fields {
        let Some(kind) = code_kind(name) else {
            continue;
        };
        let text = codes::parse(value).and_then(|code| {
            if let Some(name) = known::update_error(code) {
                return Some(label(&format!("logEvents.update.{name}")));
            }
            codes::describe(kind, code)
        });
        out.push((name.clone(), value.clone(), text));
    }
    out
}

fn code_line(name: &str, value: &str, text: Option<String>) -> String {
    match text {
        Some(text) => format!("{name} {value}: {text}"),
        None => format!("{name} {value}: {}", label("logs.details.noExplanation")),
    }
}

fn short_field(value: &str) -> String {
    if value.chars().count() <= FIELD_VALUE_LIMIT {
        return value.to_owned();
    }
    let head: String = value.chars().take(FIELD_VALUE_LIMIT).collect();
    format!("{head}…")
}

fn preview(message: &str) -> String {
    message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n")
}

fn message_missing(detail: &Detail) -> String {
    let key = if detail.skipped {
        "logs.details.skipped"
    } else {
        "logs.details.noMessage"
    };
    label(key)
}

fn full_time(ms: i64, zone: model::LogZone) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)) else {
        return label("format.missing");
    };
    let local = value.to_offset(zone.offset_at(ms));
    let stamp = crate::regional::date_time(local);
    format!("{stamp}.{:03}", ms.rem_euclid(1000))
}

fn selectable(id: &str, value: impl ToString) -> AnyElement {
    let id = SharedString::from(id.to_owned());
    SelectableText::new(ElementId::Name(id), value.to_string()).into_any_element()
}

fn copy_line(name: &str, value: &str) -> String {
    if name.is_empty() {
        value.to_owned()
    } else {
        format!("{name}: {value}")
    }
}

fn summary_copy(event: &Event, detail: &Detail, zone: model::LogZone) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(key) = known::key(event) {
        lines.push(label(&format!("logEvents.name.{key}")));
        lines.push(label(&format!("logEvents.what.{key}")));
        lines.push(label(&format!("logEvents.check.{key}")));
        for (name, value) in reasons(event, detail) {
            lines.push(copy_line(&name, &value));
        }
    } else if let Some(message) = detail.message.as_deref() {
        lines.push(preview(message));
    } else {
        lines.push(message_missing(detail));
    }
    for (name, value, text) in code_explanations(detail) {
        lines.push(code_line(&name, &value, text));
    }
    let time = full_time(event.time, zone);
    let channel = channel_name(&event.channel);
    lines.push(copy_line(&label("logs.details.time"), &time));
    lines.push(copy_line(&label("logs.details.channel"), &channel));
    lines.push(copy_line(&label("logs.details.computer"), &detail.computer));
    lines.extend(
        detail
            .fields
            .iter()
            .map(|(name, value)| copy_line(name, value)),
    );
    lines.join("\n")
}

fn detail_copy(event: &Event, detail: &Detail, tab: Tab, zone: model::LogZone) -> Option<String> {
    let text = match tab {
        Tab::Summary => summary_copy(event, detail, zone),
        Tab::Original => detail.message.clone().unwrap_or_default(),
        Tab::Xml => detail.xml.clone(),
    };
    (!text.is_empty()).then_some(text)
}

fn detail_copyable(detail: &Detail, tab: Tab) -> bool {
    match tab {
        Tab::Summary => true,
        Tab::Original => detail
            .message
            .as_deref()
            .is_some_and(|text| !text.is_empty()),
        Tab::Xml => !detail.xml.is_empty(),
    }
}

fn text_box(text: String, size: f32, color: Hsla) -> Div {
    let box_ = div().text_size(theme::font(size)).text_color(color);
    box_.child(text)
}

fn body_text(text: String, p: &Palette) -> AnyElement {
    text_box(text, 13., p.ink).into_any_element()
}

fn section(glyph: &str, title: String, body: AnyElement, p: &Palette) -> AnyElement {
    let head = div().flex().items_center().gap(px(6.));
    let head = head.text_size(theme::font(12.)).text_color(p.muted);
    let head = head.child(icon(glyph, p.muted).size(px(14.))).child(title);
    let box_ = div().flex().flex_col().gap(px(4.)).child(head);
    box_.child(body).into_any_element()
}

fn text_section(glyph: &str, title: String, text: String, p: &Palette) -> AnyElement {
    section(glyph, title, body_text(text, p), p)
}

fn fields_section(detail: &Detail, p: &Palette) -> AnyElement {
    let title = label("logs.details.fields");
    section("ListIcon", title, fields_list(detail, p), p)
}

fn fact_row(name: &str, value: &str, p: &Palette) -> AnyElement {
    let cell = div().flex_1().min_w_0().text_color(p.ink);
    let cell = cell.child(value.to_owned());
    let row = div()
        .flex()
        .items_start()
        .gap(px(8.))
        .text_size(theme::font(12.));
    if name.is_empty() {
        return row.child(cell).into_any_element();
    }
    let label = div().w(px(96.)).flex_shrink_0().text_color(p.muted);
    let label = label.child(name.to_owned());
    row.child(label).child(cell).into_any_element()
}

fn fields_list(detail: &Detail, p: &Palette) -> AnyElement {
    let mut list = div().flex().flex_col().gap(px(6.));
    for (name, value) in &detail.fields {
        list = list.child(fact_row(name, &short_field(value), p));
    }
    list.into_any_element()
}

fn code_body(explained: Vec<(String, String, Option<String>)>, p: &Palette) -> AnyElement {
    let mut list = div().flex().flex_col().gap(px(6.));
    for (name, value, text) in explained {
        list = list.child(body_text(code_line(&name, &value, text), p));
    }
    list.into_any_element()
}

impl Desktop {
    fn logs_detail_copy(&self, tab: Tab) -> Option<String> {
        if self.logs_hidden() {
            return None;
        }
        let event = chosen_event(&self.logs)?;
        let detail = detail_result(&self.logs, event)?.as_ref().ok()?;
        detail_copy(event, detail, tab, self.logs.zone)
    }

    pub(super) fn logs_details(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let event = chosen_event(&self.logs)?;
        let p = self.palette;
        let hidden = self.logs_hidden();
        let result = detail_result(&self.logs, event);
        let detail = result.and_then(|result| result.as_ref().ok());
        let tab = self.logs.tab;
        let mut panel = div().id("logs-details").size_full().flex().flex_col();
        panel = panel.child(self.logs_detail_head(event, &p, cx));
        if hidden || detail.is_some() {
            let copyable = !hidden && detail.is_some_and(|detail| detail_copyable(detail, tab));
            let what = match tab {
                Tab::Summary => "logs.details.copyWhat.summary",
                Tab::Original => "logs.details.copyWhat.original",
                Tab::Xml => "logs.details.copyWhat.xml",
            };
            panel = panel.child(self.logs_detail_tabs(tab, copyable, what, cx));
            let content = if hidden {
                self.logs_hidden_body(cx)
            } else if let Some(detail) = detail {
                match tab {
                    Tab::Summary => self.logs_summary(event, detail),
                    Tab::Original => self.logs_original(event, detail),
                    Tab::Xml => self.logs_xml(event, detail, cx),
                }
            } else {
                div().into_any_element()
            };
            let generation = event.record.wrapping_mul(8).wrapping_add(tab as u64)
                ^ (event.time as u64).rotate_left(23);
            let scroll = self.logs_detail_scroll(generation, content);
            panel = panel.child(scroll);
        } else {
            let message = match result {
                Some(Err(Failure::Missing)) => label("logs.details.missing"),
                Some(Err(Failure::Denied)) => label("logs.details.denied"),
                Some(Err(failure)) => failure_text(failure),
                _ => label("logs.details.awaiting"),
            };
            panel = panel.child(div().p(px(16.)).child(body_text(message, &p)));
        }
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(16.))
            .py(px(8.))
            .border_t_1()
            .border_color(p.stroke)
            .child(self.logs_detail_action(
                "logs-detail-only-id",
                "logs.menu.onlyId",
                LogsAction::Only(model::Tag::Id(event.id, event.id)),
                cx,
            ))
            .child(self.logs_detail_action(
                "logs-detail-without-id",
                "logs.menu.withoutId",
                LogsAction::Only(model::Tag::WithoutId(event.id)),
                cx,
            ))
            .child(self.logs_detail_action(
                "logs-detail-around",
                "logs.menu.around",
                LogsAction::Around(event.time),
                cx,
            ));
        panel = panel.child(actions);
        Some(panel.into_any_element())
    }
    fn logs_detail_action(
        &self,
        id: &'static str,
        text: &'static str,
        action: LogsAction,
        cx: &mut Context<Self>,
    ) -> Button {
        self.btn_small(id, label(text), None, Tone::Plain)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(Action::Logs(action.clone()), window, cx)
            }))
    }

    fn logs_detail_head(&self, event: &Event, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (glyph, color, kind) = level_look(event, p);
        let title = known::key(event).map_or_else(
            || tr!("logs.details.event", id = event.id),
            |key| label(&format!("logEvents.name.{key}")),
        );
        let level = label(&format!("logs.level.{kind}"));
        let meta = tr!(
            "logs.details.meta",
            level = level,
            source = visible(&event.provider),
            id = event.id
        );
        let prev = self.logs_move_button(false, cx);
        let next = self.logs_move_button(true, cx);
        let title = text_box(title, 15., p.ink).font_weight(theme::LABEL_WEIGHT);
        let meta = text_box(meta, 12., p.muted);
        let column = div().flex_1().min_w_0().flex().flex_col().gap(px(3.));
        let column = column.child(title).child(meta);
        let row = div().flex().items_start().gap(px(10.)).p(px(16.));
        let row = row.child(icon(glyph, color).size(px(18.)).flex_shrink_0());
        let row = row.child(column);
        let buttons = div().flex().gap(px(4.)).child(prev).child(next);
        row.child(buttons.flex_shrink_0()).into_any_element()
    }

    fn logs_move_button(&self, next: bool, cx: &mut Context<Self>) -> Button {
        let (id, glyph, tip_key, by) = if next {
            ("logs-detail-next", "ChevronDown", "logs.details.next", 1)
        } else {
            (
                "logs-detail-previous",
                "ChevronUp",
                "logs.details.previous",
                -1,
            )
        };
        let button = self.btn_small_glyph(id, "", glyph, 16., Tone::Plain);
        let button = button.accessibility_label(label(tip_key));
        let tip = label(tip_key);
        let click = cx.listener(move |this, _, window, cx| {
            this.act(Action::Logs(LogsAction::Move(by)), window, cx)
        });
        button
            .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
            .on_click(click)
    }

    fn logs_detail_tabs(
        &self,
        tab: Tab,
        copyable: bool,
        what: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = [
            (Tab::Summary, "logs.details.summary"),
            (Tab::Original, "logs.details.original"),
            (Tab::Xml, "logs.details.xml"),
        ];
        let choices = items.into_iter().map(|(which, key)| {
            let action = Action::Logs(LogsAction::Tab(which));
            (label(key), None, action, tab == which)
        });
        let tabs = self.segments("logs-details-tabs", choices.collect(), cx);
        let name = label("logs.details.copy");
        let button = self.btn_small("logs-details-copy", name, Some("CopyIcon"), Tone::Plain);
        let button = button.disabled(!copyable);
        let button = button.on_click(cx.listener(move |this, _, window, cx| {
            if let Some(text) = this.logs_detail_copy(tab) {
                this.act(Action::Copy(text, what), window, cx);
            }
        }));
        let row = div().flex().items_center().gap(px(8.));
        let row = row.px(px(16.)).pb(px(8.)).child(tabs).child(button);
        row.into_any_element()
    }

    fn logs_detail_scroll(&self, generation: u64, content: AnyElement) -> AnyElement {
        let scroll = scrollbar::fresh_handle("logs-details-scroll", generation);
        let box_ = div().id("logs-details-scroll").relative();
        let box_ = box_.flex_1().min_h_0();
        let box_ = box_.overflow_y_scroll().track_scroll(&scroll);
        let bar = scrollbar::scrollbar("logs-details-scrollbar", &scroll, self.palette.dark);
        box_.child(content).child(bar).into_any_element()
    }

    fn logs_hidden_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let name = label("logs.details.reveal");
        let reveal = self.btn("logs-details-reveal", name, Some("EyeIcon"), Tone::Plain);
        let reveal = reveal.on_click(cx.listener(|this, _, window, cx| {
            this.act(Action::Logs(LogsAction::Reveal), window, cx)
        }));
        let column = div().flex().flex_col().items_start();
        let column = column.gap(px(10.)).p(px(16.));
        let hidden = label("logs.details.hidden");
        let column = column.child(body_text(hidden, &p));
        column.child(reveal).into_any_element()
    }

    fn logs_summary(&self, event: &Event, detail: &Detail) -> AnyElement {
        let p = self.palette;
        let mut column = div().px(px(16.)).py(px(12.)).flex().flex_col().gap(px(14.));
        if let Some(key) = known::key(event) {
            let what = label(&format!("logEvents.what.{key}"));
            let check = label(&format!("logEvents.check.{key}"));
            let what = text_section("InfoIcon", label("logs.details.what"), what, &p);
            let check = text_section("CheckIcon", label("logs.details.check"), check, &p);
            column = column.child(what).child(check);
            for (name, value) in reasons(event, detail) {
                column = column.child(fact_row(&name, &value, &p));
            }
        } else {
            let body = detail.message.as_deref().map(preview);
            let body = body.unwrap_or_else(|| message_missing(detail));
            column = column.child(body_text(body, &p));
        }
        let explained = code_explanations(detail);
        if !explained.is_empty() {
            let title = label("logs.details.codes");
            let body = code_body(explained, &p);
            column = column.child(section("CriterionIcon", title, body, &p));
        }
        let time = fact_row(
            &label("logs.details.time"),
            &full_time(event.time, self.logs.zone),
            &p,
        );
        let channel = channel_name(&event.channel);
        let channel = fact_row(&label("logs.details.channel"), &visible(&channel), &p);
        let computer = fact_row(&label("logs.details.computer"), &detail.computer, &p);
        column = column.child(time).child(channel).child(computer);
        if !detail.fields.is_empty() {
            column = column.child(fields_section(detail, &p));
        }
        column.into_any_element()
    }

    fn logs_original(&self, event: &Event, detail: &Detail) -> AnyElement {
        let p = self.palette;
        if let Some(message) = detail.message.as_deref() {
            let id = format!("logs-original-{}", event.record);
            let box_ = div().p(px(16.));
            let box_ = box_.text_size(theme::font(13.)).text_color(p.ink);
            return box_
                .child(selectable(&id, visible(message)))
                .into_any_element();
        }
        let mut column = div().p(px(16.)).flex().flex_col().gap(px(12.));
        column = column.child(body_text(message_missing(detail), &p));
        if !detail.fields.is_empty() {
            column = column.child(fields_section(detail, &p));
        }
        column.into_any_element()
    }

    fn logs_xml(&self, event: &Event, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let id = format!("logs-xml-{}", event.record);
        let box_ = div().p(px(16.)).font_family(theme::mono_font(cx));
        let box_ = box_
            .text_size(theme::font(12.))
            .text_color(self.palette.ink);
        box_.child(selectable(&id, visible(&detail.xml)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PREVIEW_LINES, code_explanations, code_kind, code_line, copy_line, preview, short_field,
    };
    use crate::frontend::theme::label;
    use goodgood_core::event_log::codes::Kind;
    use goodgood_core::event_log::detail::Detail;

    #[test]
    fn code_fields_and_preview_follow_the_rules() {
        assert_eq!(code_kind("Status"), Some(Kind::NtStatus));
        assert_eq!(code_kind("SubStatus"), Some(Kind::NtStatus));
        assert_eq!(code_kind("errorCode"), Some(Kind::Hresult));
        assert_eq!(code_kind("HResult"), Some(Kind::Hresult));
        assert_eq!(code_kind("Result"), None);
        let text: String = (0..PREVIEW_LINES + 3)
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(preview(&text).lines().count(), PREVIEW_LINES);
    }

    #[test]
    fn code_kind_ignores_case() {
        for name in ["Status", "status", "SubStatus", "SUBSTATUS"] {
            assert_eq!(code_kind(name), Some(Kind::NtStatus));
        }
        let hr = ["errorCode", "ErrorCode", "HResult", "hresult", "hr", "HR"];
        for name in hr {
            assert_eq!(code_kind(name), Some(Kind::Hresult));
        }
        assert_eq!(code_kind("param"), None);
    }

    #[test]
    fn field_values_are_cut_to_two_hundred_characters_for_display() {
        let exact = "a".repeat(200);
        assert_eq!(short_field(&exact), exact);
        let long = "가".repeat(201);
        assert_eq!(short_field(&long), format!("{}…", "가".repeat(200)));
    }

    #[test]
    fn unknown_codes_say_there_is_no_explanation() {
        let explained = code_line("Status", "0xC000006A", Some("meaning".into()));
        let unknown = code_line("Status", "0x7", None);
        assert!(explained.contains("meaning"));
        assert!(unknown.contains("Status") && unknown.contains("0x7"));
        assert!(unknown.ends_with(&label("logs.details.noExplanation")));
        assert_ne!(explained, unknown);
    }

    #[test]
    fn copy_omits_the_name_of_empty_fields() {
        let long = format!("{}x", "가".repeat(200));
        assert_eq!(copy_line("", &long), long);
        assert_eq!(copy_line("Name", "value"), "Name: value");
    }

    #[test]
    fn preview_trims_lines_and_drops_blanks() {
        let text = "  first  \n\n\tsecond\t\n   \nthird\nfourth\nfifth\nsixth\nseventh\n";
        assert_eq!(preview(text), "first\nsecond\nthird\nfourth\nfifth\nsixth");
        assert_eq!(preview("  \n\n  "), "");
    }

    #[test]
    fn windows_update_codes_use_their_own_explanations() {
        let detail = Detail {
            fields: vec![("ErrorCode".into(), "0x80240022".into())],
            ..Detail::default()
        };
        let text = code_explanations(&detail)
            .first()
            .and_then(|(_, _, text)| text.clone());
        assert_eq!(text, Some(label("logEvents.update.allFailed")));
    }
}
