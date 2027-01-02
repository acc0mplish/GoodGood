//! AI access: the switch, the pipe's state with the last query answered, and
//! what an AI client is set up with. The host owns the pipe and answers
//! `ai_access_status`; the page asks while it shows the status card and drops
//! what it knows when the switch turns off.
use super::*;
use crate::frontend::widgets::{ButtonExt, ToastKind, Tone};
use goodgood_app::automation::protocol::{AccessStatus, LastAccess, RecentAccess};

/// The preference that allows AI clients; off until turned on.
const PREFERENCE: &str = "aiAccess";
/// The two process action switches; both off until turned on.
const PROCESS_SETTINGS: &str = "aiAccessProcessSettings";
const TERMINATE: &str = "aiAccessTerminate";
/// Executable names kept out of AI actions, edited in preferences only.
const PROTECTED_PROCESSES: &str = "aiAccessProtectedProcesses";
/// Whether AI clients may read captured traffic; on by default with the
/// narrow metadata and path scopes.
const TRAFFIC: &str = "aiAccessTraffic";
const TRAFFIC_SCOPES: &str = "aiAccessTrafficScopes";
const TRAFFIC_SCOPE_KEYS: [&str; 7] = [
    "metadata",
    "pathQuery",
    "headers",
    "requestBody",
    "responseBody",
    "sse",
    "wsFrames",
];
/// Where the host's `AccessStatus` waits for the page to draw.
const STATUS: &str = "aiAccess";
const STATUS_COMMAND: &str = "ai_access_status";
/// The existing shared wording for a client that could not be told.
const UNKNOWN_CLIENT: &str = "settings.about.diagnostics.unknown";

/// How the status card words the pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AccessState {
    Listening,
    Failed(u32),
    Stopped,
}

pub(super) fn access_state(status: Option<&AccessStatus>) -> AccessState {
    match status {
        Some(status) if status.listening => AccessState::Listening,
        Some(status) => status
            .failure
            .map(AccessState::Failed)
            .unwrap_or(AccessState::Stopped),
        None => AccessState::Stopped,
    }
}

/// The client that issued the latest query, when GoodGood could name it.
pub(super) fn last_client(last: &LastAccess) -> Option<&str> {
    last.client.as_deref().filter(|client| !client.is_empty())
}

/// The client that issued one recent query, when GoodGood could name it.
pub(super) fn recent_client(entry: &RecentAccess) -> Option<&str> {
    entry.client.as_deref().filter(|client| !client.is_empty())
}

/// The host's answer as the page reads it; a malformed answer reads as absent.
pub(super) fn parse_status(value: Option<&Value>) -> Option<AccessStatus> {
    value.and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// The three texts the setup cards copy, as they will be copied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct CopyTexts {
    pub instruction: String,
    pub config: String,
    pub command: String,
}

/// Fills the instruction template with the command and entry as they will be
/// copied, without quoting them again.
pub(super) fn instruction_from_template(template: &str, status: &AccessStatus) -> String {
    template
        .replace("{command}", &status.command_line())
        .replace("{config}", &status.client_config())
}

/// The instruction, command and client configuration of the running host.
/// Off or before the host answers, everything is empty so nothing stale is
/// copied.
pub(super) fn copy_texts(status: Option<&AccessStatus>, on: bool, template: &str) -> CopyTexts {
    let Some(status) = status.filter(|status| on && !status.program.is_empty()) else {
        return CopyTexts::default();
    };
    CopyTexts {
        instruction: instruction_from_template(template, status),
        config: status.client_config(),
        command: status.command_line(),
    }
}

impl Desktop {
    /// Whether the AI clients are allowed to query GoodGood.
    pub(in crate::frontend) fn ai_access_enabled(&self) -> bool {
        self.prefs.get(PREFERENCE, false)
    }

    /// Sends the stored action switches and protected names to the host, so
    /// a proposal is judged by what the settings page last saved.
    pub(in crate::frontend) fn sync_ai_action_switches(&self) {
        crate::automation::set_action_switches(
            self.prefs.get(PROCESS_SETTINGS, false),
            self.prefs.get(TERMINATE, false),
            self.prefs
                .get::<Vec<String>>(PROTECTED_PROCESSES, Vec::new()),
        );
        let scopes = self.ai_traffic_scopes();
        crate::automation::set_traffic_access(self.prefs.get(TRAFFIC, true), scopes);
    }

    /// The traffic scopes AI clients may read and receive by default.
    pub(in crate::frontend) fn ai_traffic_scopes(&self) -> Vec<String> {
        let saved = self
            .prefs
            .get::<Vec<String>>(TRAFFIC_SCOPES, vec!["metadata".into(), "pathQuery".into()]);
        let mut scopes: Vec<String> = saved
            .into_iter()
            .filter(|scope| TRAFFIC_SCOPE_KEYS.contains(&scope.as_str()))
            .collect();
        scopes.dedup();
        if scopes.is_empty() {
            scopes.push("metadata".into());
        }
        scopes
    }

    /// Toggles one traffic scope, keeping at least one scope selected.
    fn toggle_ai_traffic_scope(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let mut scopes = self.ai_traffic_scopes();
        if let Some(index) = scopes.iter().position(|scope| scope == key) {
            if scopes.len() > 1 {
                scopes.remove(index);
            }
        } else {
            scopes.push(key.to_owned());
        }
        self.prefs.set(TRAFFIC_SCOPES, &scopes);
        self.sync_ai_action_switches();
        cx.notify();
    }

    /// Saves one of the two action switches and tells the host at once.
    pub(in crate::frontend) fn ai_action_preference(
        &mut self,
        key: &str,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        self.prefs.set(key, json!(on));
        self.sync_ai_action_switches();
        cx.notify();
    }

    /// Saves the switch and keeps the screen state consistent with it: off
    /// folds the status and setup cards and drops what was copied, on asks
    /// the host for the pipe's state at once.
    fn set_ai_access(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.preference(PREFERENCE, json!(on), window, cx);
        self.sync_ai_action_switches();
        if on {
            self.ui.errors.remove("aiAccessStatus");
            self.request(STATUS_COMMAND, json!({}), Some(STATUS), window, cx);
        } else {
            self.data.remove(STATUS);
            self.data.remove("aiAccessCopy");
            self.ui.errors.remove("aiAccessStatus");
            self.ui.ai_access_recent_open = false;
        }
        cx.notify();
    }

    /// Asks the host to try opening the pipe again and answers with the new
    /// state; the button is inert while this is in flight.
    fn ai_access_retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ui.busy.contains("aiAccessRetry") {
            return;
        }
        if self.options.fixture.is_none() {
            self.ui.busy.insert("aiAccessRetry".into());
        }
        self.ui.errors.remove("aiAccessStatus");
        self.request(STATUS_COMMAND, json!({"retry": true}), None, window, cx);
        cx.notify();
    }

    /// Copies `text` and notes the outcome; fixture input does not overwrite
    /// the user's clipboard.
    fn ai_copy(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            self.notify_toast(ToastKind::Error, label("aiAccess.copyFailed"));
        } else {
            if self.options.fixture.is_some() {
                self.data.insert("aiAccessCopy".into(), json!(text));
            } else {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            self.notify_toast_for(ToastKind::Success, label("aiAccess.setup.copied"), 1800);
        }
        cx.notify();
    }

    fn ai_copy_button(
        &self,
        id: &'static str,
        key: &'static str,
        text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.btn(id, label(key), Some("CopyIcon"), Tone::Plain)
            .inert(text.is_empty())
            .on_click(cx.listener(move |this, _, _window, cx| {
                this.ai_copy(text.clone(), cx);
            }))
            .into_any_element()
    }

    /// Text shown in a framed box as it will be copied.
    fn ai_copied_text(&self, text: &str, mono: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let body = div()
            .mt(px(6.))
            .px(px(10.))
            .py(px(8.))
            .min_w_0()
            .border_1()
            .border_color(p.stroke)
            .rounded(px(6.))
            .bg(p.layer_strong)
            .text_size(theme::font(12.))
            .text_color(p.ink)
            .whitespace_normal();
        let body = if mono {
            body.font_family(theme::mono_font(cx))
        } else {
            body
        };
        body.child(if text.is_empty() {
            label("format.missing")
        } else {
            text.to_owned()
        })
        .into_any_element()
    }

    /// The AI access section: the switch always, and while it is on the
    /// pipe's state, the setup cards and what is sent.
    pub(super) fn ai_access_cards(
        &mut self,
        cards: &mut Vec<(CardWidth, AnyElement)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = self.palette;
        let on = self.ai_access_enabled();
        let status = parse_status(self.data.get(STATUS));

        let state = access_state(status.as_ref());
        let recent = status
            .as_ref()
            .map(|status| status.recent.as_slice())
            .unwrap_or(&[]);
        let last = status.as_ref().and_then(|status| status.last.as_ref());
        let last_text = match last {
            Some(last) => {
                let client = last_client(last)
                    .map(str::to_owned)
                    .unwrap_or_else(|| label(UNKNOWN_CLIENT));
                tr!(
                    "aiAccess.status.last",
                    time = short_time(last.at),
                    client = client
                )
            }
            None => label("aiAccess.status.never"),
        };
        let (state_line, failure) = match state {
            AccessState::Listening => (Some(label("aiAccess.status.listening")), None),
            AccessState::Failed(code) => (None, Some(tr!("aiAccess.status.failure", code = code))),
            AccessState::Stopped => (Some(label("aiAccess.status.stopped")), None),
        };
        let error = if on {
            failure.or_else(|| {
                status
                    .is_none()
                    .then(|| self.ui.errors.get("aiAccessStatus").cloned())
                    .flatten()
            })
        } else {
            None
        };
        // The switch card also carries the pipe's state and the last query
        // answered: a card of its own after this one was not drawn in every
        // layout, so the state stays beside the switch that turns it on.
        let mut allow_desc = div()
            .flex()
            .flex_col()
            .child(label("aiAccess.allow.desc"))
            .when(!on, |d| {
                d.child(div().text_color(p.muted).child(label("aiAccess.offHint")))
            });
        if on {
            let retrying = self.ui.busy.contains("aiAccessRetry");
            let failed = error.is_some() || retrying;
            let mut status = div()
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.ink)
                        .child(label("aiAccess.status.title")),
                )
                .when_some(state_line, |d, line| {
                    d.child(div().text_color(p.ink).child(line))
                })
                .child(div().text_color(p.muted).child(last_text));
            if failed {
                status = status.child(
                    div().mt(px(4.)).flex().items_center().gap(px(8.)).child(
                        self.btn(
                            "ai-access-retry",
                            label(if retrying {
                                "aiAccess.status.retrying"
                            } else {
                                "aiAccess.status.retry"
                            }),
                            None,
                            Tone::Plain,
                        )
                        .inert(retrying)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ai_access_retry(window, cx);
                        })),
                    ),
                );
            }
            if !recent.is_empty() {
                let open = self.ui.ai_access_recent_open;
                status = status.child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            self.btn_small(
                                "ai-access-recent-toggle",
                                tr!("aiAccess.recent.toggle", count = recent.len()),
                                Some(if open { "ChevronUp" } else { "ChevronDown" }),
                                Tone::Plain,
                            )
                            .on_click(cx.listener(
                                |this, _, _window, cx| {
                                    this.ui.ai_access_recent_open = !this.ui.ai_access_recent_open;
                                    cx.notify();
                                },
                            )),
                        )
                        .when(open, |d| {
                            let mut list = div().flex().flex_col().gap(px(2.));
                            for entry in recent {
                                let client = recent_client(entry)
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| label(UNKNOWN_CLIENT));
                                let result = label(if entry.ok {
                                    "aiAccess.recent.ok"
                                } else {
                                    "aiAccess.recent.refused"
                                });
                                let line = tr!(
                                    "aiAccess.recent.entry",
                                    time = short_time(entry.at),
                                    client = client,
                                    tool = entry.tool.clone(),
                                    result = result
                                );
                                let scopes: Vec<String> = entry
                                    .scopes
                                    .iter()
                                    .map(|scope| label(&format!("aiAccess.traffic.scope.{scope}")))
                                    .collect();
                                let line = if scopes.is_empty() {
                                    line
                                } else {
                                    format!(
                                        "{} · {}",
                                        line,
                                        tr!("aiAccess.recent.scopes", scopes = scopes.join(", "))
                                    )
                                };
                                let mut row = div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(theme::font(12.))
                                    .text_color(if entry.ok { p.muted } else { p.danger })
                                    .child(div().min_w_0().truncate().child(line));
                                if let Some(flow_id) = entry.flow_id
                                    && entry.ok
                                {
                                    let flow_time = entry.flow_time;
                                    row = row.child(
                                        self.btn_small(
                                            format!("ai-flow-goto-{flow_id}-{}", entry.at),
                                            label("aiAccess.traffic.goToFlow"),
                                            None,
                                            Tone::Plain,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.act(
                                                    Action::Traffic(
                                                        "goFlow".into(),
                                                        json!({
                                                            "id": flow_id,
                                                            "time": flow_time,
                                                        }),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ),
                                    );
                                }
                                list = list.child(row);
                            }
                            d.child(list).child(
                                div()
                                    .text_size(theme::font(11.))
                                    .text_color(p.muted)
                                    .child(label("aiAccess.recent.note")),
                            )
                        }),
                );
            }
            allow_desc = allow_desc.child(status);
        }
        let switch = self.toggle(
            PREFERENCE,
            label("aiAccess.allow.title"),
            on,
            false,
            |this, on, window, cx| this.set_ai_access(on, window, cx),
            window,
            cx,
        );
        cards.push((
            CardWidth::Full,
            self.setting(
                "aiAccess",
                self.glyph("ChatIcon"),
                label("aiAccess.allow.title"),
                Some(allow_desc.into_any_element()),
                error,
                vec![switch],
                false,
            ),
        ));
        if !on {
            return;
        }

        // Process actions are allowed one kind at a time and are off until
        // switched on; both ask in a confirmation dialog before running.
        let process_desc = div()
            .flex()
            .flex_col()
            .child(label("aiAccess.actions.processSettings.desc"));
        let process_switch = self.toggle(
            PROCESS_SETTINGS,
            label("aiAccess.actions.processSettings.title"),
            self.prefs.get(PROCESS_SETTINGS, false),
            false,
            |this, on, _window, cx| {
                this.ai_action_preference(PROCESS_SETTINGS, on, cx);
            },
            window,
            cx,
        );
        cards.push((
            CardWidth::Full,
            self.setting(
                "aiAccessProcessSettings",
                self.glyph("BoltIcon"),
                label("aiAccess.actions.processSettings.title"),
                Some(process_desc.into_any_element()),
                None,
                vec![process_switch],
                false,
            ),
        ));
        let terminate_desc = div()
            .flex()
            .flex_col()
            .child(label("aiAccess.actions.terminate.desc"));
        let terminate_switch = self.toggle(
            TERMINATE,
            label("aiAccess.actions.terminate.title"),
            self.prefs.get(TERMINATE, false),
            false,
            |this, on, _window, cx| {
                this.ai_action_preference(TERMINATE, on, cx);
            },
            window,
            cx,
        );
        cards.push((
            CardWidth::Full,
            self.setting(
                "aiAccessTerminate",
                self.glyph("PowerIcon"),
                label("aiAccess.actions.terminate.title"),
                Some(terminate_desc.into_any_element()),
                None,
                vec![terminate_switch],
                false,
            ),
        ));

        // Captured traffic reading and the scopes it may return. The switch
        // and scopes are sent to the host at once, like the action switches.
        let traffic_on = self.prefs.get(TRAFFIC, true);
        let selected_scopes = self.ai_traffic_scopes();
        let mut traffic_desc = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label("aiAccess.traffic.desc"));
        if traffic_on {
            traffic_desc = traffic_desc
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.ink)
                        .child(label("aiAccess.traffic.scopesTitle")),
                )
                .child(
                    div()
                        .text_color(p.muted)
                        .child(label("aiAccess.traffic.scopesDesc")),
                );
            let mut chips = div().flex().flex_wrap().items_center().gap_1();
            for key in TRAFFIC_SCOPE_KEYS {
                let active = selected_scopes.iter().any(|scope| scope == key);
                chips = chips.child(
                    self.btn_small(
                        format!("ai-traffic-scope-{key}"),
                        label(&format!("aiAccess.traffic.scope.{key}")),
                        None,
                        if active { Tone::Accent } else { Tone::Plain },
                    )
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.toggle_ai_traffic_scope(key, cx);
                    })),
                );
            }
            traffic_desc = traffic_desc.child(chips);
        }
        let traffic_switch = self.toggle(
            TRAFFIC,
            label("aiAccess.traffic.title"),
            traffic_on,
            false,
            |this, on, _window, cx| {
                this.prefs.set(TRAFFIC, json!(on));
                this.sync_ai_action_switches();
                cx.notify();
            },
            window,
            cx,
        );
        cards.push((
            CardWidth::Full,
            self.setting(
                "aiAccessTraffic",
                self.glyph("GlobeIcon"),
                label("aiAccess.traffic.title"),
                Some(traffic_desc.into_any_element()),
                None,
                vec![traffic_switch],
                false,
            ),
        ));

        let template = goodgood_core::i18n::text("aiAccess.setup.instructionText");
        let texts = copy_texts(status.as_ref(), on, &template);

        // One instruction an AI client that can edit its own configuration
        // turns into the server entry.
        let instruction = self.ai_copy_button(
            "ai-copy-instruction",
            "aiAccess.setup.copyInstruction",
            texts.instruction.clone(),
            cx,
        );
        let instruction_desc = div()
            .flex()
            .flex_col()
            .child(label("aiAccess.setup.instructionDesc"))
            .child(self.ai_copied_text(&texts.instruction, false, cx))
            .into_any_element();
        cards.push((
            CardWidth::Full,
            self.setting_wrapping(
                "aiAccessInstruction",
                self.glyph("ChatIcon"),
                label("aiAccess.setup.instruction"),
                Some(instruction_desc),
                None,
                vec![instruction],
            ),
        ));

        // The client's own configuration entry and the command it launches.
        let config_button = self.ai_copy_button(
            "ai-copy-config",
            "aiAccess.setup.copyConfig",
            texts.config.clone(),
            cx,
        );
        let command_button = self.ai_copy_button(
            "ai-copy-command",
            "aiAccess.setup.copyCommand",
            texts.command.clone(),
            cx,
        );
        let client_desc = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().child(label("aiAccess.setup.intro")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(label("aiAccess.setup.config")),
                    )
                    .child(div().child(label("aiAccess.setup.configDesc")))
                    .child(self.ai_copied_text(&texts.config, true, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(label("aiAccess.setup.command")),
                    )
                    .child(div().child(label("aiAccess.setup.commandDesc")))
                    .child(self.ai_copied_text(&texts.command, true, cx)),
            )
            .into_any_element();
        cards.push((
            CardWidth::Full,
            self.setting_wrapping(
                "aiAccessClient",
                self.glyph("RunTaskIcon"),
                label("aiAccess.setup.title"),
                Some(client_desc),
                None,
                vec![config_button, command_button],
            ),
        ));

        cards.push((
            CardWidth::Full,
            self.setting(
                "aiAccessPrivacy",
                self.glyph("ShieldIcon"),
                label("aiAccess.privacy.title"),
                Some(label("aiAccess.privacy.body").into_any_element()),
                None,
                vec![],
                false,
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::{AccessState, access_state, copy_texts, last_client, parse_status, recent_client};
    use goodgood_app::automation::protocol::{AccessStatus, LastAccess};
    use serde_json::{Value, json};

    const TEMPLATE: &str =
        "Add MCP server goodgood over stdio.\nCommand: {command}\nEntry:\n{config}";

    fn status(program: &str, args: &[&str]) -> AccessStatus {
        AccessStatus {
            program: program.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn off_and_before_an_answer_there_is_nothing_to_copy() {
        let ready = AccessStatus {
            listening: true,
            program: r"C:\Program Files\GoodGood\GoodGood.exe".into(),
            args: vec!["--mcp".into()],
            ..Default::default()
        };
        assert_eq!(
            copy_texts(Some(&ready), false, TEMPLATE),
            Default::default()
        );
        assert_eq!(copy_texts(None, true, TEMPLATE), Default::default());
        let blank = status("", &["--mcp"]);
        assert_eq!(copy_texts(Some(&blank), true, TEMPLATE), Default::default());
        // Turning it off leaves the host's answer with nothing shown or copied.
        let texts = copy_texts(Some(&ready), true, TEMPLATE);
        assert!(!texts.command.is_empty());
        assert!(!texts.config.is_empty());
        assert!(!texts.instruction.is_empty());
        assert_eq!(copy_texts(Some(&ready), false, TEMPLATE).command, "");
    }

    #[test]
    fn the_copied_texts_quote_spaces_and_escape_json() {
        let host = status(
            r"C:\Program Files\GoodGood\goodgood.exe",
            &["--mcp", "--identifier", "dev.goodgood.test"],
        );
        let texts = copy_texts(Some(&host), true, TEMPLATE);
        assert_eq!(
            texts.command,
            r#""C:\Program Files\GoodGood\goodgood.exe" --mcp --identifier dev.goodgood.test"#
        );
        let config: Value = serde_json::from_str(&texts.config).unwrap();
        assert_eq!(
            config,
            json!({
                "mcpServers": {
                    "goodgood": {
                        "command": r"C:\Program Files\GoodGood\goodgood.exe",
                        "args": ["--mcp", "--identifier", "dev.goodgood.test"],
                    }
                }
            })
        );
        // The instruction carries the command and the configuration as they
        // are copied, with single quotes left to the client's own format.
        assert!(texts.instruction.contains(&texts.command));
        assert!(texts.instruction.contains(&texts.config));
        assert!(!texts.instruction.contains("{command}"));
        assert!(!texts.instruction.contains("{config}"));
        assert!(!texts.instruction.contains("''--mcp''"));

        // Arguments with spaces are quoted as one command-line part and stay
        // one JSON string.
        let spaced = status(r"C:\GoodGood\goodgood.exe", &["--mcp", "a b"]);
        let command = copy_texts(Some(&spaced), true, TEMPLATE).command;
        assert_eq!(command, r#"C:\GoodGood\goodgood.exe --mcp "a b""#);
        let config: Value =
            serde_json::from_str(&copy_texts(Some(&spaced), true, TEMPLATE).config).unwrap();
        assert_eq!(config["mcpServers"]["goodgood"]["args"][1], json!("a b"));
    }

    #[test]
    fn the_status_answer_tells_the_state_and_its_client() {
        let listening = AccessStatus {
            listening: true,
            ..Default::default()
        };
        assert_eq!(access_state(Some(&listening)), AccessState::Listening);
        let failed = AccessStatus {
            listening: false,
            failure: Some(231),
            ..Default::default()
        };
        assert_eq!(access_state(Some(&failed)), AccessState::Failed(231));
        let stopped = AccessStatus::default();
        assert_eq!(access_state(Some(&stopped)), AccessState::Stopped);
        assert_eq!(access_state(None), AccessState::Stopped);

        assert_eq!(
            last_client(&LastAccess {
                at: 1_700_000_000_000,
                client: Some("Claude Code".into()),
            }),
            Some("Claude Code")
        );
        assert_eq!(
            last_client(&LastAccess {
                at: 1_700_000_000_000,
                client: None,
            }),
            None
        );
        assert_eq!(
            last_client(&LastAccess {
                at: 0,
                client: Some(String::new()),
            }),
            None
        );

        // The host's camelCase JSON is read as `AccessStatus`; malformed
        // answers read as absent rather than as an off pipe.
        let answer = json!({
            "listening": true,
            "failure": null,
            "program": r"C:\Program Files\GoodGood\GoodGood.exe",
            "args": ["--mcp"],
            "last": {"at": 1_700_000_000_000_i64, "client": null}
        });
        let parsed = parse_status(Some(&answer)).expect("parsed");
        assert!(parsed.listening);
        assert_eq!(parsed.program, r"C:\Program Files\GoodGood\GoodGood.exe");
        assert_eq!(parsed.args, ["--mcp"]);
        assert_eq!(
            parsed.last.as_ref().map(|last| last.at),
            Some(1_700_000_000_000)
        );
        assert!(parse_status(None).is_none());
        assert!(parse_status(Some(&json!("not an object"))).is_none());
    }

    #[test]
    fn recent_queries_keep_the_tool_name_and_result() {
        let answer = json!({
            "listening": true,
            "recent": [
                {
                    "at": 1_700_000_000_000_i64,
                    "client": "Claude Code",
                    "tool": "get_overview",
                    "ok": true,
                },
                {
                    "at": 1_700_000_001_000_i64,
                    "client": null,
                    "tool": "propose_process_action",
                    "ok": false,
                },
                {
                    "at": 1_700_000_002_000_i64,
                    "client": "Claude Code",
                    "tool": "get_traffic_flow",
                    "ok": true,
                    "flowId": 42,
                    "flowTime": 1_699_999_000_000_i64,
                    "scopes": ["metadata", "pathQuery"],
                },
            ]
        });
        let parsed = parse_status(Some(&answer)).expect("parsed");
        assert_eq!(parsed.recent.len(), 3);
        assert_eq!(parsed.recent[0].tool, "get_overview");
        assert!(parsed.recent[0].ok);
        assert_eq!(recent_client(&parsed.recent[0]), Some("Claude Code"));
        assert_eq!(parsed.recent[1].tool, "propose_process_action");
        assert!(!parsed.recent[1].ok);
        assert_eq!(recent_client(&parsed.recent[1]), None);
        assert_eq!(parsed.recent[2].flow_id, Some(42));
        assert_eq!(parsed.recent[2].flow_time, Some(1_699_999_000_000));
        assert_eq!(parsed.recent[2].scopes, vec!["metadata", "pathQuery"]);
        assert_eq!(parsed.recent[0].flow_id, None);
        assert!(parsed.recent[0].scopes.is_empty());
    }
}
