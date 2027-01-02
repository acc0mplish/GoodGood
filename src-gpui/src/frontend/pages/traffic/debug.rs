//! API debugging controls for captured traffic: breakpoints, rewrite rules and
//! request composition. Each feature lives in its own section of this module so
//! the traffic page itself only mounts the debug bar and active panel.
use super::*;
use crate::frontend::widgets::{ButtonExt, Tone};
use gpui_kit::component::input::InputState;

const BREAKPOINT_FORM_PREFIX: &str = "trafficBp.";
const PENDING_HEADER_PREFIX: &str = "trafficPendingHeader.";
const PATH_MATCHES: [&str; 4] = ["prefix", "exact", "wildcard", "regex"];

/// Interface state for the API debugging sections.
#[derive(Default)]
pub(in crate::frontend) struct TrafficDebugUi {
    /// Active section: empty, `breakpoints`, `rewrites` or `compose`.
    pub(in crate::frontend) view: String,
    /// Pending breakpoints as last read from the traffic snapshot.
    pub(in crate::frontend) pending: Vec<Value>,
    /// Draft breakpoint rules shown in the editor.
    pub(in crate::frontend) bp_draft: Vec<Value>,
    pub(in crate::frontend) bp_errors: Vec<Value>,
    pub(in crate::frontend) bp_error: Option<String>,
    /// The pending breakpoint whose editor is open.
    pub(in crate::frontend) selected: Option<u64>,
    pub(in crate::frontend) detail: Option<Value>,
    pub(in crate::frontend) detail_pending: bool,
    pub(in crate::frontend) resolving: bool,
    pub(in crate::frontend) pending_headers: Vec<(String, String)>,
    pub(in crate::frontend) status_error: Option<String>,
    /// Draft rewrite groups shown in the editor.
    pub(in crate::frontend) rewrite_draft: Vec<Value>,
    pub(in crate::frontend) rewrite_errors: Vec<Value>,
    pub(in crate::frontend) rewrite_error: Option<String>,
    /// Request compose / edit-and-replay state.
    pub(in crate::frontend) compose_source_id: Option<u64>,
    pub(in crate::frontend) compose_kind: String,
    pub(in crate::frontend) compose_headers: Vec<(String, String)>,
    pub(in crate::frontend) compose_error: Option<String>,
    pub(in crate::frontend) compose_sending: bool,
    pub(in crate::frontend) compose_loading: bool,
}

fn value_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn error_code(error: &Value) -> String {
    error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))
        .unwrap_or("failed")
        .to_owned()
}

fn normalize_breakpoint_rule(value: &Value, index: usize) -> Value {
    let matcher = value.get("match").cloned().unwrap_or(Value::Null);
    json!({
        "id": value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("bp{}", index + 1)),
        "name": value_text(value, "name"),
        "enabled": value.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        "phase": match value_text(value, "phase").as_str() {
            "response" => "response",
            _ => "request",
        },
        "match": {
            "host": value_text(&matcher, "host"),
            "hostMatch": match value_text(&matcher, "hostMatch").as_str() {
                "wildcard" => "wildcard",
                _ => "exact",
            },
            "method": value_text(&matcher, "method"),
            "path": value_text(&matcher, "path"),
            "pathMatch": match value_text(&matcher, "pathMatch").as_str() {
                "exact" => "exact",
                "wildcard" => "wildcard",
                "regex" => "regex",
                _ => "prefix",
            },
            "headers": matcher
                .get("headers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        },
        "abortStatus": value
            .get("abortStatus")
            .and_then(Value::as_u64)
            .unwrap_or(502),
        "abortBody": value_text(value, "abortBody"),
    })
}

fn next_breakpoint_id(draft: &[Value]) -> String {
    let mut next = draft.len() + 1;
    loop {
        let candidate = format!("bp{next}");
        if !draft.iter().any(|rule| value_text(rule, "id") == candidate) {
            return candidate;
        }
        next += 1;
    }
}

fn default_breakpoint_rule(id: String) -> Value {
    json!({
        "id": id,
        "name": "",
        "enabled": true,
        "phase": "request",
        "match": {
            "host": "",
            "hostMatch": "exact",
            "method": "",
            "path": "",
            "pathMatch": "prefix",
            "headers": [],
        },
        "abortStatus": 502,
        "abortBody": "",
    })
}

fn debug_badge_el(text: String, color: Hsla) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(4.))
        .h(px(16.))
        .rounded(px(3.))
        .border_1()
        .border_color(color.opacity(0.55))
        .text_size(theme::font(9.))
        .text_color(color)
        .flex()
        .items_center()
        .child(text)
        .into_any_element()
}

fn clip_ui(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Small list/detail marker for flows that passed a breakpoint or rewrite.
pub(in crate::frontend) fn traffic_debug_badge(row: &Value, p: &Palette) -> Option<AnyElement> {
    let mut badges = div().flex().items_center().gap(px(3.));
    let mut any = false;
    if let Some(trace) = row.get("breakpoint").filter(|value| value.is_object()) {
        let outcome = value_text(trace, "outcome");
        let color = match outcome.as_str() {
            "aborted" => p.danger,
            "edited" => p.accent,
            "timedOut" | "proxyStopped" => p.io,
            _ => p.muted,
        };
        badges = badges.child(debug_badge_el("BP".into(), color));
        any = true;
    }
    if let Some(trace) = row.get("rewrite").filter(|value| value.is_object()) {
        let applied = trace["appliedRules"]
            .as_array()
            .is_some_and(|rules| !rules.is_empty());
        if applied {
            let modified = trace["changes"]
                .as_array()
                .is_some_and(|changes| !changes.is_empty());
            let delay = trace["delayedMs"].as_u64().unwrap_or(0);
            let color = if modified {
                p.accent
            } else if delay > 0 {
                p.io
            } else {
                p.muted
            };
            let mut text = if modified {
                label("connections.traffic.rewrite.modifiedBadge")
            } else {
                label("connections.traffic.rewrite.badge")
            };
            if delay > 0 {
                text.push_str(&format!(" +{delay}ms"));
            }
            badges = badges.child(debug_badge_el(text, color));
            any = true;
        }
    }
    if let Some(origin) = row.get("origin").filter(|value| value.is_object()) {
        let (text, color) = if value_text(origin, "kind") == "replay" {
            (label("connections.traffic.compose.rowReplay"), p.io)
        } else {
            (label("connections.traffic.compose.rowCompose"), p.muted)
        };
        badges = badges.child(debug_badge_el(text, color));
        any = true;
    }
    any.then(|| badges.into_any_element())
}

impl Desktop {
    pub(super) fn set_form(
        &mut self,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.forms.get(key).cloned() {
            existing.update(cx, |state, cx| {
                if state.value() != value {
                    state.set_value(value, window, cx);
                }
            });
        } else {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(value, window, cx);
                state
            });
            self.forms.insert(key.to_owned(), input);
        }
    }

    pub(super) fn form_text(&self, key: &str, cx: &App) -> String {
        self.forms
            .get(key)
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    pub(super) fn clear_form_prefix(&mut self, prefix: &str) {
        self.forms.retain(|key, _| !key.starts_with(prefix));
    }

    fn seed_breakpoint_forms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form_prefix(BREAKPOINT_FORM_PREFIX);
        let draft = self.traffic_debug.bp_draft.clone();
        for (index, rule) in draft.iter().enumerate() {
            let matcher = rule.get("match").cloned().unwrap_or(Value::Null);
            let values = [
                ("name", value_text(rule, "name")),
                ("host", value_text(&matcher, "host")),
                ("method", value_text(&matcher, "method")),
                ("path", value_text(&matcher, "path")),
                ("abortStatus", rule["abortStatus"].to_string()),
                ("abortBody", value_text(rule, "abortBody")),
            ];
            for (field, value) in values {
                let key = format!("{BREAKPOINT_FORM_PREFIX}{index}.{field}");
                self.set_form(&key, &value, window, cx);
            }
        }
    }

    fn load_breakpoint_draft(&mut self) {
        let rules = self
            .data
            .get("settings")
            .and_then(|settings| settings.get("trafficBreakpoints"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.traffic_debug.bp_draft = rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.is_object())
            .map(|(index, rule)| normalize_breakpoint_rule(rule, index))
            .collect();
        self.traffic_debug.bp_errors.clear();
        self.traffic_debug.bp_error = None;
    }

    fn breakpoint_rules_from_forms(&self, cx: &App) -> Value {
        let draft = self.traffic_debug.bp_draft.clone();
        let rules: Vec<Value> = draft
            .iter()
            .enumerate()
            .map(|(index, rule)| {
                let key = |field: &str| format!("{BREAKPOINT_FORM_PREFIX}{index}.{field}");
                let matcher = rule.get("match").cloned().unwrap_or(Value::Null);
                let abort_status = match self
                    .form_text(&key("abortStatus"), cx)
                    .trim()
                    .parse::<u64>()
                {
                    Ok(status) => json!(status),
                    Err(_) => json!(self.form_text(&key("abortStatus"), cx).trim()),
                };
                json!({
                    "id": value_text(rule, "id"),
                    "name": self.form_text(&key("name"), cx),
                    "enabled": rule["enabled"].as_bool().unwrap_or(true),
                    "phase": rule["phase"].as_str().unwrap_or("request"),
                    "match": {
                        "host": self.form_text(&key("host"), cx),
                        "hostMatch": matcher["hostMatch"].as_str().unwrap_or("exact"),
                        "method": self.form_text(&key("method"), cx),
                        "path": self.form_text(&key("path"), cx),
                        "pathMatch": matcher["pathMatch"].as_str().unwrap_or("prefix"),
                        "headers": matcher["headers"].as_array().cloned().unwrap_or_default(),
                    },
                    "abortStatus": abort_status,
                    "abortBody": self.form_text(&key("abortBody"), cx),
                })
            })
            .collect();
        Value::Array(rules)
    }

    fn seed_pending_forms(&mut self, detail: &Value, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form_prefix(PENDING_HEADER_PREFIX);
        let headers = detail
            .get("headers")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        let pair = row.as_array()?;
                        Some((
                            pair.first()?.as_str()?.to_owned(),
                            pair.get(1)?.as_str()?.to_owned(),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.traffic_debug.pending_headers = headers.clone();
        for (index, (name, value)) in headers.iter().enumerate() {
            self.set_form(
                &format!("{PENDING_HEADER_PREFIX}{index}.name"),
                name,
                window,
                cx,
            );
            self.set_form(
                &format!("{PENDING_HEADER_PREFIX}{index}.value"),
                value,
                window,
                cx,
            );
        }
        let body = detail["bodyText"].as_str().unwrap_or("");
        let editable = detail["pending"]["editable"].as_bool().unwrap_or(false);
        self.set_form("trafficPendingBody", body, window, cx);
        self.set_form(
            "trafficPendingEditable",
            if editable { "1" } else { "0" },
            window,
            cx,
        );
        if detail["pending"]["phase"].as_str() == Some("response") {
            let status = detail["status"]
                .as_u64()
                .map(|status| status.to_string())
                .unwrap_or_default();
            self.set_form("trafficPendingStatus", &status, window, cx);
        }
        let abort_status = detail["pending"]["abortStatus"]
            .as_u64()
            .unwrap_or(502)
            .to_string();
        let abort_body = detail["pending"]["abortBody"].as_str().unwrap_or("");
        self.set_form("trafficPendingAbortStatus", &abort_status, window, cx);
        self.set_form("trafficPendingAbortBody", abort_body, window, cx);
        self.traffic_debug.status_error = None;
    }

    fn select_pending_breakpoint(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.traffic_debug.selected == Some(id) && self.traffic_debug.detail.is_some() {
            return;
        }
        self.traffic_debug.selected = Some(id);
        self.traffic_debug.detail = None;
        self.traffic_debug.detail_pending = true;
        self.traffic_debug.status_error = None;
        self.request(
            "traffic_breakpoint_detail",
            json!({"id": id}),
            None,
            window,
            cx,
        );
    }

    /// Updates pending breakpoint state from a traffic snapshot and opens the
    /// first pending flow when nothing is selected. Called by `traffic_arrived`.
    pub(in crate::frontend) fn traffic_debug_arrived(
        &mut self,
        snapshot: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = snapshot
            .get("pending")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.traffic_debug.pending = pending.clone();
        if let Some(selected) = self.traffic_debug.selected
            && !pending
                .iter()
                .any(|entry| entry["id"].as_u64() == Some(selected))
        {
            self.traffic_debug.selected = None;
            self.traffic_debug.detail = None;
            self.traffic_debug.detail_pending = false;
            self.traffic_debug.resolving = false;
        }
        if self.traffic_debug.selected.is_none()
            && let Some(id) = pending.first().and_then(|entry| entry["id"].as_u64())
        {
            self.select_pending_breakpoint(id, window, cx);
        }
    }

    /// Handles results of the API debugging commands. Returns true when the
    /// command belonged to this module and was consumed.
    pub(in crate::frontend) fn traffic_debug_complete(
        &mut self,
        command: &str,
        args: &Value,
        result: &Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if command == "traffic_breakpoint_detail" {
            let id = args["id"].as_u64();
            if id == self.traffic_debug.selected {
                self.traffic_debug.detail_pending = false;
                match result {
                    Ok(value) if value.is_object() => {
                        self.traffic_debug.status_error = None;
                        let detail = value.clone();
                        self.seed_pending_forms(&detail, window, cx);
                        self.traffic_debug.detail = Some(detail);
                    }
                    Ok(_) => {
                        self.traffic_debug.detail = None;
                    }
                    Err(error) => {
                        self.traffic_debug.detail = None;
                        self.traffic_debug.status_error = Some(error_code(error));
                    }
                }
            }
            cx.notify();
            return true;
        }
        if command == "resolve_traffic_breakpoint" {
            self.traffic_debug.resolving = false;
            match result {
                Ok(_) => {
                    self.traffic_debug.selected = None;
                    self.traffic_debug.detail = None;
                    self.traffic_debug.detail_pending = false;
                    self.traffic_debug.status_error = None;
                    if self.page == "network" && self.network_view == "traffic" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    self.traffic_debug.status_error = Some(error_code(error));
                }
            }
            cx.notify();
            return true;
        }
        if command == "set_traffic_breakpoints" {
            match result {
                Ok(value) => {
                    let errors = value.as_array().cloned().unwrap_or_default();
                    if errors.is_empty() {
                        self.traffic_debug.bp_errors.clear();
                        self.traffic_debug.bp_error = None;
                        if let Some(settings) =
                            self.data.get_mut("settings").and_then(Value::as_object_mut)
                            && let Some(rules) = args.get("rules")
                        {
                            settings.insert("trafficBreakpoints".into(), rules.clone());
                        }
                        self.notify_toast(
                            widgets::ToastKind::Success,
                            label("connections.traffic.breakpoint.saved"),
                        );
                    } else {
                        self.traffic_debug.bp_errors = errors;
                    }
                }
                Err(error) => {
                    self.traffic_debug.bp_error = Some(error_code(error));
                }
            }
            cx.notify();
            return true;
        }
        if self.traffic_rewrite_complete(command, args, result, window, cx) {
            return true;
        }
        self.traffic_compose_complete(command, args, result, window, cx)
    }

    /// Handles actions for the API debugging sections. Returns true when the
    /// action belonged to this module.
    pub(in crate::frontend) fn traffic_debug_act(
        &mut self,
        key: &str,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "debugBreakpoints" => {
                if self.traffic_debug.view == "breakpoints" {
                    self.traffic_debug.view.clear();
                } else {
                    self.traffic_debug.view = "breakpoints".into();
                    self.load_breakpoint_draft();
                    self.seed_breakpoint_forms(window, cx);
                }
            }
            "debugClose" => {
                self.traffic_debug.view.clear();
            }
            "bpReload" => {
                self.load_breakpoint_draft();
                self.seed_breakpoint_forms(window, cx);
            }
            "bpAdd" => {
                let id = next_breakpoint_id(&self.traffic_debug.bp_draft);
                self.traffic_debug
                    .bp_draft
                    .push(default_breakpoint_rule(id));
                self.seed_breakpoint_forms(window, cx);
            }
            "bpDelete" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                if index < self.traffic_debug.bp_draft.len() {
                    self.traffic_debug.bp_draft.remove(index);
                    self.seed_breakpoint_forms(window, cx);
                }
            }
            "bpToggle" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                if let Some(rule) = self.traffic_debug.bp_draft.get_mut(index) {
                    let enabled = !rule["enabled"].as_bool().unwrap_or(true);
                    rule["enabled"] = json!(enabled);
                }
            }
            "bpPhase" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                let phase = value["phase"].as_str().unwrap_or("request");
                if let Some(rule) = self.traffic_debug.bp_draft.get_mut(index) {
                    rule["phase"] = json!(if phase == "response" {
                        "response"
                    } else {
                        "request"
                    });
                }
            }
            "bpHostMatch" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                let next = value["value"].as_str().unwrap_or("exact");
                if let Some(rule) = self.traffic_debug.bp_draft.get_mut(index) {
                    rule["match"]["hostMatch"] = json!(if next == "wildcard" {
                        "wildcard"
                    } else {
                        "exact"
                    });
                }
            }
            "bpPathMatch" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                let next = value["value"].as_str().unwrap_or("prefix");
                if let Some(rule) = self.traffic_debug.bp_draft.get_mut(index) {
                    rule["match"]["pathMatch"] = json!(next);
                }
            }
            "bpSave" => {
                let rules = self.breakpoint_rules_from_forms(cx);
                self.traffic_debug.bp_error = None;
                self.traffic_debug.bp_errors.clear();
                self.request(
                    "set_traffic_breakpoints",
                    json!({"rules": rules}),
                    None,
                    window,
                    cx,
                );
            }
            "bpSelect" => {
                if let Some(id) = value["id"].as_u64().or_else(|| value.as_u64()) {
                    self.select_pending_breakpoint(id, window, cx);
                }
            }
            "bpHeaderAdd" => {
                let index = self.traffic_debug.pending_headers.len();
                self.traffic_debug
                    .pending_headers
                    .push((String::new(), String::new()));
                self.set_form(
                    &format!("{PENDING_HEADER_PREFIX}{index}.name"),
                    "",
                    window,
                    cx,
                );
                self.set_form(
                    &format!("{PENDING_HEADER_PREFIX}{index}.value"),
                    "",
                    window,
                    cx,
                );
            }
            "bpHeaderDelete" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                if index < self.traffic_debug.pending_headers.len() {
                    self.traffic_debug.pending_headers.remove(index);
                    self.seed_pending_headers_only(window, cx);
                }
            }
            "bpResolve" => {
                let Some(selected) = self.traffic_debug.selected else {
                    return true;
                };
                if self.traffic_debug.resolving {
                    return true;
                }
                let action = value.as_str().unwrap_or("continue");
                let Some(detail) = self.traffic_debug.detail.clone() else {
                    return true;
                };
                let phase = detail["pending"]["phase"].as_str().unwrap_or("request");
                let mut resolve = json!({"action": action});
                if action == "continue" {
                    let headers: Vec<Value> = self
                        .traffic_debug
                        .pending_headers
                        .iter()
                        .enumerate()
                        .filter_map(|(index, _)| {
                            let name = self
                                .form_text(&format!("{PENDING_HEADER_PREFIX}{index}.name"), cx)
                                .trim()
                                .to_owned();
                            let value = self
                                .form_text(&format!("{PENDING_HEADER_PREFIX}{index}.value"), cx)
                                .trim()
                                .to_owned();
                            (!name.is_empty()).then(|| json!([name, value]))
                        })
                        .collect();
                    resolve["headers"] = json!(headers);
                    if detail["pending"]["editable"].as_bool() == Some(true)
                        && detail["pending"]["binary"].as_bool() != Some(true)
                    {
                        resolve["body"] = json!(self.form_text("trafficPendingBody", cx));
                    }
                    if phase == "response" {
                        let status = self.form_text("trafficPendingStatus", cx);
                        let status = status.trim();
                        if !status.is_empty() {
                            match status.parse::<u16>() {
                                Ok(code) => resolve["status"] = json!(code),
                                Err(_) => {
                                    self.traffic_debug.status_error = Some("invalidStatus".into());
                                    cx.notify();
                                    return true;
                                }
                            }
                        }
                    }
                } else if action == "abort" {
                    let status = self.form_text("trafficPendingAbortStatus", cx);
                    let status = status.trim();
                    if !status.is_empty() {
                        match status.parse::<u16>() {
                            Ok(code) => resolve["abortStatus"] = json!(code),
                            Err(_) => {
                                self.traffic_debug.status_error = Some("invalidStatus".into());
                                cx.notify();
                                return true;
                            }
                        }
                    }
                    resolve["abortBody"] = json!(self.form_text("trafficPendingAbortBody", cx));
                }
                self.traffic_debug.resolving = true;
                self.traffic_debug.status_error = None;
                self.request(
                    "resolve_traffic_breakpoint",
                    json!({"id": selected, "resolve": resolve}),
                    None,
                    window,
                    cx,
                );
            }
            _ => {
                if self.traffic_rewrite_act(key, value, window, cx) {
                    return true;
                }
                return self.traffic_compose_act(key, value, window, cx);
            }
        }
        cx.notify();
        true
    }

    fn seed_pending_headers_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form_prefix(PENDING_HEADER_PREFIX);
        let headers = self.traffic_debug.pending_headers.clone();
        for (index, (name, value)) in headers.iter().enumerate() {
            self.set_form(
                &format!("{PENDING_HEADER_PREFIX}{index}.name"),
                name,
                window,
                cx,
            );
            self.set_form(
                &format!("{PENDING_HEADER_PREFIX}{index}.value"),
                value,
                window,
                cx,
            );
        }
    }

    pub(super) fn form_input(
        &self,
        key: &str,
        placeholder: &'static str,
        enabled: bool,
        window: &Window,
        cx: &App,
    ) -> Div {
        match self.forms.get(key) {
            Some(input) => self.text_field(
                input,
                widgets::input(input),
                widgets::Field::Boxed,
                label(placeholder).into(),
                enabled,
                window,
                cx,
            ),
            None => div(),
        }
    }

    pub(super) fn debug_field(
        &self,
        label_key: &'static str,
        key: &str,
        placeholder: &'static str,
        enabled: bool,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let p = self.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w(px(120.))
            .child(
                div()
                    .text_size(theme::font(10.))
                    .text_color(p.faint)
                    .child(label(label_key)),
            )
            .child(self.form_input(key, placeholder, enabled, window, cx))
            .into_any_element()
    }

    pub(super) fn debug_chip(
        &self,
        id: String,
        text: String,
        active: bool,
        action: (&'static str, Value),
        tone: Option<Tone>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mut button = self
            .btn_small(
                id,
                text,
                None,
                tone.unwrap_or(if active { Tone::Accent } else { Tone::Plain }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(
                    Action::Traffic(action.0.into(), action.1.clone()),
                    window,
                    cx,
                );
            }));
        if active {
            button = button
                .bg(p.accent.opacity(0.16))
                .border_color(p.accent.opacity(0.6))
                .text_color(p.accent);
        }
        button.into_any_element()
    }

    /// The strip of API debugging sections shown above the traffic panel.
    pub(in crate::frontend) fn traffic_debug_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let pending = self.traffic_debug.pending.len();
        let active = self.traffic_debug.view == "breakpoints";
        let rewrite_active = self.traffic_debug.view == "rewrites";
        let compose_active = self.traffic_debug.view == "compose";
        let mut row = div()
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .px_3()
            .py(px(5.))
            .border_b_1()
            .border_color(p.stroke)
            .child(self.debug_chip(
                "traffic-debug-breakpoints".into(),
                label("connections.traffic.breakpoint.open"),
                active,
                ("debugBreakpoints", Value::Null),
                None,
                cx,
            ))
            .child(self.debug_chip(
                "traffic-debug-rewrites".into(),
                label("connections.traffic.rewrite.open"),
                rewrite_active,
                ("debugRewrites", Value::Null),
                None,
                cx,
            ))
            .child(self.debug_chip(
                "traffic-debug-compose".into(),
                label("connections.traffic.compose.open"),
                compose_active,
                ("debugCompose", Value::Null),
                None,
                cx,
            ));
        if pending > 0 {
            row = row.child(
                div()
                    .px(px(6.))
                    .h(px(20.))
                    .rounded(px(10.))
                    .bg(p.io.opacity(0.18))
                    .text_size(theme::font(11.))
                    .text_color(p.io)
                    .flex()
                    .items_center()
                    .child(tr!(
                        "connections.traffic.breakpoint.pendingCount",
                        count = pending
                    )),
            );
        }
        if active || rewrite_active || compose_active {
            row = row.child(self.debug_chip(
                "traffic-debug-close".into(),
                label("connections.traffic.breakpoint.close"),
                false,
                ("debugClose", Value::Null),
                Some(Tone::Ghost),
                cx,
            ));
        }
        row.into_any_element()
    }

    /// The active API debugging panel, or the pending breakpoints while one is
    /// waiting even when the breakpoint section is closed.
    pub(in crate::frontend) fn traffic_debug_view(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let breakpoints_open = self.traffic_debug.view == "breakpoints";
        let rewrites_open = self.traffic_debug.view == "rewrites";
        let compose_open = self.traffic_debug.view == "compose";
        if !breakpoints_open
            && !rewrites_open
            && !compose_open
            && self.traffic_debug.pending.is_empty()
        {
            return None;
        }
        let mut panel = div()
            .id("traffic-debug-panel")
            .flex_shrink_0()
            .max_h(px(420.))
            .overflow_y_scrollbar()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(10.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.stroke)
            .bg(p.control_face)
            .text_size(theme::font(12.));
        if breakpoints_open {
            panel = panel.child(self.breakpoint_rules_panel(window, cx));
        }
        if rewrites_open {
            panel = panel.child(self.traffic_rewrite_panel(window, cx));
        }
        if compose_open {
            panel = panel.child(self.traffic_compose_panel(window, cx));
        }
        if !self.traffic_debug.pending.is_empty() || breakpoints_open {
            panel = panel.child(self.breakpoint_pending_panel(window, cx));
        }
        Some(panel.into_any_element())
    }

    fn breakpoint_rules_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
                        .child(label("connections.traffic.breakpoint.title")),
                )
                .child(
                    self.btn_small(
                        "traffic-bp-save",
                        label("connections.traffic.breakpoint.save"),
                        None,
                        Tone::Accent,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Traffic("bpSave".into(), Value::Null), window, cx);
                    })),
                )
                .child(
                    self.btn_small(
                        "traffic-bp-reload",
                        label("connections.traffic.breakpoint.reload"),
                        None,
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Traffic("bpReload".into(), Value::Null), window, cx);
                    })),
                )
                .child(
                    self.btn_small(
                        "traffic-bp-add",
                        label("connections.traffic.breakpoint.addRule"),
                        None,
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Traffic("bpAdd".into(), Value::Null), window, cx);
                    })),
                ),
        );
        if let Some(error) = &self.traffic_debug.bp_error {
            block = block.child(div().text_color(p.danger).child(label(error_key(error))));
        }
        if !self.traffic_debug.bp_errors.is_empty() {
            let mut errors = div().flex().flex_col().gap(px(2.)).text_color(p.danger);
            errors = errors.child(tr!(
                "connections.traffic.breakpoint.ruleErrors",
                count = self.traffic_debug.bp_errors.len()
            ));
            for error in &self.traffic_debug.bp_errors {
                let index = error["index"].as_u64().unwrap_or(0) + 1;
                let reason = value_text(error, "reason");
                let reason = label(&format!(
                    "connections.traffic.breakpoint.ruleError.{reason}"
                ));
                errors = errors.child(tr!(
                    "connections.traffic.breakpoint.ruleErrorItem",
                    index = index,
                    reason = reason
                ));
            }
            block = block.child(errors);
        }
        if self.traffic_debug.bp_draft.is_empty() {
            block = block.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.breakpoint.empty")),
            );
        }
        for (index, rule) in self.traffic_debug.bp_draft.iter().enumerate() {
            let enabled = rule["enabled"].as_bool().unwrap_or(true);
            let phase = rule["phase"].as_str().unwrap_or("request");
            let matcher = rule.get("match").cloned().unwrap_or(Value::Null);
            let host_match = matcher["hostMatch"].as_str().unwrap_or("exact");
            let path_match = matcher["pathMatch"].as_str().unwrap_or("prefix");
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .p(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.))
                        .child(self.debug_chip(
                            format!("traffic-bp-toggle-{index}"),
                            label(if enabled {
                                "connections.traffic.breakpoint.enabled"
                            } else {
                                "connections.traffic.breakpoint.disabled"
                            }),
                            enabled,
                            ("bpToggle", json!({"index": index})),
                            None,
                            cx,
                        ))
                        .child(self.debug_chip(
                            format!("traffic-bp-phase-request-{index}"),
                            label("connections.traffic.breakpoint.phaseRequest"),
                            phase == "request",
                            ("bpPhase", json!({"index": index, "phase": "request"})),
                            None,
                            cx,
                        ))
                        .child(self.debug_chip(
                            format!("traffic-bp-phase-response-{index}"),
                            label("connections.traffic.breakpoint.phaseResponse"),
                            phase == "response",
                            ("bpPhase", json!({"index": index, "phase": "response"})),
                            None,
                            cx,
                        ))
                        .child(
                            div().ml_auto().child(self.btn_small(
                                format!("traffic-bp-delete-{index}"),
                                label("connections.traffic.breakpoint.deleteRule"),
                                None,
                                Tone::Ghost,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.act(
                                    Action::Traffic(
                                        "bpDelete".into(),
                                        json!({"index": index}),
                                    ),
                                    window,
                                    cx,
                                );
                            }))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap(px(6.))
                        .child(self.debug_field(
                            "connections.traffic.breakpoint.name",
                            &format!("{BREAKPOINT_FORM_PREFIX}{index}.name"),
                            "connections.traffic.breakpoint.namePlaceholder",
                            true,
                            window,
                            cx,
                        ))
                        .child(self.debug_field(
                            "connections.traffic.breakpoint.host",
                            &format!("{BREAKPOINT_FORM_PREFIX}{index}.host"),
                            "connections.traffic.breakpoint.hostPlaceholder",
                            true,
                            window,
                            cx,
                        ))
                        .child(self.debug_chip(
                            format!("traffic-bp-hostmatch-{index}"),
                            label(if host_match == "wildcard" {
                                "connections.traffic.breakpoint.hostWildcard"
                            } else {
                                "connections.traffic.breakpoint.hostExact"
                            }),
                            host_match == "wildcard",
                            (
                                "bpHostMatch",
                                json!({
                                    "index": index,
                                    "value": if host_match == "wildcard" { "exact" } else { "wildcard" }
                                }),
                            ),
                            None,
                            cx,
                        ))
                        .child(self.debug_field(
                            "connections.traffic.breakpoint.method",
                            &format!("{BREAKPOINT_FORM_PREFIX}{index}.method"),
                            "connections.traffic.breakpoint.methodPlaceholder",
                            true,
                            window,
                            cx,
                        ))
                        .child(self.debug_field(
                            "connections.traffic.breakpoint.path",
                            &format!("{BREAKPOINT_FORM_PREFIX}{index}.path"),
                            "connections.traffic.breakpoint.pathPlaceholder",
                            true,
                            window,
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .children(PATH_MATCHES.iter().map(|candidate| {
                                    self.debug_chip(
                                        format!("traffic-bp-pathmatch-{index}-{candidate}"),
                                        label(&format!(
                                            "connections.traffic.breakpoint.pathMatch.{candidate}"
                                        )),
                                        path_match == *candidate,
                                        (
                                            "bpPathMatch",
                                            json!({"index": index, "value": candidate}),
                                        ),
                                        None,
                                        cx,
                                    )
                                })),
                        )
                        .child(self.debug_field(
                            "connections.traffic.breakpoint.abortStatusLabel",
                            &format!("{BREAKPOINT_FORM_PREFIX}{index}.abortStatus"),
                            "connections.traffic.breakpoint.abortStatusLabel",
                            true,
                            window,
                            cx,
                        ))
                        .child(self.debug_field(
                            "connections.traffic.breakpoint.abortBodyLabel",
                            &format!("{BREAKPOINT_FORM_PREFIX}{index}.abortBody"),
                            "connections.traffic.breakpoint.abortBodyLabel",
                            true,
                            window,
                            cx,
                        )),
                );
            if !value_text(rule, "id").is_empty() {
                card = card.child(
                    div()
                        .font_family(mono.clone())
                        .text_size(theme::font(10.))
                        .text_color(p.faint)
                        .child(value_text(rule, "id")),
                );
            }
            block = block.child(card);
        }
        block = block.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.breakpoint.scope")),
        );
        block.into_any_element()
    }

    fn breakpoint_pending_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let mut block = div().flex().flex_col().gap(px(6.));
        block = block.child(
            div().flex().flex_wrap().items_center().gap(px(6.)).child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.ink)
                    .child(tr!(
                        "connections.traffic.breakpoint.pendingTitle",
                        count = self.traffic_debug.pending.len()
                    )),
            ),
        );
        if self.traffic_debug.pending.is_empty() {
            block = block.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.breakpoint.pendingNone")),
            );
            return block.into_any_element();
        }
        let mut list = div().flex().flex_col().gap(px(2.));
        for entry in &self.traffic_debug.pending {
            let id = entry["id"].as_u64().unwrap_or(0);
            let selected = self.traffic_debug.selected == Some(id);
            let phase = value_text(entry, "phase");
            let method = value_text(entry, "method");
            let url = value_text(entry, "url");
            let remaining = entry["remainingMs"].as_u64().unwrap_or(0);
            let seconds = remaining.div_ceil(1000);
            let rule_name = value_text(entry, "ruleName");
            let click_view = cx.entity().downgrade();
            list = list.child(
                div()
                    .id(format!("traffic-pending-{id}"))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if selected {
                        p.accent.opacity(0.6)
                    } else {
                        p.stroke
                    })
                    .when(selected, |row| row.bg(p.accent.opacity(0.10)))
                    .hover(move |style| style.bg(p.hover))
                    .on_click(move |_, window, cx| {
                        if let Some(view) = click_view.upgrade() {
                            view.update(cx, |this, cx| {
                                this.act(
                                    Action::Traffic("bpSelect".into(), json!({"id": id})),
                                    window,
                                    cx,
                                );
                            });
                        }
                    })
                    .child(
                        div()
                            .px(px(4.))
                            .rounded(px(3.))
                            .bg(p.control_face)
                            .font_family(mono.clone())
                            .text_color(p.io)
                            .child(label(if phase == "response" {
                                "connections.traffic.breakpoint.phaseResponse"
                            } else {
                                "connections.traffic.breakpoint.phaseRequest"
                            })),
                    )
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(method),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.muted)
                            .child(url),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.faint)
                            .child(rule_name),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(if seconds <= 10 { p.danger } else { p.io })
                            .child(tr!(
                                "connections.traffic.breakpoint.remaining",
                                seconds = seconds
                            )),
                    ),
            );
        }
        block = block.child(list);
        let Some(_selected) = self.traffic_debug.selected else {
            return block.into_any_element();
        };
        if self.traffic_debug.detail_pending && self.traffic_debug.detail.is_none() {
            block = block.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.breakpoint.loading")),
            );
            return block.into_any_element();
        }
        let Some(detail) = self.traffic_debug.detail.as_ref() else {
            return block.into_any_element();
        };
        let pending = &detail["pending"];
        let phase = pending["phase"].as_str().unwrap_or("request");
        let binary = pending["binary"].as_bool().unwrap_or(false);
        let editable = pending["editable"].as_bool().unwrap_or(false);
        let truncated = detail["truncated"].as_bool().unwrap_or(false);
        let decode_error = detail["decodeError"].as_bool().unwrap_or(false);
        let encoding = pending["encoding"].as_str().unwrap_or("");
        let abort_status = pending["abortStatus"].as_u64().unwrap_or(502);
        let abort_body = pending["abortBody"].as_str().unwrap_or("");
        let mut editor = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(4.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer);
        editor = editor.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .font_family(mono.clone())
                .text_size(theme::font(11.))
                .child(div().text_color(p.ink).child(format!(
                    "{} {}",
                    value_text(pending, "method"),
                    value_text(pending, "url")
                )))
                .when(phase == "response", |row| {
                    row.child(div().text_color(p.io).child(format!(
                        "{} {}",
                        detail["status"].as_u64().unwrap_or(0),
                        value_text(detail, "reason")
                    )))
                }),
        );
        editor = editor.child(
            div()
                .font_weight(theme::LABEL_WEIGHT)
                .text_color(p.muted)
                .child(label("connections.traffic.breakpoint.editHeaders")),
        );
        let mut headers = div().flex().flex_col().gap(px(3.));
        for index in 0..self.traffic_debug.pending_headers.len() {
            let remove_index = index;
            let name_key = format!("{PENDING_HEADER_PREFIX}{index}.name");
            let value_key = format!("{PENDING_HEADER_PREFIX}{index}.value");
            headers = headers.child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(4.))
                    .child(div().w(px(180.)).child(self.form_input(
                        &name_key,
                        "connections.traffic.breakpoint.headerName",
                        true,
                        window,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(160.)).child(self.form_input(
                        &value_key,
                        "connections.traffic.breakpoint.headerValue",
                        true,
                        window,
                        cx,
                    )))
                    .child(
                        self.btn_small(
                            format!("traffic-pending-header-delete-{index}"),
                            label("connections.traffic.breakpoint.remove"),
                            None,
                            Tone::Ghost,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.act(
                                    Action::Traffic(
                                        "bpHeaderDelete".into(),
                                        json!({"index": remove_index}),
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
                "traffic-pending-header-add",
                label("connections.traffic.breakpoint.addHeader"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(
                    Action::Traffic("bpHeaderAdd".into(), Value::Null),
                    window,
                    cx,
                );
            })),
        );
        editor = editor.child(headers);
        editor = editor.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.muted)
                        .child(label("connections.traffic.breakpoint.editBody")),
                )
                .when(editable && !binary, |section| {
                    section.child(self.form_input(
                        "trafficPendingBody",
                        "connections.traffic.breakpoint.editBody",
                        true,
                        window,
                        cx,
                    ))
                })
                .when(!editable && !binary, |section| {
                    section.child(div().text_color(p.io).child(label(if truncated {
                        "connections.traffic.breakpoint.truncatedBody"
                    } else if decode_error {
                        "connections.traffic.breakpoint.decodeError"
                    } else {
                        "connections.traffic.breakpoint.truncatedBody"
                    })))
                })
                .when(binary, |section| {
                    section.child(
                        div()
                            .text_color(p.io)
                            .child(label("connections.traffic.breakpoint.binaryBody")),
                    )
                })
                .when(
                    !editable && !detail["bodyText"].as_str().unwrap_or("").is_empty(),
                    |section| {
                        section.child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded(px(4.))
                                .bg(p.control_face)
                                .font_family(mono.clone())
                                .text_color(p.muted)
                                .child(value_text(detail, "bodyText")),
                        )
                    },
                ),
        );
        if !encoding.is_empty() {
            editor = editor.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.io)
                    .child(label("connections.traffic.breakpoint.compressedNotice")),
            );
        }
        editor = editor.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.breakpoint.contentLengthNotice")),
        );
        if phase == "response" {
            editor = editor.child(div().w(px(140.)).child(self.debug_field(
                "connections.traffic.breakpoint.status",
                "trafficPendingStatus",
                "connections.traffic.breakpoint.status",
                true,
                window,
                cx,
            )));
        }
        editor = editor.child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(px(6.))
                .child(self.debug_field(
                    "connections.traffic.breakpoint.abortStatusLabel",
                    "trafficPendingAbortStatus",
                    "connections.traffic.breakpoint.abortStatusLabel",
                    true,
                    window,
                    cx,
                ))
                .child(self.debug_field(
                    "connections.traffic.breakpoint.abortBodyLabel",
                    "trafficPendingAbortBody",
                    "connections.traffic.breakpoint.abortBodyLabel",
                    true,
                    window,
                    cx,
                ))
                .child(
                    div()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(tr!(
                            "connections.traffic.breakpoint.abortPolicy",
                            status = abort_status,
                            bytes = abort_body.len()
                        )),
                ),
        );
        let resolving = self.traffic_debug.resolving;
        editor = editor.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    self.btn_small(
                        "traffic-bp-resume",
                        label("connections.traffic.breakpoint.resume"),
                        None,
                        Tone::Accent,
                    )
                    .inert(resolving)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("bpResolve".into(), json!("continue")),
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    self.btn_small(
                        "traffic-bp-release",
                        label("connections.traffic.breakpoint.release"),
                        None,
                        Tone::Plain,
                    )
                    .inert(resolving)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("bpResolve".into(), json!("release")),
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    self.btn_small(
                        "traffic-bp-abort",
                        label("connections.traffic.breakpoint.abort"),
                        None,
                        Tone::Danger,
                    )
                    .inert(resolving)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("bpResolve".into(), json!("abort")),
                            window,
                            cx,
                        );
                    })),
                ),
        );
        if let Some(error) = &self.traffic_debug.status_error {
            editor = editor.child(div().text_color(p.danger).child(label(error_key(error))));
        }
        editor = editor.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.breakpoint.scope")),
        );
        block = block.child(editor);
        block.into_any_element()
    }

    /// Extra lines in the exchange detail head: breakpoint outcome, applied
    /// rewrite rules and response comparisons.
    pub(in crate::frontend) fn traffic_debug_detail_info(
        &self,
        summary: &Value,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let mut lines = div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .text_size(theme::font(11.));
        let mut any = false;
        if let Some(trace) = summary.get("breakpoint").filter(|value| value.is_object()) {
            let outcome = value_text(trace, "outcome");
            let color = match outcome.as_str() {
                "aborted" => p.danger,
                "edited" => p.accent,
                "timedOut" | "proxyStopped" => p.io,
                _ => p.muted,
            };
            let rule_name = value_text(trace, "ruleName");
            let outcome_label = label(&format!("connections.traffic.breakpoint.outcome.{outcome}"));
            let mut line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.))
                .text_color(color)
                .child(tr!(
                    "connections.traffic.breakpoint.trace",
                    rule = rule_name,
                    outcome = outcome_label
                ));
            if let Some(status) = trace["abortStatus"].as_u64() {
                line = line.child(tr!(
                    "connections.traffic.breakpoint.httpStatus",
                    status = status
                ));
            }
            lines = lines.child(line);
            any = true;
        }
        if let Some(trace) = summary.get("rewrite").filter(|value| value.is_object()) {
            let applied = trace["appliedRules"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if !applied.is_empty() {
                let rules_text = applied
                    .iter()
                    .map(|rule| {
                        format!("{} ({})", value_text(rule, "name"), value_text(rule, "id"))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let modified = trace["changes"]
                    .as_array()
                    .is_some_and(|changes| !changes.is_empty());
                let mut line = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.))
                    .text_color(if modified { p.accent } else { p.muted })
                    .child(tr!(
                        "connections.traffic.rewrite.appliedRules",
                        rules = rules_text
                    ));
                if let Some(ms) = trace["delayedMs"].as_u64().filter(|ms| *ms > 0) {
                    line = line.child(tr!("connections.traffic.rewrite.delayLine", ms = ms));
                }
                lines = lines.child(line);
                for change in trace["changes"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                    .iter()
                    .take(8)
                {
                    let field = value_text(change, "field");
                    let field_label = label(&format!("connections.traffic.rewrite.change.{field}"));
                    let before = clip_ui(&value_text(change, "before"), 240);
                    let after = clip_ui(&value_text(change, "after"), 240);
                    lines = lines.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap(px(4.))
                            .child(div().text_color(p.faint).child(field_label))
                            .child(div().text_color(p.danger).child(before))
                            .child(div().text_color(p.muted).child("→"))
                            .child(div().text_color(p.network).child(after)),
                    );
                }
                any = true;
            }
        }
        if let Some(origin) = summary.get("origin").filter(|value| value.is_object()) {
            let kind = value_text(origin, "kind");
            let source = origin["sourceId"].as_u64();
            let message = if kind == "replay" {
                match source {
                    Some(id) => tr!("connections.traffic.compose.originReplay", id = id),
                    None => label("connections.traffic.compose.originCompose"),
                }
            } else {
                label("connections.traffic.compose.originCompose")
            };
            lines = lines.child(div().text_color(p.muted).child(message));
            any = true;
        }
        any.then(|| lines.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{default_breakpoint_rule, next_breakpoint_id, normalize_breakpoint_rule};
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn normalizes_saved_breakpoint_rules_for_the_editor() {
        let rule = normalize_breakpoint_rule(
            &json!({
                "name": "API",
                "enabled": false,
                "phase": "response",
                "match": {
                    "host": "*.example.com",
                    "hostMatch": "wildcard",
                    "path": "^/v1/",
                    "pathMatch": "regex",
                    "headers": [{"name": "x-test", "value": "yes"}]
                },
                "abortStatus": 503,
                "abortBody": "stopped"
            }),
            0,
        );
        assert_eq!(rule["id"], "bp1");
        assert_eq!(rule["name"], "API");
        assert_eq!(rule["enabled"], false);
        assert_eq!(rule["phase"], "response");
        assert_eq!(rule["match"]["hostMatch"], "wildcard");
        assert_eq!(rule["match"]["pathMatch"], "regex");
        assert_eq!(rule["match"]["headers"][0]["name"], "x-test");
        assert_eq!(rule["abortStatus"], 503);
        assert_eq!(rule["abortBody"], "stopped");

        let defaults = normalize_breakpoint_rule(&json!({"name": "x"}), 2);
        assert_eq!(defaults["id"], "bp3");
        assert_eq!(defaults["enabled"], true);
        assert_eq!(defaults["phase"], "request");
        assert_eq!(defaults["match"]["hostMatch"], "exact");
        assert_eq!(defaults["match"]["pathMatch"], "prefix");
        assert_eq!(defaults["abortStatus"], 502);
        assert_eq!(defaults["abortBody"], "");
        assert_eq!(defaults["match"]["headers"], json!([]));
    }

    #[::core::prelude::v1::test]
    fn new_breakpoint_rule_ids_do_not_collide_with_existing_rules() {
        let draft = vec![
            default_breakpoint_rule("bp2".into()),
            default_breakpoint_rule("bp1".into()),
        ];
        assert_eq!(next_breakpoint_id(&draft), "bp3");
        let single = vec![default_breakpoint_rule("bp2".into())];
        assert_eq!(next_breakpoint_id(&single), "bp3");
        let empty: Vec<serde_json::Value> = Vec::new();
        assert_eq!(next_breakpoint_id(&empty), "bp1");
    }
}
