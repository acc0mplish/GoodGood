//! Rewrite rule group editor for the traffic page.
use super::*;
use crate::frontend::widgets::Tone;

const RW_GROUP_PREFIX: &str = "trafficRwGroup.";
const RW_RULE_PREFIX: &str = "trafficRw.";
const RW_FORM_PREFIX: &str = "trafficRw";
const HOST_MATCHES: [&str; 2] = ["exact", "wildcard"];
const PATH_MATCHES: [&str; 4] = ["prefix", "exact", "wildcard", "regex"];

fn rw_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn rw_error_code(error: &Value) -> String {
    error
        .as_str()
        .or_else(|| error.get("message").and_then(Value::as_str))
        .unwrap_or("failed")
        .to_owned()
}

fn rw_valid_token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn parse_conditions(text: &str) -> Result<Vec<Value>, &'static str> {
    let mut conditions = Vec::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (name, value) = match part.split_once(':') {
            Some((name, value)) => (name.trim(), value.trim()),
            None => (part, ""),
        };
        if !rw_valid_token(name) || value.chars().count() > 1024 || value.contains(['\r', '\n']) {
            return Err("invalidHeaderCondition");
        }
        conditions.push(json!({"name": name, "value": value}));
        if conditions.len() > 10 {
            return Err("tooManyConditions");
        }
    }
    Ok(conditions)
}

fn format_conditions(conditions: &[Value]) -> String {
    conditions
        .iter()
        .filter_map(|condition| {
            let name = condition.get("name").and_then(Value::as_str)?;
            let value = condition.get("value").and_then(Value::as_str).unwrap_or("");
            Some(if value.is_empty() {
                name.to_owned()
            } else {
                format!("{name}: {value}")
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn parse_header_ops_text(text: &str) -> Result<Vec<Value>, &'static str> {
    let mut ops = Vec::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let split = part.find(char::is_whitespace).unwrap_or(part.len());
        let op = part[..split].trim().to_ascii_lowercase();
        let rest = part[split..].trim();
        let (op, name, value) = match op.as_str() {
            "set" | "add" => {
                let (name, value) = rest.split_once(':').ok_or("invalidHeaderOp")?;
                (op.as_str(), name.trim(), value.trim())
            }
            "remove" | "del" | "delete" => {
                ("remove", rest.split(':').next().unwrap_or("").trim(), "")
            }
            _ => return Err("invalidHeaderOp"),
        };
        if !rw_valid_token(name) || value.chars().count() > 8192 || value.contains(['\r', '\n']) {
            return Err("invalidHeaderOp");
        }
        ops.push(json!({"op": op, "name": name, "value": value}));
        if ops.len() > 20 {
            return Err("tooManyHeaderOps");
        }
    }
    Ok(ops)
}

fn format_header_ops(ops: &[Value]) -> String {
    ops.iter()
        .filter_map(|op| {
            let kind = op.get("op").and_then(Value::as_str).unwrap_or("set");
            let name = op.get("name").and_then(Value::as_str)?;
            let value = op.get("value").and_then(Value::as_str).unwrap_or("");
            Some(if kind == "remove" {
                format!("remove {name}")
            } else {
                format!("{kind} {name}: {value}")
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn parse_mock_headers_text(text: &str) -> Result<Vec<Value>, &'static str> {
    let mut headers = Vec::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (name, value) = part.split_once(':').ok_or("invalidMock")?;
        let name = name.trim();
        let value = value.trim();
        if !rw_valid_token(name) || value.chars().count() > 8192 || value.contains(['\r', '\n']) {
            return Err("invalidMock");
        }
        headers.push(json!([name, value]));
        if headers.len() > 50 {
            return Err("invalidMock");
        }
    }
    Ok(headers)
}

fn format_mock_headers(headers: &[Value]) -> String {
    headers
        .iter()
        .filter_map(|header| match header {
            Value::Array(pair) if pair.len() == 2 => {
                let name = pair[0].as_str()?;
                let value = pair[1].as_str()?;
                Some(format!("{name}: {value}"))
            }
            Value::Object(object) => {
                let name = object.get("name").and_then(Value::as_str)?;
                let value = object.get("value").and_then(Value::as_str).unwrap_or("");
                Some(format!("{name}: {value}"))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn normalize_actions(value: Option<&Value>) -> Value {
    let empty = Value::Null;
    let actions = value.unwrap_or(&empty);
    let list = |key: &str| {
        actions
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let mock = actions
        .get("mock")
        .filter(|mock| mock.is_object())
        .map(|mock| {
            json!({
                "status": mock.get("status").and_then(Value::as_u64).unwrap_or(200),
                "headers": mock
                    .get("headers")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                "body": rw_text(mock, "body"),
            })
        });
    json!({
        "requestHeaders": list("requestHeaders"),
        "responseHeaders": list("responseHeaders"),
        "responseStatus": actions
            .get("responseStatus")
            .and_then(Value::as_u64)
            .filter(|status| (100..=599).contains(status)),
        "responseBody": actions
            .get("responseBody")
            .and_then(Value::as_str)
            .map(str::to_owned),
        "contentType": actions
            .get("contentType")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned),
        "mock": mock,
        "delayMs": actions.get("delayMs").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn normalize_rule(value: &Value, gi: usize, ri: usize) -> Value {
    let matcher = value.get("match").cloned().unwrap_or(Value::Null);
    let fallback_id = format!("rw{}-{}", gi + 1, ri + 1);
    json!({
        "id": value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or(fallback_id),
        "name": rw_text(value, "name"),
        "enabled": value.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        "match": {
            "host": rw_text(&matcher, "host"),
            "hostMatch": match rw_text(&matcher, "hostMatch").as_str() {
                "wildcard" => "wildcard",
                _ => "exact",
            },
            "method": rw_text(&matcher, "method"),
            "path": rw_text(&matcher, "path"),
            "pathMatch": match rw_text(&matcher, "pathMatch").as_str() {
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
        "actions": normalize_actions(value.get("actions")),
    })
}

fn normalize_group(value: &Value, index: usize) -> Value {
    let rules = value
        .get("rules")
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .enumerate()
                .filter(|(_, rule)| rule.is_object())
                .map(|(ri, rule)| normalize_rule(rule, index, ri))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({
        "id": value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("grp{}", index + 1)),
        "name": rw_text(value, "name"),
        "enabled": value.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        "rules": rules,
    })
}

fn default_rewrite_rule(gi: usize, ri: usize) -> Value {
    json!({
        "id": format!("rw{}-{}", gi + 1, ri + 1),
        "name": "",
        "enabled": true,
        "match": {
            "host": "",
            "hostMatch": "exact",
            "method": "",
            "path": "",
            "pathMatch": "prefix",
            "headers": [],
        },
        "actions": normalize_actions(None),
    })
}

fn default_rewrite_group(existing: &[Value]) -> Value {
    let mut next = existing.len() + 1;
    let id = loop {
        let candidate = format!("grp{next}");
        if !existing
            .iter()
            .any(|group| rw_text(group, "id") == candidate)
        {
            break candidate;
        }
        next += 1;
    };
    json!({
        "id": id,
        "name": "",
        "enabled": true,
        "rules": [],
    })
}

fn unique_rule_id(rules: &[Value], gi: usize) -> String {
    let mut next = 1;
    loop {
        let candidate = format!("rw{}-{}", gi + 1, next);
        if !rules.iter().any(|rule| rw_text(rule, "id") == candidate) {
            return candidate;
        }
        next += 1;
    }
}

fn rewrite_problem_key(code: &str) -> String {
    match code {
        "invalidRuleList"
        | "invalidActions"
        | "invalidHeaderOp"
        | "tooManyHeaderOps"
        | "invalidResponseStatus"
        | "invalidResponseBody"
        | "invalidContentType"
        | "invalidMock"
        | "invalidDelay"
        | "tooManyGroups" => {
            format!("connections.traffic.rewrite.ruleError.{code}")
        }
        "invalidStatus" => "connections.traffic.error.invalidStatus".into(),
        "invalidRules" => "connections.traffic.error.invalidRules".into(),
        "failed" => "connections.traffic.error.failed".into(),
        other => format!("connections.traffic.breakpoint.ruleError.{other}"),
    }
}

impl Desktop {
    fn load_rewrite_draft(&mut self) {
        let groups = self
            .data
            .get("settings")
            .and_then(|settings| settings.get("trafficRewrites"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.traffic_debug.rewrite_draft = groups
            .iter()
            .enumerate()
            .filter(|(_, group)| group.is_object())
            .map(|(index, group)| normalize_group(group, index))
            .collect();
        self.traffic_debug.rewrite_errors.clear();
        self.traffic_debug.rewrite_error = None;
    }

    fn seed_rewrite_forms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form_prefix(RW_FORM_PREFIX);
        let groups = self.traffic_debug.rewrite_draft.clone();
        for (gi, group) in groups.iter().enumerate() {
            self.set_form(
                &format!("{RW_GROUP_PREFIX}{gi}.name"),
                &rw_text(group, "name"),
                window,
                cx,
            );
            let rules = group["rules"].as_array().cloned().unwrap_or_default();
            for (ri, rule) in rules.iter().enumerate() {
                self.seed_rewrite_rule_forms(gi, ri, rule, window, cx);
            }
        }
    }

    fn seed_rewrite_rule_forms(
        &mut self,
        gi: usize,
        ri: usize,
        rule: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matcher = rule.get("match").cloned().unwrap_or(Value::Null);
        let actions = rule.get("actions").cloned().unwrap_or(Value::Null);
        let fields = [
            ("name", rw_text(rule, "name")),
            ("host", rw_text(&matcher, "host")),
            ("method", rw_text(&matcher, "method")),
            ("path", rw_text(&matcher, "path")),
            (
                "conditions",
                format_conditions(
                    matcher["headers"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                ),
            ),
            (
                "reqHeaders",
                format_header_ops(
                    actions["requestHeaders"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                ),
            ),
            (
                "resHeaders",
                format_header_ops(
                    actions["responseHeaders"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                ),
            ),
            (
                "status",
                actions["responseStatus"]
                    .as_u64()
                    .map(|status| status.to_string())
                    .unwrap_or_default(),
            ),
            (
                "contentType",
                actions["contentType"].as_str().unwrap_or("").to_owned(),
            ),
            (
                "body",
                actions["responseBody"].as_str().unwrap_or("").to_owned(),
            ),
            (
                "mockStatus",
                actions["mock"]["status"]
                    .as_u64()
                    .map(|status| status.to_string())
                    .unwrap_or_default(),
            ),
            (
                "mockHeaders",
                format_mock_headers(
                    actions["mock"]["headers"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                ),
            ),
            (
                "mockBody",
                actions["mock"]["body"].as_str().unwrap_or("").to_owned(),
            ),
            (
                "delay",
                actions["delayMs"]
                    .as_u64()
                    .map(|delay| delay.to_string())
                    .unwrap_or_else(|| "0".into()),
            ),
        ];
        for (field, value) in fields {
            self.set_form(
                &format!("{RW_RULE_PREFIX}{gi}.{ri}.{field}"),
                &value,
                window,
                cx,
            );
        }
    }

    fn sync_rewrite_draft_from_forms(&mut self, cx: &App) {
        let mut groups = self.traffic_debug.rewrite_draft.clone();
        for (gi, group) in groups.iter_mut().enumerate() {
            let name = self.form_text(&format!("{RW_GROUP_PREFIX}{gi}.name"), cx);
            group["name"] = json!(name.trim());
            let rule_count = group["rules"].as_array().map_or(0, Vec::len);
            for ri in 0..rule_count {
                let rule = &mut group["rules"][ri];
                let key = |field: &str| format!("{RW_RULE_PREFIX}{gi}.{ri}.{field}");
                rule["name"] = json!(self.form_text(&key("name"), cx).trim());
                rule["match"]["host"] = json!(self.form_text(&key("host"), cx).trim());
                rule["match"]["method"] = json!(self.form_text(&key("method"), cx).trim());
                rule["match"]["path"] = json!(self.form_text(&key("path"), cx).trim());
                if let Ok(conditions) = parse_conditions(&self.form_text(&key("conditions"), cx)) {
                    rule["match"]["headers"] = Value::Array(conditions);
                }
                if let Ok(ops) = parse_header_ops_text(&self.form_text(&key("reqHeaders"), cx)) {
                    rule["actions"]["requestHeaders"] = Value::Array(ops);
                }
                if let Ok(ops) = parse_header_ops_text(&self.form_text(&key("resHeaders"), cx)) {
                    rule["actions"]["responseHeaders"] = Value::Array(ops);
                }
                let status = self.form_text(&key("status"), cx);
                let status = status.trim();
                rule["actions"]["responseStatus"] = if status.is_empty() {
                    Value::Null
                } else {
                    status
                        .parse::<u64>()
                        .map(Value::from)
                        .unwrap_or(Value::Null)
                };
                let content_type = self.form_text(&key("contentType"), cx);
                let content_type = content_type.trim();
                rule["actions"]["contentType"] = if content_type.is_empty() {
                    Value::Null
                } else {
                    json!(content_type)
                };
                if rule["actions"]["responseBody"].is_string() {
                    rule["actions"]["responseBody"] = json!(self.form_text(&key("body"), cx));
                }
                if rule["actions"]["mock"].is_object() {
                    let mock_status = self.form_text(&key("mockStatus"), cx);
                    if let Ok(status) = mock_status.trim().parse::<u64>() {
                        rule["actions"]["mock"]["status"] = json!(status);
                    }
                    if let Ok(headers) =
                        parse_mock_headers_text(&self.form_text(&key("mockHeaders"), cx))
                    {
                        rule["actions"]["mock"]["headers"] = Value::Array(headers);
                    }
                    rule["actions"]["mock"]["body"] = json!(self.form_text(&key("mockBody"), cx));
                }
                let delay = self.form_text(&key("delay"), cx);
                if let Ok(delay) = delay.trim().parse::<u64>() {
                    rule["actions"]["delayMs"] = json!(delay);
                }
            }
        }
        self.traffic_debug.rewrite_draft = groups;
    }

    fn rewrite_groups_from_forms(&self, cx: &App) -> Result<Value, &'static str> {
        let mut groups = Vec::new();
        for (gi, group) in self.traffic_debug.rewrite_draft.iter().enumerate() {
            let mut rules = Vec::new();
            let rule_count = group["rules"].as_array().map_or(0, Vec::len);
            for ri in 0..rule_count {
                let rule = &group["rules"][ri];
                let key = |field: &str| format!("{RW_RULE_PREFIX}{gi}.{ri}.{field}");
                let conditions = parse_conditions(&self.form_text(&key("conditions"), cx))?;
                let request_headers =
                    parse_header_ops_text(&self.form_text(&key("reqHeaders"), cx))?;
                let response_headers =
                    parse_header_ops_text(&self.form_text(&key("resHeaders"), cx))?;
                let status_text = self.form_text(&key("status"), cx);
                let status_text = status_text.trim();
                let response_status = if status_text.is_empty() {
                    Value::Null
                } else {
                    json!(
                        status_text
                            .parse::<u16>()
                            .map_err(|_| "invalidResponseStatus")?
                    )
                };
                let content_type = self.form_text(&key("contentType"), cx);
                let content_type = content_type.trim();
                let content_type_json = if content_type.is_empty() {
                    Value::Null
                } else {
                    json!(content_type)
                };
                let response_body = if rule["actions"]["responseBody"].is_string() {
                    json!(self.form_text(&key("body"), cx))
                } else {
                    Value::Null
                };
                let mock = if rule["actions"]["mock"].is_object() {
                    let status = self.form_text(&key("mockStatus"), cx);
                    let status = status.trim().parse::<u16>().map_err(|_| "invalidMock")?;
                    let headers =
                        parse_mock_headers_text(&self.form_text(&key("mockHeaders"), cx))?;
                    json!({
                        "status": status,
                        "headers": headers,
                        "body": self.form_text(&key("mockBody"), cx),
                    })
                } else {
                    Value::Null
                };
                let delay_text = self.form_text(&key("delay"), cx);
                let delay_ms = if delay_text.trim().is_empty() {
                    0
                } else {
                    delay_text
                        .trim()
                        .parse::<u64>()
                        .map_err(|_| "invalidDelay")?
                };
                rules.push(json!({
                    "id": rw_text(rule, "id"),
                    "name": self.form_text(&key("name"), cx).trim(),
                    "enabled": rule["enabled"].as_bool().unwrap_or(true),
                    "match": {
                        "host": self.form_text(&key("host"), cx).trim(),
                        "hostMatch": rule["match"]["hostMatch"].as_str().unwrap_or("exact"),
                        "method": self.form_text(&key("method"), cx).trim(),
                        "path": self.form_text(&key("path"), cx).trim(),
                        "pathMatch": rule["match"]["pathMatch"].as_str().unwrap_or("prefix"),
                        "headers": conditions,
                    },
                    "actions": {
                        "requestHeaders": request_headers,
                        "responseHeaders": response_headers,
                        "responseStatus": response_status,
                        "responseBody": response_body,
                        "contentType": content_type_json,
                        "mock": mock,
                        "delayMs": delay_ms,
                    },
                }));
            }
            groups.push(json!({
                "id": rw_text(group, "id"),
                "name": self.form_text(&format!("{RW_GROUP_PREFIX}{gi}.name"), cx).trim(),
                "enabled": group["enabled"].as_bool().unwrap_or(true),
                "rules": rules,
            }));
        }
        Ok(Value::Array(groups))
    }

    /// Handles results of the rewrite commands.
    pub(in crate::frontend) fn traffic_rewrite_complete(
        &mut self,
        command: &str,
        args: &Value,
        result: &Result<Value, Value>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if command != "set_traffic_rewrites" {
            return false;
        }
        match result {
            Ok(value) => {
                let errors = value.as_array().cloned().unwrap_or_default();
                if errors.is_empty() {
                    self.traffic_debug.rewrite_errors.clear();
                    self.traffic_debug.rewrite_error = None;
                    if let Some(settings) =
                        self.data.get_mut("settings").and_then(Value::as_object_mut)
                        && let Some(groups) = args.get("groups")
                    {
                        settings.insert("trafficRewrites".into(), groups.clone());
                    }
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.rewrite.saved"),
                    );
                } else {
                    self.traffic_debug.rewrite_errors = errors;
                }
            }
            Err(error) => {
                self.traffic_debug.rewrite_error = Some(rw_error_code(error));
            }
        }
        cx.notify();
        true
    }

    /// Handles actions for the rewrite rule editor.
    pub(in crate::frontend) fn traffic_rewrite_act(
        &mut self,
        key: &str,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "debugRewrites" => {
                if self.traffic_debug.view == "rewrites" {
                    self.traffic_debug.view.clear();
                } else {
                    self.traffic_debug.view = "rewrites".into();
                    self.load_rewrite_draft();
                    self.seed_rewrite_forms(window, cx);
                }
            }
            "rwReload" => {
                self.load_rewrite_draft();
                self.seed_rewrite_forms(window, cx);
            }
            "rwAddGroup" => {
                self.sync_rewrite_draft_from_forms(cx);
                let group = default_rewrite_group(&self.traffic_debug.rewrite_draft);
                self.traffic_debug.rewrite_draft.push(group);
                self.seed_rewrite_forms(window, cx);
            }
            "rwDeleteGroup" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                if index < self.traffic_debug.rewrite_draft.len() {
                    self.traffic_debug.rewrite_draft.remove(index);
                    self.seed_rewrite_forms(window, cx);
                }
            }
            "rwToggleGroup" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                if let Some(group) = self.traffic_debug.rewrite_draft.get_mut(index) {
                    let enabled = !group["enabled"].as_bool().unwrap_or(true);
                    group["enabled"] = json!(enabled);
                }
            }
            "rwMoveGroup" => {
                let Some(index) = value["index"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                let delta = value["delta"].as_i64().unwrap_or(0);
                self.sync_rewrite_draft_from_forms(cx);
                let groups = &mut self.traffic_debug.rewrite_draft;
                let target = index as i64 + delta;
                if target >= 0 && (target as usize) < groups.len() && delta != 0 {
                    groups.swap(index, target as usize);
                    self.seed_rewrite_forms(window, cx);
                }
            }
            "rwAddRule" => {
                let Some(gi) = value["group"].as_u64().map(|index| index as usize) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                let mut added = false;
                if let Some(group) = self.traffic_debug.rewrite_draft.get_mut(gi) {
                    let rules = group["rules"].as_array().cloned().unwrap_or_default();
                    let ri = rules.len();
                    let mut rule = default_rewrite_rule(gi, ri);
                    rule["id"] = json!(unique_rule_id(&rules, gi));
                    if !group["rules"].is_array() {
                        group["rules"] = json!([]);
                    }
                    if let Some(list) = group["rules"].as_array_mut() {
                        list.push(rule);
                        added = true;
                    }
                }
                if added {
                    self.seed_rewrite_forms(window, cx);
                }
            }
            "rwDeleteRule" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                let mut removed = false;
                if let Some(rules) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].as_array_mut())
                    && ri < rules.len()
                {
                    rules.remove(ri);
                    removed = true;
                }
                if removed {
                    self.seed_rewrite_forms(window, cx);
                }
            }
            "rwToggleRule" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                if let Some(rule) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].get_mut(ri))
                {
                    let enabled = !rule["enabled"].as_bool().unwrap_or(true);
                    rule["enabled"] = json!(enabled);
                }
            }
            "rwMoveRule" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                let delta = value["delta"].as_i64().unwrap_or(0);
                self.sync_rewrite_draft_from_forms(cx);
                let mut moved = false;
                if let Some(rules) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].as_array_mut())
                {
                    let target = ri as i64 + delta;
                    if target >= 0 && (target as usize) < rules.len() && delta != 0 {
                        rules.swap(ri, target as usize);
                        moved = true;
                    }
                }
                if moved {
                    self.seed_rewrite_forms(window, cx);
                }
            }
            "rwHostMatch" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                let next = value["value"].as_str().unwrap_or("exact");
                self.sync_rewrite_draft_from_forms(cx);
                if let Some(rule) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].get_mut(ri))
                {
                    rule["match"]["hostMatch"] = json!(if next == "wildcard" {
                        "wildcard"
                    } else {
                        "exact"
                    });
                }
            }
            "rwPathMatch" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                let next = value["value"].as_str().unwrap_or("prefix");
                self.sync_rewrite_draft_from_forms(cx);
                if let Some(rule) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].get_mut(ri))
                {
                    rule["match"]["pathMatch"] = json!(next);
                }
            }
            "rwBodyToggle" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                let body_key = format!("{RW_RULE_PREFIX}{gi}.{ri}.body");
                let body_text = self.form_text(&body_key, cx);
                if let Some(rule) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].get_mut(ri))
                {
                    if rule["actions"]["responseBody"].is_string() {
                        rule["actions"]["responseBody"] = Value::Null;
                    } else {
                        rule["actions"]["responseBody"] = json!(body_text);
                    }
                }
            }
            "rwMockToggle" => {
                let (Some(gi), Some(ri)) = (
                    value["group"].as_u64().map(|index| index as usize),
                    value["rule"].as_u64().map(|index| index as usize),
                ) else {
                    return true;
                };
                self.sync_rewrite_draft_from_forms(cx);
                let prefix = format!("{RW_RULE_PREFIX}{gi}.{ri}.");
                if let Some(rule) = self
                    .traffic_debug
                    .rewrite_draft
                    .get_mut(gi)
                    .and_then(|group| group["rules"].get_mut(ri))
                {
                    if rule["actions"]["mock"].is_object() {
                        rule["actions"]["mock"] = Value::Null;
                    } else {
                        rule["actions"]["mock"] = json!({
                            "status": 200,
                            "headers": [],
                            "body": "",
                        });
                        self.set_form(&format!("{prefix}mockStatus"), "200", window, cx);
                        self.set_form(&format!("{prefix}mockHeaders"), "", window, cx);
                        self.set_form(&format!("{prefix}mockBody"), "", window, cx);
                    }
                }
            }
            "rwSave" => {
                self.traffic_debug.rewrite_error = None;
                self.traffic_debug.rewrite_errors.clear();
                match self.rewrite_groups_from_forms(cx) {
                    Ok(groups) => {
                        self.request(
                            "set_traffic_rewrites",
                            json!({"groups": groups}),
                            None,
                            window,
                            cx,
                        );
                    }
                    Err(code) => {
                        self.traffic_debug.rewrite_error = Some(code.into());
                    }
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// The rewrite rule group editor shown in the debug panel.
    pub(in crate::frontend) fn traffic_rewrite_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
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
                        .child(label("connections.traffic.rewrite.title")),
                )
                .child(
                    self.btn_small(
                        "traffic-rw-save",
                        label("connections.traffic.rewrite.save"),
                        None,
                        Tone::Accent,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Traffic("rwSave".into(), Value::Null), window, cx);
                    })),
                )
                .child(
                    self.btn_small(
                        "traffic-rw-reload",
                        label("connections.traffic.rewrite.reload"),
                        None,
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Traffic("rwReload".into(), Value::Null), window, cx);
                    })),
                )
                .child(
                    self.btn_small(
                        "traffic-rw-add-group",
                        label("connections.traffic.rewrite.addGroup"),
                        None,
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("rwAddGroup".into(), Value::Null),
                            window,
                            cx,
                        );
                    })),
                ),
        );
        block = block.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.rewrite.priorityHint")),
        );
        if let Some(error) = &self.traffic_debug.rewrite_error {
            block = block.child(
                div()
                    .text_color(p.danger)
                    .child(label(&rewrite_problem_key(error))),
            );
        }
        if !self.traffic_debug.rewrite_errors.is_empty() {
            let mut errors = div().flex().flex_col().gap(px(2.)).text_color(p.danger);
            for error in &self.traffic_debug.rewrite_errors {
                let group = error["group"].as_u64().unwrap_or(0) + 1;
                let reason = rw_text(error, "reason");
                let reason = label(&rewrite_problem_key(&reason));
                let message = match error["rule"].as_u64() {
                    Some(rule) => tr!(
                        "connections.traffic.rewrite.ruleErrorItem",
                        group = group,
                        rule = rule + 1,
                        reason = reason
                    ),
                    None => tr!(
                        "connections.traffic.rewrite.groupErrorItem",
                        group = group,
                        reason = reason
                    ),
                };
                errors = errors.child(div().child(message));
            }
            block = block.child(errors);
        }
        if self.traffic_debug.rewrite_draft.is_empty() {
            block = block.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.rewrite.empty")),
            );
        }
        let groups = self.traffic_debug.rewrite_draft.clone();
        for (gi, group) in groups.iter().enumerate() {
            let enabled = group["enabled"].as_bool().unwrap_or(true);
            let rules = group["rules"].as_array().cloned().unwrap_or_default();
            let group_count = groups.len();
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .p(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap(px(5.))
                        .child(div().w(px(180.)).child(self.debug_field(
                            "connections.traffic.rewrite.groupName",
                            &format!("{RW_GROUP_PREFIX}{gi}.name"),
                            "connections.traffic.rewrite.groupNamePlaceholder",
                            true,
                            window,
                            cx,
                        )))
                        .child(self.debug_chip(
                            format!("traffic-rw-group-toggle-{gi}"),
                            label(if enabled {
                                "connections.traffic.breakpoint.enabled"
                            } else {
                                "connections.traffic.breakpoint.disabled"
                            }),
                            enabled,
                            ("rwToggleGroup", json!({"index": gi})),
                            None,
                            cx,
                        ))
                        .child(self.debug_chip(
                            format!("traffic-rw-group-up-{gi}"),
                            label("connections.traffic.rewrite.moveUp"),
                            false,
                            ("rwMoveGroup", json!({"index": gi, "delta": -1})),
                            Some(Tone::Ghost),
                            cx,
                        ))
                        .child(self.debug_chip(
                            format!("traffic-rw-group-down-{gi}"),
                            label("connections.traffic.rewrite.moveDown"),
                            false,
                            ("rwMoveGroup", json!({"index": gi, "delta": 1})),
                            Some(Tone::Ghost),
                            cx,
                        ))
                        .child(self.debug_chip(
                            format!("traffic-rw-add-rule-{gi}"),
                            label("connections.traffic.rewrite.addRule"),
                            false,
                            ("rwAddRule", json!({"group": gi})),
                            None,
                            cx,
                        ))
                        .when(group_count > 1, |row| {
                            row.child(self.debug_chip(
                                format!("traffic-rw-delete-group-{gi}"),
                                label("connections.traffic.rewrite.deleteGroup"),
                                false,
                                ("rwDeleteGroup", json!({"index": gi})),
                                Some(Tone::Ghost),
                                cx,
                            ))
                        }),
                );
            for (ri, rule) in rules.iter().enumerate() {
                card = card.child(self.rewrite_rule_card(gi, ri, rules.len(), rule, window, cx));
            }
            block = block.child(card);
        }
        block = block.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.rewrite.scope")),
        );
        block.into_any_element()
    }

    fn rewrite_rule_card(
        &self,
        gi: usize,
        ri: usize,
        rule_count: usize,
        rule: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let enabled = rule["enabled"].as_bool().unwrap_or(true);
        let host_match = rule["match"]["hostMatch"].as_str().unwrap_or("exact");
        let path_match = rule["match"]["pathMatch"].as_str().unwrap_or("prefix");
        let body_active = rule["actions"]["responseBody"].is_string();
        let mock_active = rule["actions"]["mock"].is_object();
        let key = |field: &str| format!("{RW_RULE_PREFIX}{gi}.{ri}.{field}");
        let card = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(6.))
            .rounded(px(4.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.control_face)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child(self.debug_chip(
                        format!("traffic-rw-rule-toggle-{gi}-{ri}"),
                        label(if enabled {
                            "connections.traffic.breakpoint.enabled"
                        } else {
                            "connections.traffic.breakpoint.disabled"
                        }),
                        enabled,
                        ("rwToggleRule", json!({"group": gi, "rule": ri})),
                        None,
                        cx,
                    ))
                    .child(
                        div()
                            .px(px(4.))
                            .text_size(theme::font(10.))
                            .text_color(p.faint)
                            .child(format!("{}.{}", gi + 1, ri + 1)),
                    )
                    .child(self.debug_chip(
                        format!("traffic-rw-rule-up-{gi}-{ri}"),
                        label("connections.traffic.rewrite.moveUp"),
                        false,
                        ("rwMoveRule", json!({"group": gi, "rule": ri, "delta": -1})),
                        Some(Tone::Ghost),
                        cx,
                    ))
                    .child(self.debug_chip(
                        format!("traffic-rw-rule-down-{gi}-{ri}"),
                        label("connections.traffic.rewrite.moveDown"),
                        false,
                        ("rwMoveRule", json!({"group": gi, "rule": ri, "delta": 1})),
                        Some(Tone::Ghost),
                        cx,
                    ))
                    .when(rule_count > 1 || gi < 100, |row| {
                        row.child(self.debug_chip(
                            format!("traffic-rw-delete-rule-{gi}-{ri}"),
                            label("connections.traffic.rewrite.deleteRule"),
                            false,
                            ("rwDeleteRule", json!({"group": gi, "rule": ri})),
                            Some(Tone::Ghost),
                            cx,
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(6.))
                    .child(self.debug_field(
                        "connections.traffic.breakpoint.name",
                        &key("name"),
                        "connections.traffic.breakpoint.namePlaceholder",
                        true,
                        window,
                        cx,
                    ))
                    .child(self.debug_field(
                        "connections.traffic.breakpoint.host",
                        &key("host"),
                        "connections.traffic.breakpoint.hostPlaceholder",
                        true,
                        window,
                        cx,
                    ))
                    .children(HOST_MATCHES.iter().map(|candidate| {
                        self.debug_chip(
                            format!("traffic-rw-hostmatch-{gi}-{ri}-{candidate}"),
                            label(&format!(
                                "connections.traffic.breakpoint.host{}",
                                if *candidate == "wildcard" {
                                    "Wildcard"
                                } else {
                                    "Exact"
                                }
                            )),
                            host_match == *candidate,
                            (
                                "rwHostMatch",
                                json!({"group": gi, "rule": ri, "value": candidate}),
                            ),
                            None,
                            cx,
                        )
                    }))
                    .child(self.debug_field(
                        "connections.traffic.breakpoint.method",
                        &key("method"),
                        "connections.traffic.breakpoint.methodPlaceholder",
                        true,
                        window,
                        cx,
                    ))
                    .child(self.debug_field(
                        "connections.traffic.breakpoint.path",
                        &key("path"),
                        "connections.traffic.breakpoint.pathPlaceholder",
                        true,
                        window,
                        cx,
                    ))
                    .children(PATH_MATCHES.iter().map(|candidate| {
                        self.debug_chip(
                            format!("traffic-rw-pathmatch-{gi}-{ri}-{candidate}"),
                            label(&format!(
                                "connections.traffic.breakpoint.pathMatch.{candidate}"
                            )),
                            path_match == *candidate,
                            (
                                "rwPathMatch",
                                json!({"group": gi, "rule": ri, "value": candidate}),
                            ),
                            None,
                            cx,
                        )
                    }))
                    .child(self.debug_field(
                        "connections.traffic.rewrite.conditions",
                        &key("conditions"),
                        "connections.traffic.rewrite.conditionsHint",
                        true,
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(6.))
                    .child(self.debug_field(
                        "connections.traffic.rewrite.requestHeaders",
                        &key("reqHeaders"),
                        "connections.traffic.rewrite.headerOpsHint",
                        true,
                        window,
                        cx,
                    ))
                    .child(self.debug_field(
                        "connections.traffic.rewrite.responseHeaders",
                        &key("resHeaders"),
                        "connections.traffic.rewrite.headerOpsHint",
                        true,
                        window,
                        cx,
                    ))
                    .child(self.debug_field(
                        "connections.traffic.breakpoint.status",
                        &key("status"),
                        "connections.traffic.rewrite.statusHint",
                        true,
                        window,
                        cx,
                    ))
                    .child(self.debug_field(
                        "connections.traffic.rewrite.contentType",
                        &key("contentType"),
                        "connections.traffic.rewrite.contentTypeHint",
                        true,
                        window,
                        cx,
                    ))
                    .child(self.debug_chip(
                        format!("traffic-rw-body-toggle-{gi}-{ri}"),
                        label("connections.traffic.rewrite.replaceBody"),
                        body_active,
                        ("rwBodyToggle", json!({"group": gi, "rule": ri})),
                        None,
                        cx,
                    ))
                    .child(div().w(px(220.)).child(self.debug_field(
                        "connections.traffic.breakpoint.editBody",
                        &key("body"),
                        "connections.traffic.breakpoint.editBody",
                        body_active,
                        window,
                        cx,
                    )))
                    .child(self.debug_field(
                        "connections.traffic.rewrite.delay",
                        &key("delay"),
                        "connections.traffic.rewrite.delayHint",
                        true,
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(6.))
                    .child(self.debug_chip(
                        format!("traffic-rw-mock-toggle-{gi}-{ri}"),
                        label("connections.traffic.rewrite.mockToggle"),
                        mock_active,
                        ("rwMockToggle", json!({"group": gi, "rule": ri})),
                        None,
                        cx,
                    ))
                    .when(mock_active, |row| {
                        row.child(self.debug_field(
                            "connections.traffic.breakpoint.status",
                            &key("mockStatus"),
                            "connections.traffic.rewrite.mockStatusHint",
                            mock_active,
                            window,
                            cx,
                        ))
                        .child(self.debug_field(
                            "connections.traffic.rewrite.mockHeaders",
                            &key("mockHeaders"),
                            "connections.traffic.rewrite.mockHeadersHint",
                            mock_active,
                            window,
                            cx,
                        ))
                        .child(div().w(px(220.)).child(self.debug_field(
                            "connections.traffic.breakpoint.editBody",
                            &key("mockBody"),
                            "connections.traffic.breakpoint.editBody",
                            mock_active,
                            window,
                            cx,
                        )))
                    }),
            );
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        default_rewrite_group, format_conditions, format_header_ops, format_mock_headers,
        normalize_group, parse_conditions, parse_header_ops_text, parse_mock_headers_text,
        rewrite_problem_key, unique_rule_id,
    };
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn header_condition_and_operation_syntax_round_trips() {
        let conditions = parse_conditions("X-A: 1; X-Present").unwrap();
        assert_eq!(conditions[0], json!({"name": "X-A", "value": "1"}));
        assert_eq!(conditions[1], json!({"name": "X-Present", "value": ""}));
        assert_eq!(format_conditions(&conditions), "X-A: 1; X-Present");
        assert_eq!(
            parse_conditions("Bad Name: 1"),
            Err("invalidHeaderCondition")
        );

        let ops = parse_header_ops_text("set X-A: one; add X-B: two; remove X-C; del X-D").unwrap();
        assert_eq!(ops[0]["op"], "set");
        assert_eq!(ops[1]["op"], "add");
        assert_eq!(ops[2]["op"], "remove");
        assert_eq!(ops[3]["name"], "X-D");
        assert_eq!(
            format_header_ops(&ops),
            "set X-A: one; add X-B: two; remove X-C; remove X-D"
        );
        assert_eq!(parse_header_ops_text("swap X-A: 1"), Err("invalidHeaderOp"));
        assert_eq!(
            parse_header_ops_text("set MissingColon"),
            Err("invalidHeaderOp")
        );

        let headers = parse_mock_headers_text("Content-Type: text/plain; X-A: 1").unwrap();
        assert_eq!(headers[0], json!(["Content-Type", "text/plain"]));
        assert_eq!(
            format_mock_headers(&headers),
            "Content-Type: text/plain; X-A: 1"
        );
        assert_eq!(parse_mock_headers_text("Broken"), Err("invalidMock"));
    }

    #[::core::prelude::v1::test]
    fn rewrite_groups_normalize_defaults_and_ids() {
        let group = normalize_group(
            &json!({
                "name": "G",
                "rules": [{
                    "id": "r1",
                    "name": "rule",
                    "match": {"path": "/x", "pathMatch": "regex"},
                    "actions": {
                        "responseStatus": 201,
                        "responseBody": "",
                        "mock": {"status": 404, "headers": [["X-A", "1"]], "body": "no"}
                    }
                }]
            }),
            0,
        );
        assert_eq!(group["id"], "grp1");
        assert_eq!(group["enabled"], true);
        assert_eq!(group["rules"][0]["actions"]["responseStatus"], 201);
        assert_eq!(group["rules"][0]["actions"]["responseBody"], "");
        assert_eq!(group["rules"][0]["match"]["pathMatch"], "regex");
        assert_eq!(group["rules"][0]["actions"]["mock"]["status"], 404);
        assert_eq!(group["rules"][0]["actions"]["mock"]["headers"][0][0], "X-A");
        let empty = normalize_group(&json!({}), 2);
        assert_eq!(empty["id"], "grp3");
        assert_eq!(empty["rules"], json!([]));

        let mut groups = vec![default_rewrite_group(&[])];
        assert_eq!(groups[0]["id"], "grp1");
        let next = default_rewrite_group(&groups);
        assert_eq!(next["id"], "grp2");
        groups.push(next);
        let third = default_rewrite_group(&groups);
        assert_eq!(third["id"], "grp3");
        let rules = vec![json!({"id": "rw1-2"})];
        assert_eq!(unique_rule_id(&rules, 0), "rw1-1");
        assert_eq!(unique_rule_id(&rules, 1), "rw2-1");
    }

    #[::core::prelude::v1::test]
    fn rewrite_problem_keys_map_shared_and_specific_reasons() {
        assert_eq!(
            rewrite_problem_key("invalidHeaderOp"),
            "connections.traffic.rewrite.ruleError.invalidHeaderOp"
        );
        assert_eq!(
            rewrite_problem_key("missingName"),
            "connections.traffic.breakpoint.ruleError.missingName"
        );
        assert_eq!(
            rewrite_problem_key("invalidStatus"),
            "connections.traffic.error.invalidStatus"
        );
    }
}
