//! Editors section: cards that open the environment variable and hosts
//! editors.

use super::*;

impl Desktop {
    pub(super) fn editors_cards(
        &mut self,
        cards: &mut Vec<(CardWidth, AnyElement)>,
        cx: &mut Context<Self>,
    ) {
        let env_open = self
            .btn(
                "open-env-editor",
                label("editors.open"),
                Some("DocumentIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("envEditor", json!({}), window, cx);
            }))
            .into_any_element();
        cards.push((
            CardWidth::Full,
            self.setting_text_wrapping(
                "envEditor",
                "ListIcon",
                "editors.env.cardTitle",
                "editors.env.desc",
                vec![env_open],
            ),
        ));
        let hosts_open = self
            .btn(
                "open-hosts-editor",
                label("editors.open"),
                Some("DocumentIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("hostsEditor", json!({}), window, cx);
            }))
            .into_any_element();
        cards.push((
            CardWidth::Full,
            self.setting_text_wrapping(
                "hostsEditor",
                "DocumentIcon",
                "editors.hosts.cardTitle",
                "editors.hosts.desc",
                vec![hosts_open],
            ),
        ));
    }
}
