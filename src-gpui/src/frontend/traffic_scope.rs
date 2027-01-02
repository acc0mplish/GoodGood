//! Pure helpers shared by the capture scope editor and the host bridge.
use goodgood_app::traffic::scope::{self, CaptureScope, ScopeMode};

/// Builds a scope from the text the editor holds: hosts are separated by
/// commas or whitespace and normalized by the shared rules.
pub(super) fn draft_scope(mode: &str, targets: &str, bypass: &str) -> CaptureScope {
    CaptureScope {
        mode: ScopeMode::from(mode.to_owned()),
        target_hosts: scope::parse_hosts(targets),
        bypass_hosts: scope::parse_hosts(bypass),
    }
}

/// The text shown in an editor field for a saved list.
pub(super) fn join_hosts(hosts: &[String]) -> String {
    hosts.join(", ")
}

/// Hosts that appear in both the target and bypass lists; they are tunneled
/// because bypass takes precedence.
pub(super) fn overlap(scope: &CaptureScope) -> Vec<String> {
    scope::overlapping_hosts(scope)
}

/// Reads the saved settings payload into a scope for the summary line.
pub(super) fn saved_scope(settings: Option<&serde_json::Value>) -> CaptureScope {
    let Some(settings) = settings else {
        return CaptureScope::default();
    };
    let list = |key: &str| -> Vec<String> {
        settings[key]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    CaptureScope {
        mode: ScopeMode::from(
            settings["trafficScopeMode"]
                .as_str()
                .unwrap_or("all")
                .to_owned(),
        ),
        target_hosts: list("trafficTargetHosts"),
        bypass_hosts: list("trafficBypassHosts"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn draft_scope_parses_and_normalizes_hosts() {
        let scope = draft_scope(
            "targeted",
            " API.Example.com, *.app.test\nhttps://bad.test",
            "auth.app.test, api.example.com",
        );
        assert_eq!(scope.mode, ScopeMode::Targeted);
        assert_eq!(scope.target_hosts, vec!["api.example.com", "*.app.test"]);
        assert_eq!(scope.bypass_hosts, vec!["auth.app.test", "api.example.com"]);
        assert_eq!(overlap(&scope), vec!["api.example.com", "auth.app.test"]);
        assert_eq!(
            join_hosts(&scope.target_hosts),
            "api.example.com, *.app.test"
        );
    }

    #[test]
    fn saved_scope_reads_missing_and_malformed_settings_safely() {
        let empty = saved_scope(None);
        assert_eq!(empty.mode, ScopeMode::All);
        assert!(empty.target_hosts.is_empty());
        let saved = saved_scope(Some(&json!({
            "trafficScopeMode": "targeted",
            "trafficTargetHosts": ["api.test", 7],
            "trafficBypassHosts": ["pinned.test"],
        })));
        assert_eq!(saved.mode, ScopeMode::Targeted);
        assert_eq!(saved.target_hosts, vec!["api.test"]);
        assert_eq!(saved.bypass_hosts, vec!["pinned.test"]);
        assert!(overlap(&saved).is_empty());
        let unknown = saved_scope(Some(&json!({"trafficScopeMode": "anything"})));
        assert_eq!(unknown.mode, ScopeMode::All);
    }
}
