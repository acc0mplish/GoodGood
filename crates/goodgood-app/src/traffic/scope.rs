//! Capture scope and TLS bypass host rules for the traffic proxy.
//!
//! Hosts are matched by exact name or by a `*.example.com` wildcard. Bypass
//! wins over the target list: a host named in both is tunneled without TLS
//! interception.

use serde::{Deserialize, Serialize};

/// The largest number of hosts kept in either list.
pub const MAX_HOSTS: usize = 200;

/// Which hosts the proxy decrypts and records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ScopeMode {
    /// Every host is captured unless it is in the bypass list.
    #[default]
    All,
    /// Only hosts matching the target list are captured.
    Targeted,
}

impl ScopeMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Targeted => "targeted",
        }
    }
}

impl From<String> for ScopeMode {
    fn from(value: String) -> Self {
        if value.eq_ignore_ascii_case("targeted") {
            Self::Targeted
        } else {
            Self::All
        }
    }
}

impl From<ScopeMode> for String {
    fn from(mode: ScopeMode) -> Self {
        mode.key().to_owned()
    }
}

/// How one CONNECT or HTTP host is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostAction {
    /// Decrypt TLS (for HTTPS) and record the exchange.
    Capture,
    /// Listed in the bypass hosts: tunnel without decrypting.
    Bypass,
    /// Outside the targeted capture list: tunnel without decrypting.
    OutOfScope,
}

/// The capture scope configuration read by the proxy for each new request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureScope {
    pub mode: ScopeMode,
    pub target_hosts: Vec<String>,
    pub bypass_hosts: Vec<String>,
}

/// Normalizes one host pattern: lowercase, trimmed, without duplicates.
/// Exact hosts and `*.example.com` wildcards are accepted; anything else
/// (schemes, ports, spaces, empty labels) is rejected.
pub fn normalize_host_pattern(input: &str) -> Option<String> {
    let value = input.trim().trim_end_matches('.').to_ascii_lowercase();
    if value.is_empty() || value.len() > 253 {
        return None;
    }
    let host = value.strip_prefix("*.").unwrap_or(&value);
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains('*')
        || host.contains('/')
        || host.contains(':')
        || host.contains('?')
        || host.contains('#')
        || host.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(value)
}

/// Normalizes a list of host patterns, dropping invalid entries and
/// duplicates while keeping input order. At most [`MAX_HOSTS`] are kept.
pub fn normalize_hosts<I, S>(hosts: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = std::collections::BTreeSet::new();
    hosts
        .into_iter()
        .filter_map(|host| normalize_host_pattern(host.as_ref()))
        .filter(|host| seen.insert(host.clone()))
        .take(MAX_HOSTS)
        .collect()
}

/// Whether `host` matches one normalized pattern.
pub fn host_matches(host: &str, pattern: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        host.len() > suffix.len()
            && host.ends_with(suffix)
            && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
    } else {
        host == pattern
    }
}

fn list_matches(host: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| host_matches(host, pattern))
}

/// Classifies a host for a new connection or request. Bypass wins over the
/// target list, so a host in both lists is tunneled.
pub fn classify(scope: &CaptureScope, host: &str) -> HostAction {
    if list_matches(host, &scope.bypass_hosts) {
        return HostAction::Bypass;
    }
    if scope.mode == ScopeMode::Targeted && !list_matches(host, &scope.target_hosts) {
        return HostAction::OutOfScope;
    }
    HostAction::Capture
}

/// Hosts named in both lists, normalized. These are tunneled because bypass
/// takes precedence.
pub fn overlapping_hosts(scope: &CaptureScope) -> Vec<String> {
    let mut overlaps: Vec<String> = scope
        .bypass_hosts
        .iter()
        .filter(|bypass| {
            scope.target_hosts.iter().any(|target| {
                target == *bypass
                    || (bypass.starts_with("*.") && host_matches(target, bypass))
                    || (target.starts_with("*.") && host_matches(bypass, target))
            })
        })
        .cloned()
        .collect();
    overlaps.sort();
    overlaps.dedup();
    overlaps
}

/// Parses host lists typed as one text value: entries separated by commas,
/// semicolons or whitespace (one per line is the same as whitespace).
pub fn parse_hosts(text: &str) -> Vec<String> {
    normalize_hosts(
        text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|part| !part.trim().is_empty()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(mode: ScopeMode, targets: &[&str], bypass: &[&str]) -> CaptureScope {
        CaptureScope {
            mode,
            target_hosts: normalize_hosts(targets.iter().copied()),
            bypass_hosts: normalize_hosts(bypass.iter().copied()),
        }
    }

    #[test]
    fn exact_and_wildcard_patterns_match() {
        assert!(host_matches("api.example.com", "api.example.com"));
        assert!(host_matches("API.Example.COM.", "api.example.com"));
        assert!(host_matches("api.example.com", "*.example.com"));
        assert!(host_matches("a.b.example.com", "*.example.com"));
        assert!(!host_matches("example.com", "*.example.com"));
        assert!(!host_matches("badexample.com", "*.example.com"));
        assert!(!host_matches("api.example.org", "api.example.com"));
        assert!(!host_matches("", "*.example.com"));
    }

    #[test]
    fn host_patterns_accept_exact_and_wildcard_only() {
        assert_eq!(
            normalize_host_pattern(" API.Example.com "),
            Some("api.example.com".into())
        );
        assert_eq!(
            normalize_host_pattern("*.Example.com"),
            Some("*.example.com".into())
        );
        assert_eq!(
            normalize_host_pattern("example.com."),
            Some("example.com".into())
        );
        for bad in [
            "",
            "*",
            "*.",
            "a*b.com",
            "https://example.com",
            "example.com:443",
            "a/b",
            "two words",
        ] {
            assert_eq!(normalize_host_pattern(bad), None, "{bad}");
        }
        assert_eq!(
            normalize_hosts(["b.com", "a.com", "B.com", "bad host", "*.c.com"]),
            vec!["b.com", "a.com", "*.c.com"]
        );
        assert_eq!(
            parse_hosts(" a.com, *.b.com\nc.com; d.com "),
            vec!["a.com", "*.b.com", "c.com", "d.com"]
        );
    }

    #[test]
    fn bypass_wins_over_the_target_list() {
        let all = scope(ScopeMode::All, &["api.example.com"], &["*.pinned.test"]);
        assert_eq!(classify(&all, "api.example.com"), HostAction::Capture);
        assert_eq!(classify(&all, "login.pinned.test"), HostAction::Bypass);
        let targeted = scope(
            ScopeMode::Targeted,
            &["api.example.com", "*.app.test"],
            &["auth.app.test"],
        );
        assert_eq!(classify(&targeted, "api.example.com"), HostAction::Capture);
        assert_eq!(
            classify(&targeted, "other.example.com"),
            HostAction::OutOfScope
        );
        assert_eq!(classify(&targeted, "auth.app.test"), HostAction::Bypass);
        assert_eq!(
            classify(&targeted, "api.pinned.test"),
            HostAction::OutOfScope
        );
        assert_eq!(
            overlapping_hosts(&targeted),
            vec!["auth.app.test".to_owned()]
        );
    }

    #[test]
    fn empty_target_list_captures_nothing_in_targeted_mode() {
        let targeted = scope(ScopeMode::Targeted, &[], &[]);
        assert_eq!(classify(&targeted, "api.test"), HostAction::OutOfScope);
        let all = scope(ScopeMode::All, &[], &[]);
        assert_eq!(classify(&all, "api.test"), HostAction::Capture);
        assert!(overlapping_hosts(&all).is_empty());
    }
}
