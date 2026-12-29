//! The saved event log file's banner and read failure, above the table.
use super::*;

pub(super) fn period_text(period: model::Period, file: bool, zone: model::LogZone) -> String {
    match period {
        model::Period::Day => label("logs.period.day"),
        model::Period::Week => label("logs.period.week"),
        model::Period::Month => label("logs.period.month"),
        model::Period::All if file => label("logs.file.periodAll"),
        model::Period::All => label("logs.period.all"),
        model::Period::Custom(from, to) => tr!(
            "logs.tag.zoom",
            from = super::helpers::short_time(from, zone),
            to = super::helpers::short_time(to, zone)
        ),
    }
}

impl Desktop {
    pub(super) fn logs_file_failure(&self, failures: &[(String, Failure)]) -> AnyElement {
        let p = self.palette;
        let reason = failures.first().map_or_else(
            || label("logs.failure.missing"),
            |(_, failure)| super::helpers::failure_text(failure),
        );
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_size(theme::font(13.))
            .text_color(p.muted)
            .child(icon("WarningIcon", p.danger).size(px(18.)))
            .child(reason)
            .into_any_element()
    }

    /// How to leave a view opened from an item: back to the page it came
    /// from, or to the logs view it was opened from.
    pub(super) fn logs_item_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.logs.file.is_some() || self.logs.text_open {
            return None;
        }
        if !self.logs.in_item_view() {
            return None;
        }
        let p = self.palette;
        let name = match &self.logs.return_page {
            Some(page) => label(&format!("shell.page.{page}")),
            None => {
                let view = self.logs.item_origin_view()?;
                label(match view {
                    model::View::Key => "logs.view.key",
                    model::View::Groups => "logs.view.groups",
                    model::View::All => "logs.view.all",
                })
            }
        };
        let back = tr!("logs.itemView.back", name = name);
        let button = self
            .btn_small("logs-item-back", back, Some("ArrowRightIcon"), Tone::Plain)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::Back), window, cx)
            }));
        Some(
            div()
                .flex_shrink_0()
                .mx(px(12.))
                .mt(px(8.))
                .px(px(12.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .border_1()
                .border_color(p.accent.opacity(0.4))
                .rounded(px(6.))
                .bg(p.accent.opacity(0.08))
                .text_size(theme::font(12.))
                .text_color(p.ink)
                .child(icon("InfoIcon", p.accent).size(px(16.)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(label("logs.itemView.banner")),
                )
                .child(button)
                .into_any_element(),
        )
    }

    pub(super) fn logs_file_banner(
        &self,
        shown: &model::Shown,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let files = &self.logs.files;
        if files.is_empty() {
            return None;
        }
        let title = if files.len() == 1 {
            let name = files[0].file_name().map_or_else(
                || files[0].to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
            tr!("logs.file.banner", name = name)
        } else {
            tr!(
                "logs.file.bannerMany",
                count = theme::count(files.len() as f64)
            )
        };
        let path_text = files
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let period = period_text(self.logs.period, true, self.logs.zone);
        let total = super::helpers::tally_total(&shown.tally);
        let count = tr!("logs.file.count", count = theme::count(total as f64));
        let info = div()
            .id("logs-file-info")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().font_weight(theme::LABEL_WEIGHT).child(title))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(format!("{period} · {count}")),
            )
            .tooltip(move |window, cx| widgets::tooltip(path_text.clone(), window, cx));
        let button = self
            .btn_small(
                "logs-file-return",
                label("logs.file.return"),
                Some("ArrowRightIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::CloseFile), window, cx)
            }));
        Some(
            div()
                .flex_shrink_0()
                .mx(px(12.))
                .mt(px(8.))
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .border_1()
                .border_color(p.accent.opacity(0.4))
                .rounded(px(6.))
                .bg(p.accent.opacity(0.08))
                .text_size(theme::font(12.))
                .text_color(p.ink)
                .child(icon("InfoIcon", p.accent).size(px(16.)).flex_shrink_0())
                .child(info)
                .child(button)
                .into_any_element(),
        )
    }
}
