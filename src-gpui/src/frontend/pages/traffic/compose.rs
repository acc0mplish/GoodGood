//! Request compose and edit-and-replay screen for the traffic page.
use super::*;
use crate::frontend::widgets::Tone;

const COMPOSE_HEADER_PREFIX: &str = "trafficComposeHeader.";
const COMPOSE_METHOD: &str = "trafficComposeMethod";
const COMPOSE_URL: &str = "trafficComposeUrl";
const COMPOSE_BODY: &str = "trafficComposeBody";

fn compose_error_code(error: &Value) -> String {
    error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))
        .unwrap_or("failed")
        .to_owned()
}

fn compose_request_json(
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: &str,
    source_id: Option<u64>,
    kind: &str,
) -> Value {
    json!({
        "method": method,
        "url": url,
        "headers": headers,
        "body": body,
        "sourceId": source_id,
        "kind": kind,
    })
}

fn compose_curl_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &str,
) -> String {
    if url.trim().is_empty() {
        return String::new();
    }
    let detail = json!({
        "summary": {"method": method, "url": url.trim()},
        "request": {
            "headers": headers,
            "text": body,
            "binary": false,
        }
    });
    super::traffic_curl(&detail)
}

impl Desktop {
    fn seed_compose_forms(
        &mut self,
        method: &str,
        url: &str,
        body: &str,
        headers: &[(String, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.traffic_debug.compose_headers = headers.to_vec();
        self.set_form(COMPOSE_METHOD, method, window, cx);
        self.set_form(COMPOSE_URL, url, window, cx);
        self.set_form(COMPOSE_BODY, body, window, cx);
        self.seed_compose_headers(window, cx);
    }

    fn seed_compose_headers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form_prefix(COMPOSE_HEADER_PREFIX);
        let headers = self.traffic_debug.compose_headers.clone();
        for (index, (name, value)) in headers.iter().enumerate() {
            self.set_form(
                &format!("{COMPOSE_HEADER_PREFIX}{index}.name"),
                name,
                window,
                cx,
            );
            self.set_form(
                &format!("{COMPOSE_HEADER_PREFIX}{index}.value"),
                value,
                window,
                cx,
            );
        }
    }

    fn compose_form_headers(&self, cx: &App) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        for index in 0..self.traffic_debug.compose_headers.len() {
            let name = self
                .form_text(&format!("{COMPOSE_HEADER_PREFIX}{index}.name"), cx)
                .trim()
                .to_owned();
            let value = self
                .form_text(&format!("{COMPOSE_HEADER_PREFIX}{index}.value"), cx)
                .trim()
                .to_owned();
            if name.is_empty() && value.is_empty() {
                continue;
            }
            headers.push((name, value));
        }
        headers
    }

    fn open_empty_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.traffic_debug.view = "compose".into();
        self.traffic_debug.compose_source_id = None;
        self.traffic_debug.compose_kind = "compose".into();
        self.traffic_debug.compose_error = None;
        self.traffic_debug.compose_sending = false;
        self.traffic_debug.compose_loading = false;
        self.seed_compose_forms("GET", "", "", &[], window, cx);
    }

    fn open_replay_compose(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.traffic_debug.view = "compose".into();
        self.traffic_debug.compose_source_id = Some(id);
        self.traffic_debug.compose_kind = "replay".into();
        self.traffic_debug.compose_error = None;
        self.traffic_debug.compose_sending = false;
        self.traffic_debug.compose_loading = true;
        self.seed_compose_forms("", "", "", &[], window, cx);
        self.request("traffic_replay_draft", json!({"id": id}), None, window, cx);
    }

    /// Handles results of the compose commands.
    pub(in crate::frontend) fn traffic_compose_complete(
        &mut self,
        command: &str,
        args: &Value,
        result: &Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if command == "traffic_replay_draft" {
            let id = args["id"].as_u64();
            if id != self.traffic_debug.compose_source_id {
                return true;
            }
            self.traffic_debug.compose_loading = false;
            match result {
                Ok(value) if value.is_object() => {
                    let method = text(value, "method");
                    let method = if method.is_empty() { "GET" } else { method };
                    let url = text(value, "url").to_owned();
                    let body = text(value, "body").to_owned();
                    let headers: Vec<(String, String)> = value["headers"]
                        .as_array()
                        .map(|rows| {
                            rows.iter()
                                .filter_map(|row| {
                                    let pair = row.as_array()?;
                                    Some((
                                        pair.first()?.as_str()?.to_owned(),
                                        pair.get(1)
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_owned(),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let source = value["sourceId"].as_u64().or(id);
                    let kind = value["kind"].as_str().unwrap_or("replay").to_owned();
                    self.traffic_debug.compose_source_id = source;
                    self.traffic_debug.compose_kind = kind;
                    self.traffic_debug.compose_error = None;
                    self.seed_compose_forms(method, &url, &body, &headers, window, cx);
                }
                Ok(_) => {
                    self.traffic_debug.compose_error = Some("replayUnsupported".into());
                }
                Err(error) => {
                    self.traffic_debug.compose_error = Some(compose_error_code(error));
                }
            }
            cx.notify();
            return true;
        }
        if command == "send_traffic_request" {
            self.traffic_debug.compose_sending = false;
            match result {
                Ok(value) => {
                    let id = value.as_u64();
                    self.traffic_debug.compose_error = None;
                    self.traffic_debug.view.clear();
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.compose.sent"),
                    );
                    if self.page == "network" && self.network_view == "traffic" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    }
                    if let Some(id) = id {
                        self.act(
                            Action::Traffic("select".into(), json!({"id": id})),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    self.traffic_debug.compose_error = Some(compose_error_code(error));
                }
            }
            cx.notify();
            return true;
        }
        false
    }

    /// Handles actions for the request compose screen.
    pub(in crate::frontend) fn traffic_compose_act(
        &mut self,
        key: &str,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "debugCompose" => {
                if self.traffic_debug.view == "compose" {
                    self.traffic_debug.view.clear();
                } else {
                    self.open_empty_compose(window, cx);
                }
            }
            "composeFrom" => {
                let Some(id) = value["id"].as_u64().or_else(|| value.as_u64()) else {
                    return true;
                };
                self.open_replay_compose(id, window, cx);
            }
            "composeHeaderAdd" => {
                let index = self.traffic_debug.compose_headers.len();
                self.traffic_debug
                    .compose_headers
                    .push((String::new(), String::new()));
                self.set_form(
                    &format!("{COMPOSE_HEADER_PREFIX}{index}.name"),
                    "",
                    window,
                    cx,
                );
                self.set_form(
                    &format!("{COMPOSE_HEADER_PREFIX}{index}.value"),
                    "",
                    window,
                    cx,
                );
            }
            "composeHeaderDelete" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                if index < self.traffic_debug.compose_headers.len() {
                    self.traffic_debug.compose_headers.remove(index);
                    self.seed_compose_headers(window, cx);
                }
            }
            "composeSend" => {
                if self.traffic_debug.compose_sending || self.traffic_debug.compose_loading {
                    return true;
                }
                let headers = self.compose_form_headers(cx);
                let request = compose_request_json(
                    self.form_text(COMPOSE_METHOD, cx).trim(),
                    self.form_text(COMPOSE_URL, cx).trim(),
                    headers,
                    &self.form_text(COMPOSE_BODY, cx),
                    self.traffic_debug.compose_source_id,
                    if self.traffic_debug.compose_kind.is_empty() {
                        "compose"
                    } else {
                        self.traffic_debug.compose_kind.as_str()
                    },
                );
                self.traffic_debug.compose_sending = true;
                self.traffic_debug.compose_error = None;
                self.request(
                    "send_traffic_request",
                    json!({"request": request}),
                    None,
                    window,
                    cx,
                );
            }
            "composeCopyCurl" => {
                let headers = self.compose_form_headers(cx);
                let command = compose_curl_request(
                    self.form_text(COMPOSE_METHOD, cx).trim(),
                    self.form_text(COMPOSE_URL, cx).trim(),
                    &headers,
                    &self.form_text(COMPOSE_BODY, cx),
                );
                if !command.is_empty() {
                    self.act(Action::Copy(command, "connections.copied.curl"), window, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// The compose / edit-and-replay panel shown in the debug area.
    pub(in crate::frontend) fn traffic_compose_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let mut block = div().flex().flex_col().gap(px(6.));
        block = block.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.ink)
                        .child(label("connections.traffic.compose.title")),
                )
                .child(
                    self.btn_small(
                        "traffic-compose-send",
                        label("connections.traffic.compose.send"),
                        None,
                        Tone::Accent,
                    )
                    .inert(self.traffic_debug.compose_sending || self.traffic_debug.compose_loading)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("composeSend".into(), Value::Null),
                            window,
                            cx,
                        );
                    })),
                )
                .child({
                    let url_empty = self.form_text(COMPOSE_URL, cx).trim().is_empty();
                    self.btn_small(
                        "traffic-compose-curl",
                        label("connections.traffic.compose.copyCurl"),
                        Some("CopyIcon"),
                        Tone::Plain,
                    )
                    .inert(url_empty || self.traffic_debug.compose_loading)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("composeCopyCurl".into(), Value::Null),
                            window,
                            cx,
                        );
                    }))
                }),
        );
        let relation = match self.traffic_debug.compose_source_id {
            Some(id) => tr!("connections.traffic.compose.fromSource", id = id),
            None => label("connections.traffic.compose.new"),
        };
        block = block.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.io)
                .child(relation),
        );
        if self.traffic_debug.compose_loading {
            block = block.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.compose.loading")),
            );
        } else {
            block = block.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(6.))
                    .child(div().w(px(110.)).child(self.debug_field(
                        "connections.traffic.column.method",
                        COMPOSE_METHOD,
                        "connections.traffic.compose.methodPlaceholder",
                        !self.traffic_debug.compose_sending,
                        window,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(260.)).child(self.debug_field(
                        "connections.traffic.compose.url",
                        COMPOSE_URL,
                        "connections.traffic.compose.urlPlaceholder",
                        !self.traffic_debug.compose_sending,
                        window,
                        cx,
                    ))),
            );
            block = block.child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(label("connections.traffic.compose.headers")),
            );
            let mut headers = div().flex().flex_col().gap(px(3.));
            for index in 0..self.traffic_debug.compose_headers.len() {
                let name_key = format!("{COMPOSE_HEADER_PREFIX}{index}.name");
                let value_key = format!("{COMPOSE_HEADER_PREFIX}{index}.value");
                headers = headers.child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(4.))
                        .child(div().w(px(180.)).child(self.form_input(
                            &name_key,
                            "connections.traffic.compose.headerName",
                            !self.traffic_debug.compose_sending,
                            window,
                            cx,
                        )))
                        .child(div().flex_1().min_w(px(160.)).child(self.form_input(
                            &value_key,
                            "connections.traffic.compose.headerValue",
                            !self.traffic_debug.compose_sending,
                            window,
                            cx,
                        )))
                        .child(
                            self.btn_small(
                                format!("traffic-compose-header-delete-{index}"),
                                label("connections.traffic.compose.remove"),
                                None,
                                Tone::Ghost,
                            )
                            .inert(self.traffic_debug.compose_sending)
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.act(
                                        Action::Traffic(
                                            "composeHeaderDelete".into(),
                                            json!({"index": index}),
                                        ),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        ),
                );
            }
            headers = headers.child(
                self.btn_small(
                    "traffic-compose-header-add",
                    label("connections.traffic.compose.addHeader"),
                    None,
                    Tone::Plain,
                )
                .inert(self.traffic_debug.compose_sending)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Traffic("composeHeaderAdd".into(), Value::Null),
                        window,
                        cx,
                    );
                })),
            );
            block = block.child(headers);
            block = block.child(div().flex().flex_col().gap(px(3.)).child(self.debug_field(
                "connections.traffic.compose.body",
                COMPOSE_BODY,
                "connections.traffic.compose.bodyPlaceholder",
                !self.traffic_debug.compose_sending,
                window,
                cx,
            )));
            block = block.child(
                div()
                    .font_family(mono)
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("connections.traffic.compose.bodyNote")),
            );
        }
        if let Some(error) = &self.traffic_debug.compose_error {
            block = block.child(
                div()
                    .text_color(p.danger)
                    .child(label(super::error_key(error))),
            );
        }
        block = block.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.compose.scope")),
        );
        block.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{compose_curl_request, compose_request_json};
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn compose_request_keeps_header_order_and_source_relation() {
        let value = compose_request_json(
            "POST",
            "http://example.test/a",
            vec![
                ("X-B".into(), "1".into()),
                ("x-a".into(), "2".into()),
                ("x-a".into(), "3".into()),
            ],
            "body text",
            Some(4),
            "replay",
        );
        assert_eq!(value["method"], "POST");
        assert_eq!(value["url"], "http://example.test/a");
        assert_eq!(value["headers"][0], json!(["X-B", "1"]));
        assert_eq!(value["headers"][1], json!(["x-a", "2"]));
        assert_eq!(value["headers"][2], json!(["x-a", "3"]));
        assert_eq!(value["body"], "body text");
        assert_eq!(value["sourceId"], 4);
        assert_eq!(value["kind"], "replay");
        let blank = compose_request_json("", "", vec![], "", None, "compose");
        assert!(blank["sourceId"].is_null());
        assert_eq!(blank["kind"], "compose");
    }

    #[::core::prelude::v1::test]
    fn compose_curl_quotes_and_skips_transport_headers() {
        let headers = vec![
            ("Host".into(), "example.test".into()),
            ("Content-Length".into(), "4".into()),
            ("Accept-Encoding".into(), "gzip".into()),
            ("X-Test".into(), "a b".into()),
            ("x-test".into(), "two".into()),
        ];
        let command =
            compose_curl_request("POST", "http://example.test/a?b=1", &headers, "it's ok");
        assert!(command.contains("curl.exe"));
        assert!(command.contains("'http://example.test/a?b=1'"));
        assert!(command.contains("-X 'POST'") || command.contains("-X POST"));
        assert!(command.contains("'X-Test: a b'"));
        assert!(command.contains("'x-test: two'"));
        assert!(command.contains("--data-raw"));
        assert!(!command.contains("Host:"));
        assert!(!command.contains("Content-Length:"));
        assert!(!command.contains("Accept-Encoding:"));
        let get = compose_curl_request("GET", "http://example.test/", &[], "");
        assert!(!get.contains("-X"));
        assert!(!get.contains("--data-raw"));
        assert_eq!(compose_curl_request("GET", "   ", &[], ""), "");
    }
}
