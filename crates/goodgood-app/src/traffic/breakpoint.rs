//! Breakpoint rules and their matching. A breakpoint rule holds one request or
//! response phase of a matching HTTP flow until the user resumes it with edits
//! or aborts it. Matching is pure so the interface can validate and preview
//! rules without starting the proxy.

use super::diagnosis::RuleError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most breakpoint rules accepted in settings.
pub const MAX_BREAKPOINT_RULES: usize = 100;
/// The most flows held at breakpoints at once. Further matching flows continue
/// without waiting so connections cannot pile up without bound.
pub const MAX_PENDING_BREAKPOINTS: usize = 16;
/// How long a flow waits at a breakpoint before it continues unchanged.
pub const DEFAULT_BREAKPOINT_TIMEOUT_MS: u64 = 60_000;
/// Bounds for the wait time, in milliseconds.
pub const MIN_BREAKPOINT_TIMEOUT_MS: u64 = 100;
pub const MAX_BREAKPOINT_TIMEOUT_MS: u64 = 600_000;
/// The largest decoded body text accepted for editing at a breakpoint.
pub const BREAKPOINT_BODY_LIMIT: usize = 1024 * 1024;
/// The longest abort response body kept in a rule.
pub const MAX_ABORT_BODY_BYTES: usize = 64 * 1024;
const MAX_RULES_CHARS: usize = 200;
const MAX_HEADER_CONDITIONS: usize = 10;

/// One request header condition: a missing value matches any value under the
/// name, and `*`/`?` in a value match any text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HeaderCondition {
    pub name: String,
    pub value: String,
}

/// How a host, method, path and request headers are matched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MatchRule {
    pub host: String,
    /// `exact` or `wildcard` (`*` and `?`).
    pub host_match: String,
    pub method: String,
    pub path: String,
    /// `prefix`, `exact`, `wildcard` or `regex`.
    pub path_match: String,
    pub headers: Vec<HeaderCondition>,
}

impl Default for MatchRule {
    fn default() -> Self {
        Self {
            host: String::new(),
            host_match: "exact".into(),
            method: String::new(),
            path: String::new(),
            path_match: "prefix".into(),
            headers: Vec::new(),
        }
    }
}

/// One breakpoint rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BreakpointRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// `request` or `response`.
    pub phase: String,
    #[serde(rename = "match")]
    pub matcher: MatchRule,
    /// Status returned to the client when the user aborts the flow.
    pub abort_status: u16,
    /// Text body returned to the client when the user aborts the flow.
    pub abort_body: String,
}

impl Default for BreakpointRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            phase: "request".into(),
            matcher: MatchRule::default(),
            abort_status: 502,
            abort_body: String::new(),
        }
    }
}

/// The request metadata a rule matches against.
pub struct MatchContext<'a> {
    pub host: &'a str,
    pub method: &'a str,
    /// The request path without its query string.
    pub path: &'a str,
    pub headers: &'a [(String, String)],
}

/// Whether `text` contains any glob wildcard.
pub fn has_wildcard(text: &str) -> bool {
    text.contains('*') || text.contains('?')
}

/// Matches `text` against a glob pattern with `*` (any sequence) and `?` (one
/// character). With `ignore_case` the comparison folds ASCII case.
pub fn wildcard_match(pattern: &str, text: &str, ignore_case: bool) -> bool {
    let pattern = if ignore_case {
        pattern.to_ascii_lowercase()
    } else {
        pattern.to_owned()
    };
    let text = if ignore_case {
        text.to_ascii_lowercase()
    } else {
        text.to_owned()
    };
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < text.len() {
        if pi < pattern.len() && (pattern[pi] == '?' || pattern[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(index) = star {
            pi = index + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// Whether `text` is a non-empty HTTP token such as a method or header name.
pub fn valid_token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

impl MatchRule {
    /// Whether this rule matches the request described by `ctx`.
    pub fn matches(&self, ctx: &MatchContext<'_>) -> bool {
        if !self.host.trim().is_empty() {
            let pattern = self.host.trim();
            let matched = match self.host_match.as_str() {
                "wildcard" => wildcard_match(pattern, ctx.host, true),
                _ => pattern.eq_ignore_ascii_case(ctx.host),
            };
            if !matched {
                return false;
            }
        }
        if !self.method.trim().is_empty() && !self.method.trim().eq_ignore_ascii_case(ctx.method) {
            return false;
        }
        if !self.path.is_empty() {
            let pattern = self.path.trim();
            let matched = match self.path_match.as_str() {
                "exact" => ctx.path == pattern,
                "wildcard" => wildcard_match(pattern, ctx.path, false),
                "regex" => self
                    .compiled_path()
                    .is_some_and(|regex| regex.is_match(ctx.path)),
                _ => ctx.path.starts_with(pattern),
            };
            if !matched {
                return false;
            }
        }
        self.headers.iter().all(|condition| {
            let value = condition.value.trim();
            ctx.headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case(condition.name.trim()))
                .any(|(_, actual)| {
                    if value.is_empty() {
                        true
                    } else if has_wildcard(value) {
                        wildcard_match(value, actual, false)
                    } else {
                        actual == value
                    }
                })
        })
    }

    fn compiled_path(&self) -> Option<PathRegex> {
        PathRegex::new(self.path.trim()).ok()
    }
}

/// A compiled path regular expression. Regex support lives behind a small
/// wrapper so a malformed pattern becomes a validation error rather than a
/// panic.
pub struct PathRegex(regex::Regex);

impl PathRegex {
    pub fn new(pattern: &str) -> Result<Self, ()> {
        if pattern.len() > 512 {
            return Err(());
        }
        regex::Regex::new(pattern).map(PathRegex).map_err(|_| ())
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.0.is_match(text)
    }
}

impl BreakpointRule {
    /// Whether this enabled rule applies to `phase` for the request in `ctx`.
    pub fn matches(&self, ctx: &MatchContext<'_>, phase: &str) -> bool {
        self.enabled && self.phase == phase && self.matcher.matches(ctx)
    }
}

/// Trims and length-checks a text value.
pub fn bounded_text(value: Option<&Value>, max: usize) -> Option<String> {
    let text = value?.as_str()?.trim();
    (text.chars().count() <= max).then(|| text.to_owned())
}

fn parse_rule(value: &Value, index: usize) -> Result<BreakpointRule, &'static str> {
    let object = value.as_object().ok_or("notObject")?;
    let name = bounded_text(object.get("name"), MAX_RULES_CHARS)
        .filter(|name| !name.is_empty())
        .ok_or("missingName")?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| valid_token(id))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("bp{}", index + 1));
    let enabled = match object.get("enabled") {
        None => true,
        Some(Value::Bool(enabled)) => *enabled,
        Some(_) => return Err("invalidEnabled"),
    };
    let phase = match object.get("phase").and_then(Value::as_str) {
        None | Some("") => "request".to_owned(),
        Some(phase @ ("request" | "response")) => phase.to_owned(),
        Some(_) => return Err("invalidPhase"),
    };
    let matcher = match object.get("match") {
        None | Some(Value::Null) => MatchRule::default(),
        Some(Value::Object(matcher)) => {
            let host = matcher
                .get("host")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if host.chars().count() > 253 || host.contains('\r') || host.contains('\n') {
                return Err("invalidValue");
            }
            let host_match = match matcher.get("hostMatch").and_then(Value::as_str) {
                None | Some("") | Some("exact") => "exact",
                Some("wildcard") => "wildcard",
                Some(_) => return Err("invalidHostMatch"),
            }
            .to_owned();
            if host_match == "wildcard" && !host.is_empty() && !has_wildcard(&host) {
                return Err("invalidValue");
            }
            let method = matcher
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if !method.is_empty() && !valid_token(&method) {
                return Err("invalidMethod");
            }
            let path = matcher
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if path.chars().count() > 2048 || path.contains('\r') || path.contains('\n') {
                return Err("invalidValue");
            }
            let path_match = match matcher.get("pathMatch").and_then(Value::as_str) {
                None | Some("") | Some("prefix") => "prefix",
                Some("exact") => "exact",
                Some("wildcard") => "wildcard",
                Some("regex") => "regex",
                Some(_) => return Err("invalidPathMatch"),
            }
            .to_owned();
            if path_match == "regex" && !path.is_empty() && PathRegex::new(&path).is_err() {
                return Err("invalidRegex");
            }
            let headers = match matcher.get("headers") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => {
                    if items.len() > MAX_HEADER_CONDITIONS {
                        return Err("tooManyConditions");
                    }
                    let mut headers = Vec::new();
                    for item in items {
                        let Some(item) = item.as_object() else {
                            return Err("invalidHeaderCondition");
                        };
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        if !valid_token(name) {
                            return Err("invalidHeaderCondition");
                        }
                        let value = item
                            .get("value")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if value.chars().count() > 1024
                            || value.contains('\r')
                            || value.contains('\n')
                        {
                            return Err("invalidHeaderCondition");
                        }
                        headers.push(HeaderCondition {
                            name: name.to_ascii_lowercase(),
                            value: value.to_owned(),
                        });
                    }
                    headers
                }
                Some(_) => return Err("invalidHeaderCondition"),
            };
            MatchRule {
                host,
                host_match,
                method,
                path,
                path_match,
                headers,
            }
        }
        Some(_) => return Err("invalidMatch"),
    };
    let abort_status = match object.get("abortStatus") {
        None | Some(Value::Null) => 502,
        Some(value) => value
            .as_u64()
            .filter(|status| (400..=599).contains(status))
            .ok_or("invalidAbortStatus")? as u16,
    };
    let abort_body = match object.get("abortBody") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) if text.len() <= MAX_ABORT_BODY_BYTES && !text.contains('\0') => {
            text.clone()
        }
        Some(_) => return Err("invalidAbortBody"),
    };
    Ok(BreakpointRule {
        id,
        name,
        enabled,
        phase,
        matcher,
        abort_status,
        abort_body,
    })
}

/// Parses saved breakpoint rules. Invalid entries are skipped and reported
/// with their index so the interface can show the reason before saving.
pub fn parse_breakpoints(raw: &[Value]) -> (Vec<BreakpointRule>, Vec<RuleError>) {
    let mut rules = Vec::new();
    let mut errors = Vec::new();
    for (index, value) in raw.iter().enumerate() {
        if rules.len() >= MAX_BREAKPOINT_RULES {
            errors.push(RuleError {
                index,
                reason: "tooManyRules".into(),
            });
            continue;
        }
        match parse_rule(value, index) {
            Ok(rule) => rules.push(rule),
            Err(reason) => errors.push(RuleError {
                index,
                reason: reason.into(),
            }),
        }
    }
    (rules, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn context<'a>(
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
    fn wildcard_matches_sequences_questions_and_literal_text() {
        assert!(wildcard_match("*", "anything", false));
        assert!(wildcard_match("*.example.com", "api.example.com", true));
        assert!(wildcard_match("*.example.com", "example.com", true) == false);
        assert!(wildcard_match("/api/v?/items", "/api/v1/items", false));
        assert!(!wildcard_match("/api/v?/items", "/api/v10/items", false));
        assert!(wildcard_match("a*b*c", "axxbyyc", false));
        assert!(!wildcard_match("a*b*c", "axxbyy", false));
        assert!(wildcard_match("", "", false));
    }

    #[test]
    fn match_rule_checks_host_method_path_and_headers() {
        let headers = vec![
            ("X-Test".to_owned(), "alpha".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let ctx = context("api.example.com", "POST", "/v1/items", &headers);
        let rule = MatchRule {
            host: "*.example.com".into(),
            host_match: "wildcard".into(),
            method: "post".into(),
            path: "/v1".into(),
            path_match: "prefix".into(),
            headers: vec![HeaderCondition {
                name: "x-test".into(),
                value: "alpha".into(),
            }],
        };
        assert!(rule.matches(&ctx));
        let mut wrong_method = rule.clone();
        wrong_method.method = "GET".into();
        assert!(!wrong_method.matches(&ctx));
        let mut wrong_path = rule.clone();
        wrong_path.path = "/v2".into();
        assert!(!wrong_path.matches(&ctx));
        let mut wildcard_header = rule.clone();
        wildcard_header.headers[0].value = "al*".into();
        assert!(wildcard_header.matches(&ctx));
        let mut missing_header = rule.clone();
        missing_header.headers.push(HeaderCondition {
            name: "X-Missing".into(),
            value: String::new(),
        });
        assert!(!missing_header.matches(&ctx));
        let mut present_header = rule.clone();
        present_header.headers[0].value = String::new();
        assert!(present_header.matches(&ctx));
        let regex = MatchRule {
            host: String::new(),
            host_match: "exact".into(),
            method: String::new(),
            path: r"^/v\d+/items$".into(),
            path_match: "regex".into(),
            headers: Vec::new(),
        };
        assert!(regex.matches(&ctx));
        assert!(!regex.matches(&context("x", "GET", "/v1/other", &headers)));
        let exact = MatchRule {
            path: "/v1/items".into(),
            path_match: "exact".into(),
            ..MatchRule::default()
        };
        assert!(exact.matches(&ctx));
        assert!(!exact.matches(&context("x", "GET", "/v1/items/2", &headers)));
    }

    #[test]
    fn parse_reports_errors_and_keeps_valid_rules() {
        let raw = vec![
            json!({
                "name": "API request",
                "phase": "request",
                "match": {"host": "api.example.com", "method": "POST", "path": "/v1"},
                "abortStatus": 503,
                "abortBody": "stopped"
            }),
            json!({"id": "disabled", "name": "Off", "enabled": false, "phase": "response"}),
            json!({"name": "Bad phase", "phase": "middle"}),
            json!({"name": "Bad regex", "match": {"path": "([", "pathMatch": "regex"}}),
            json!({"phase": "request"}),
            json!("not an object"),
        ];
        let (rules, errors) = parse_breakpoints(&raw);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].id, "bp1");
        assert_eq!(rules[0].abort_status, 503);
        assert_eq!(rules[0].abort_body, "stopped");
        assert!(!rules[1].enabled);
        assert_eq!(errors.len(), 4);
        assert_eq!(errors[0].index, 2);
        assert_eq!(errors[0].reason, "invalidPhase");
        assert_eq!(errors[1].reason, "invalidRegex");
        assert_eq!(errors[2].reason, "missingName");
        assert_eq!(errors[3].reason, "notObject");
        let ctx = context("api.example.com", "POST", "/v1/items", &[]);
        assert!(rules[0].matches(&ctx, "request"));
        assert!(!rules[0].matches(&ctx, "response"));
        assert!(!rules[1].matches(&ctx, "response"));
    }

    #[test]
    fn parse_rejects_invalid_values_and_caps_list() {
        let raw = vec![
            json!({"name": "a", "enabled": "yes"}),
            json!({"name": "b", "match": {"host": "a.*", "hostMatch": "wildcard"}, "abortStatus": 200}),
            json!({"name": "c", "match": {"headers": [{"name": "Bad Header", "value": "x"}]}}),
            json!({"name": "d", "match": {"path": "/x", "pathMatch": "glob"}}),
            json!({"name": "e", "abortBody": "a\0b"}),
        ];
        let (_, errors) = parse_breakpoints(&raw);
        let reasons: Vec<&str> = errors.iter().map(|error| error.reason.as_str()).collect();
        assert_eq!(
            reasons,
            vec![
                "invalidEnabled",
                "invalidAbortStatus",
                "invalidHeaderCondition",
                "invalidPathMatch",
                "invalidAbortBody"
            ]
        );
        let many: Vec<Value> = (0..MAX_BREAKPOINT_RULES + 2)
            .map(|index| json!({"name": format!("rule {index}")}))
            .collect();
        let (rules, errors) = parse_breakpoints(&many);
        assert_eq!(rules.len(), MAX_BREAKPOINT_RULES);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].reason, "tooManyRules");
    }
}
