//! Rewrite rule groups and local mock responses for the capture proxy.
//!
//! Rules are matched in group order and then rule order. All enabled matching
//! rules apply in that order; the first matching rule with a mock response
//! replaces the upstream response, and later response actions apply on top.
//! Rule editing is separate from the diagnosis rules and is stored under
//! `trafficRewrites`, not `trafficRules`.

use super::breakpoint::{MatchContext, MatchRule, bounded_text, parse_match_rule, valid_token};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most rule groups kept in settings.
pub const MAX_REWRITE_GROUPS: usize = 50;
/// The most rules kept across all groups.
pub const MAX_REWRITE_RULES: usize = 200;
/// The longest delay a rule may request, in milliseconds.
pub const MAX_REWRITE_DELAY_MS: u64 = 30_000;
/// The largest body text accepted for a replacement or mock response.
pub const REWRITE_BODY_LIMIT: usize = 1024 * 1024;
/// The most header operations a rule may carry for one phase.
pub const MAX_HEADER_OPS: usize = 20;
/// The most headers a mock response may carry.
pub const MAX_MOCK_HEADERS: usize = 50;
const MAX_NAME_CHARS: usize = 120;

/// One header change performed by a rule.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeaderOp {
    /// `set`, `add` or `remove`.
    pub op: String,
    pub name: String,
    #[serde(default)]
    pub value: String,
}

/// A locally generated response returned instead of contacting upstream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MockResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Default for MockResponse {
    fn default() -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: String::new(),
        }
    }
}

/// What one rule changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RewriteActions {
    pub request_headers: Vec<HeaderOp>,
    pub response_headers: Vec<HeaderOp>,
    pub response_status: Option<u16>,
    pub response_body: Option<String>,
    pub content_type: Option<String>,
    pub mock: Option<MockResponse>,
    pub delay_ms: u64,
}

impl RewriteActions {
    /// Whether any response side of this rule needs the response buffered.
    pub fn edits_response(&self) -> bool {
        !self.response_headers.is_empty()
            || self.response_status.is_some()
            || self.response_body.is_some()
            || self.content_type.is_some()
    }

    /// Whether this rule needs the response body buffered for replacement.
    pub fn edits_response_body(&self) -> bool {
        self.response_body.is_some()
    }
}

/// One rewrite rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RewriteRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(rename = "match")]
    pub matcher: MatchRule,
    pub actions: RewriteActions,
}

impl Default for RewriteRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            matcher: MatchRule::default(),
            actions: RewriteActions::default(),
        }
    }
}

/// A named group of rules toggled together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RewriteGroup {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub rules: Vec<RewriteRule>,
}

impl Default for RewriteGroup {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            rules: Vec::new(),
        }
    }
}

/// The saved rewrite rule groups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RewriteSet {
    pub groups: Vec<RewriteGroup>,
}

/// One matching rule with its group identity, kept in application order.
#[derive(Clone, Debug)]
pub struct MatchedRewrite {
    pub group_id: String,
    pub group_name: String,
    pub rule: RewriteRule,
}

impl RewriteSet {
    /// Enabled matching rules in group and rule order.
    pub fn matched(&self, ctx: &MatchContext<'_>) -> Vec<MatchedRewrite> {
        let mut matched = Vec::new();
        for group in &self.groups {
            if !group.enabled {
                continue;
            }
            for rule in &group.rules {
                if rule.enabled && rule.matcher.matches(ctx) {
                    matched.push(MatchedRewrite {
                        group_id: group.id.clone(),
                        group_name: group.name.clone(),
                        rule: rule.clone(),
                    });
                }
            }
        }
        matched
    }

    /// Whether any enabled rule has a response body replacement.
    pub fn has_response_edit(rules: &[MatchedRewrite]) -> bool {
        rules
            .iter()
            .any(|entry| entry.rule.actions.edits_response())
    }

    /// The first matching mock response in order.
    pub fn mock(rules: &[MatchedRewrite]) -> Option<(usize, MockResponse)> {
        rules
            .iter()
            .enumerate()
            .find_map(|(index, entry)| entry.rule.actions.mock.clone().map(|mock| (index, mock)))
    }

    /// The total delay requested by matching rules, capped at the maximum.
    pub fn total_delay_ms(rules: &[MatchedRewrite]) -> u64 {
        rules
            .iter()
            .map(|entry| entry.rule.actions.delay_ms)
            .fold(0u64, u64::saturating_add)
            .min(MAX_REWRITE_DELAY_MS)
    }
}

/// One validation problem tied to a group and optionally a rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteError {
    pub group: usize,
    pub rule: Option<usize>,
    pub reason: String,
}

impl RewriteError {
    fn group(group: usize, reason: &str) -> Self {
        Self {
            group,
            rule: None,
            reason: reason.into(),
        }
    }

    fn rule(group: usize, rule: usize, reason: &str) -> Self {
        Self {
            group,
            rule: Some(rule),
            reason: reason.into(),
        }
    }
}

/// One rule's applied identity and effect recorded on a flow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedRule {
    pub id: String,
    pub name: String,
    pub group_id: String,
    pub group_name: String,
    pub changed: bool,
    pub delayed_ms: u64,
}

/// One before/after difference shown in the flow details.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteChange {
    pub field: String,
    pub before: String,
    pub after: String,
}

/// Everything the rewrite rules did to one flow.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteTrace {
    pub applied_rules: Vec<AppliedRule>,
    pub changes: Vec<RewriteChange>,
    pub delayed_ms: u64,
}

impl RewriteTrace {
    pub fn modified(&self) -> bool {
        !self.changes.is_empty()
    }
}

fn parse_header_list(
    value: Option<&Value>,
    group: usize,
    rule: usize,
) -> Result<Vec<HeaderOp>, RewriteError> {
    let items = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidHeaderOp")),
    };
    if items.len() > MAX_HEADER_OPS {
        return Err(RewriteError::rule(group, rule, "tooManyHeaderOps"));
    }
    let mut ops = Vec::new();
    for item in items {
        let Some(item) = item.as_object() else {
            return Err(RewriteError::rule(group, rule, "invalidHeaderOp"));
        };
        let op = match item.get("op").and_then(Value::as_str) {
            Some(op)
                if matches!(
                    op.trim().to_ascii_lowercase().as_str(),
                    "set" | "add" | "remove" | "del" | "delete"
                ) =>
            {
                match op.trim().to_ascii_lowercase().as_str() {
                    "set" => "set",
                    "add" => "add",
                    _ => "remove",
                }
            }
            _ => return Err(RewriteError::rule(group, rule, "invalidHeaderOp")),
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !valid_token(name) {
            return Err(RewriteError::rule(group, rule, "invalidHeaderOp"));
        }
        let value = item
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if value.chars().count() > 8192 || value.contains(['\r', '\n', '\0']) {
            return Err(RewriteError::rule(group, rule, "invalidHeaderOp"));
        }
        ops.push(HeaderOp {
            op: op.to_owned(),
            name: name.to_owned(),
            value,
        });
    }
    Ok(ops)
}

fn parse_mock(
    value: Option<&Value>,
    group: usize,
    rule: usize,
) -> Result<Option<MockResponse>, RewriteError> {
    let object = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(object)) => object,
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidMock")),
    };
    let status = match object.get("status") {
        None | Some(Value::Null) => 200,
        Some(value) => value
            .as_u64()
            .filter(|status| (100..=599).contains(status))
            .ok_or_else(|| RewriteError::rule(group, rule, "invalidMock"))?
            as u16,
    };
    let headers = match object.get("headers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > MAX_MOCK_HEADERS {
                return Err(RewriteError::rule(group, rule, "invalidMock"));
            }
            let mut headers = Vec::new();
            for item in items {
                let (name, value) = match item {
                    Value::Array(pair) if pair.len() == 2 => {
                        let name = pair[0].as_str().unwrap_or("");
                        let value = pair[1].as_str().unwrap_or("");
                        (name, value)
                    }
                    Value::Object(object) => (
                        object.get("name").and_then(Value::as_str).unwrap_or(""),
                        object.get("value").and_then(Value::as_str).unwrap_or(""),
                    ),
                    _ => return Err(RewriteError::rule(group, rule, "invalidMock")),
                };
                let name = name.trim();
                let value = value.trim();
                if !valid_token(name)
                    || value.chars().count() > 8192
                    || value.contains(['\r', '\n', '\0'])
                {
                    return Err(RewriteError::rule(group, rule, "invalidMock"));
                }
                headers.push((name.to_owned(), value.to_owned()));
            }
            headers
        }
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidMock")),
    };
    let body = match object.get("body") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) if text.len() <= REWRITE_BODY_LIMIT && !text.contains('\0') => {
            text.clone()
        }
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidMock")),
    };
    Ok(Some(MockResponse {
        status,
        headers,
        body,
    }))
}

fn parse_actions(
    value: Option<&Value>,
    group: usize,
    rule: usize,
) -> Result<RewriteActions, RewriteError> {
    let object = match value {
        None | Some(Value::Null) => return Ok(RewriteActions::default()),
        Some(Value::Object(object)) => object,
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidActions")),
    };
    let request_headers = parse_header_list(object.get("requestHeaders"), group, rule)?;
    let response_headers = parse_header_list(object.get("responseHeaders"), group, rule)?;
    let response_status = match object.get("responseStatus") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .filter(|status| (100..=599).contains(status))
                .ok_or_else(|| RewriteError::rule(group, rule, "invalidResponseStatus"))?
                as u16,
        ),
    };
    let response_body = match object.get("responseBody") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.len() <= REWRITE_BODY_LIMIT && !text.contains('\0') => {
            Some(text.clone())
        }
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidResponseBody")),
    };
    let content_type = match object.get("contentType") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() || text.chars().count() > 256 || text.contains(['\r', '\n']) {
                return Err(RewriteError::rule(group, rule, "invalidContentType"));
            }
            Some(text.to_owned())
        }
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidContentType")),
    };
    let mock = parse_mock(object.get("mock"), group, rule)?;
    let delay_ms = match object.get("delayMs") {
        None | Some(Value::Null) => 0,
        Some(value) => value
            .as_u64()
            .filter(|delay| *delay <= MAX_REWRITE_DELAY_MS)
            .ok_or_else(|| RewriteError::rule(group, rule, "invalidDelay"))?,
    };
    Ok(RewriteActions {
        request_headers,
        response_headers,
        response_status,
        response_body,
        content_type,
        mock,
        delay_ms,
    })
}

fn parse_rule(
    value: &Value,
    group: usize,
    rule: usize,
    next_id: usize,
) -> Result<RewriteRule, RewriteError> {
    let object = value
        .as_object()
        .ok_or_else(|| RewriteError::rule(group, rule, "notObject"))?;
    let name = bounded_text(object.get("name"), MAX_NAME_CHARS)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| RewriteError::rule(group, rule, "missingName"))?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| valid_token(id))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("rw{next_id}"));
    let enabled = match object.get("enabled") {
        None => true,
        Some(Value::Bool(enabled)) => *enabled,
        Some(_) => return Err(RewriteError::rule(group, rule, "invalidEnabled")),
    };
    let matcher = parse_match_rule(object.get("match"))
        .map_err(|reason| RewriteError::rule(group, rule, reason))?;
    let actions = parse_actions(object.get("actions"), group, rule)?;
    Ok(RewriteRule {
        id,
        name,
        enabled,
        matcher,
        actions,
    })
}

/// Parses saved rewrite groups. Invalid groups or rules are reported with
/// their positions so the editor can show the reason before saving.
pub fn parse_rewrites(raw: &[Value]) -> (RewriteSet, Vec<RewriteError>) {
    let mut groups = Vec::new();
    let mut errors = Vec::new();
    let mut total_rules = 0usize;
    for (group_index, value) in raw.iter().enumerate() {
        if groups.len() >= MAX_REWRITE_GROUPS {
            errors.push(RewriteError::group(group_index, "tooManyGroups"));
            continue;
        }
        let Some(object) = value.as_object() else {
            errors.push(RewriteError::group(group_index, "notObject"));
            continue;
        };
        let name = match bounded_text(object.get("name"), MAX_NAME_CHARS)
            .filter(|name| !name.is_empty())
        {
            Some(name) => name,
            None => {
                errors.push(RewriteError::group(group_index, "missingName"));
                continue;
            }
        };
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| valid_token(id))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("grp{}", group_index + 1));
        let enabled = match object.get("enabled") {
            None => true,
            Some(Value::Bool(enabled)) => *enabled,
            Some(_) => {
                errors.push(RewriteError::group(group_index, "invalidEnabled"));
                continue;
            }
        };
        let raw_rules = match object.get("rules") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(rules)) => rules.clone(),
            Some(_) => {
                errors.push(RewriteError::group(group_index, "invalidRuleList"));
                continue;
            }
        };
        let mut rules = Vec::new();
        for (rule_index, raw_rule) in raw_rules.iter().enumerate() {
            if total_rules >= MAX_REWRITE_RULES {
                errors.push(RewriteError::rule(group_index, rule_index, "tooManyRules"));
                continue;
            }
            match parse_rule(raw_rule, group_index, rule_index, total_rules + 1) {
                Ok(rule) => {
                    rules.push(rule);
                    total_rules += 1;
                }
                Err(error) => errors.push(error),
            }
        }
        groups.push(RewriteGroup {
            id,
            name,
            enabled,
            rules,
        });
    }
    (RewriteSet { groups }, errors)
}

/// Applies header operations in order. Returns whether the header list
/// changed.
pub fn apply_header_ops(headers: &mut Vec<(String, String)>, ops: &[HeaderOp]) -> bool {
    let before = headers.clone();
    for op in ops {
        match op.op.as_str() {
            "set" => {
                headers.retain(|(name, _)| !name.eq_ignore_ascii_case(&op.name));
                headers.push((op.name.clone(), op.value.clone()));
            }
            "add" => headers.push((op.name.clone(), op.value.clone())),
            "remove" => headers.retain(|(name, _)| !name.eq_ignore_ascii_case(&op.name)),
            _ => {}
        }
    }
    *headers != before
}

/// Sets a single header value, replacing every existing value of that name.
pub fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) -> bool {
    let before = headers.clone();
    headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
    headers.push((name.to_owned(), value.to_owned()));
    *headers != before
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Records the header names whose combined values differ between `before` and
/// `after`, capped to keep the trace small.
pub fn record_header_changes(
    field: &str,
    before: &[(String, String)],
    after: &[(String, String)],
    changes: &mut Vec<RewriteChange>,
    limit: usize,
) {
    use std::collections::BTreeMap;
    let collect = |headers: &[(String, String)]| {
        let mut map: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
        for (name, value) in headers {
            let key = name.to_ascii_lowercase();
            let entry = map.entry(key).or_insert_with(|| (name.clone(), Vec::new()));
            entry.1.push(value.clone());
        }
        map
    };
    let before_map = collect(before);
    let after_map = collect(after);
    let mut keys: Vec<String> = before_map.keys().chain(after_map.keys()).cloned().collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let show = |entry: Option<&(String, Vec<String>)>| match entry {
            Some((name, values)) => clip(&format!("{name}: {}", values.join(", ")), 512),
            None => String::new(),
        };
        let left = show(before_map.get(&key));
        let right = show(after_map.get(&key));
        if left != right {
            changes.push(RewriteChange {
                field: field.into(),
                before: left,
                after: right,
            });
            if changes.len() >= limit {
                break;
            }
        }
    }
}

/// Records a body or status change with bounded previews.
pub fn record_change(
    field: &str,
    before: &str,
    after: &str,
    changes: &mut Vec<RewriteChange>,
    limit: usize,
) {
    if before == after || changes.len() >= limit {
        return;
    }
    changes.push(RewriteChange {
        field: field.into(),
        before: clip(before, 2048),
        after: clip(after, 2048),
    });
}

/// The most change rows kept in a trace.
pub const MAX_REWRITE_CHANGES: usize = 40;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx<'a>(
        host: &'a str,
        method: &'a str,
        path: &'a str,
        headers: &'a [(String, String)],
    ) -> MatchContext<'a> {
        MatchContext {
            host,
            method,
            path,
            headers,
        }
    }

    #[test]
    fn parses_groups_rules_actions_and_mock() {
        let raw = vec![json!({
            "id": "g1",
            "name": "API",
            "enabled": true,
            "rules": [{
                "id": "r1",
                "name": "mock health",
                "match": {"host": "api.example.com", "method": "GET", "path": "/health", "pathMatch": "exact"},
                "actions": {
                    "requestHeaders": [{"op": "set", "name": "X-Debug", "value": "1"}],
                    "responseHeaders": [{"op": "add", "name": "X-Mock", "value": "yes"}],
                    "responseStatus": 201,
                    "responseBody": "ok",
                    "contentType": "text/plain",
                    "mock": {"status": 200, "headers": [["Content-Type", "application/json"]], "body": "{}"},
                    "delayMs": 25
                }
            }]
        })];
        let (set, errors) = parse_rewrites(&raw);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(set.groups.len(), 1);
        let rule = &set.groups[0].rules[0];
        assert_eq!(rule.id, "r1");
        assert_eq!(rule.actions.request_headers[0].op, "set");
        assert_eq!(rule.actions.response_status, Some(201));
        assert_eq!(rule.actions.response_body.as_deref(), Some("ok"));
        assert_eq!(rule.actions.content_type.as_deref(), Some("text/plain"));
        assert_eq!(rule.actions.delay_ms, 25);
        let mock = rule.actions.mock.as_ref().unwrap();
        assert_eq!(mock.status, 200);
        assert_eq!(
            mock.headers[0],
            ("Content-Type".into(), "application/json".into())
        );
        assert_eq!(mock.body, "{}");
        let headers = vec![("X-Test".to_owned(), "yes".to_owned())];
        let context = ctx("api.example.com", "GET", "/health", &headers);
        assert_eq!(set.matched(&context).len(), 1);
        assert_eq!(set.matched(&context)[0].rule.name, "mock health");
        assert_eq!(RewriteSet::total_delay_ms(&set.matched(&context)), 25);
        assert!(RewriteSet::mock(&set.matched(&context)).is_some());
    }

    #[test]
    fn match_priority_follows_group_and_rule_order_and_respects_toggles() {
        let raw = vec![
            json!({
                "name": "first", "enabled": false,
                "rules": [{"name": "disabled group", "match": {"path": "/a"}}]
            }),
            json!({
                "name": "second",
                "rules": [
                    {"name": "r1", "match": {"host": "example.test", "path": "/a", "pathMatch": "prefix"}},
                    {"name": "r2", "enabled": false, "match": {"path": "/a"}},
                    {"name": "r3", "match": {"path": "/a", "pathMatch": "exact"}, "actions": {"mock": {"body": "three"}}},
                    {"name": "r4", "match": {"headers": [{"name": "X-A", "value": "1"}]}, "actions": {"mock": {"body": "four"}}}
                ]
            }),
        ];
        let (set, errors) = parse_rewrites(&raw);
        assert!(errors.is_empty());
        let headers = vec![("x-a".to_owned(), "1".to_owned())];
        let context = ctx("example.test", "GET", "/a", &headers);
        let matched = set.matched(&context);
        let names: Vec<&str> = matched
            .iter()
            .map(|entry| entry.rule.name.as_str())
            .collect();
        assert_eq!(names, vec!["r1", "r3", "r4"]);
        let (index, mock) = RewriteSet::mock(&matched).unwrap();
        assert_eq!(index, 1);
        assert_eq!(mock.body, "three");
        let toggle = parse_rewrites(&[json!({
            "name": "disabled", "rules": [{"name": "x", "match": {"path": "/a"}}]
        })]);
        assert!(toggle.1.is_empty());
        let toggled = parse_rewrites(&[json!({
            "name": "off", "enabled": false,
            "rules": [{"name": "x", "match": {"path": "/a"}}]
        })]);
        assert!(toggled.0.matched(&context).is_empty());
    }

    #[test]
    fn header_ops_set_add_and_remove_keep_multiple_values() {
        let mut headers = vec![
            ("Content-Type".to_owned(), "text/plain".to_owned()),
            ("Set-Cookie".to_owned(), "a=1".to_owned()),
            ("Set-Cookie".to_owned(), "b=2".to_owned()),
        ];
        let ops = vec![
            HeaderOp {
                op: "set".into(),
                name: "Content-Type".into(),
                value: "application/json".into(),
            },
            HeaderOp {
                op: "add".into(),
                name: "X-Added".into(),
                value: "one".into(),
            },
            HeaderOp {
                op: "add".into(),
                name: "X-Added".into(),
                value: "two".into(),
            },
            HeaderOp {
                op: "remove".into(),
                name: "Set-Cookie".into(),
                value: String::new(),
            },
        ];
        assert!(apply_header_ops(&mut headers, &ops));
        assert_eq!(
            headers,
            vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Added".into(), "one".into()),
                ("X-Added".into(), "two".into()),
            ]
        );
        let mut changes = Vec::new();
        record_header_changes("responseHeaders", &[], &headers, &mut changes, 10);
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .any(|change| change.after.contains("X-Added: one, two"))
        );
        assert!(!apply_header_ops(
            &mut headers,
            &[HeaderOp {
                op: "remove".into(),
                name: "X-Missing".into(),
                value: String::new(),
            }]
        ));
    }

    #[test]
    fn errors_identify_group_rule_and_reason() {
        let raw = vec![
            json!("bad group"),
            json!({"name": "G", "rules": [
                {"name": "bad status", "actions": {"responseStatus": 99}},
                {"name": "bad op", "actions": {"requestHeaders": [{"op": "swap", "name": "X-A"}]}},
                {"name": "bad delay", "actions": {"delayMs": 30001}},
                {"name": "bad header", "match": {"headers": [{"name": "Bad Name"}]}},
                {"actions": {"mock": {"status": 200}}}
            ]}),
            json!({"name": "Too many", "enabled": "yes"}),
        ];
        let (set, errors) = parse_rewrites(&raw);
        assert_eq!(set.groups.len(), 1);
        assert_eq!(set.groups[0].rules.len(), 0);
        let summary: Vec<(usize, Option<usize>, &str)> = errors
            .iter()
            .map(|error| (error.group, error.rule, error.reason.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (0, None, "notObject"),
                (1, Some(0), "invalidResponseStatus"),
                (1, Some(1), "invalidHeaderOp"),
                (1, Some(2), "invalidDelay"),
                (1, Some(3), "invalidHeaderCondition"),
                (1, Some(4), "missingName"),
                (2, None, "invalidEnabled"),
            ]
        );
    }

    #[test]
    fn rejects_oversized_mock_body_and_nested_errors_use_typed_limits() {
        let raw = vec![json!({
            "name": "G",
            "rules": [{
                "name": "big mock",
                "actions": {"mock": {"body": "x".repeat(REWRITE_BODY_LIMIT + 1)}}
            }]
        })];
        let (_, errors) = parse_rewrites(&raw);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].reason, "invalidMock");
        let raw = vec![json!({
            "name": "G",
            "rules": [{"name": "x", "actions": {"responseBody": "y".repeat(REWRITE_BODY_LIMIT + 1)}}]
        })];
        let (_, errors) = parse_rewrites(&raw);
        assert_eq!(errors[0].reason, "invalidResponseBody");
    }
}
