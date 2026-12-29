//! Objective facts about the executable file a process runs: whether it is
//! still on disk and whether it runs unsigned from a temporary folder. These
//! are facts only; nothing here decides whether a process is malicious.

use super::*;
use goodgood_core::signatures::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Badge {
    MissingFile,
    TempUnsigned,
}

pub(super) fn on_disk(process: &Value) -> Option<bool> {
    process["imageOnDisk"].as_bool()
}

pub(super) fn in_temp(process: &Value) -> bool {
    boolean(process, "imageInTemp")
}

pub(super) fn unsigned(process: &Value) -> bool {
    super::signatures::from_process(process).is_some_and(|info| info.state == State::Unsigned)
}

pub(super) fn missing(process: &Value) -> bool {
    on_disk(process) == Some(false)
}

pub(super) fn temp_unsigned(process: &Value) -> bool {
    in_temp(process) && unsigned(process)
}

/// The badges a row's members show, in a fixed order. A group shows a badge
/// when any of its members has that condition.
pub(super) fn badges(members: &[Value]) -> Vec<Badge> {
    let mut out = Vec::new();
    if members.iter().any(missing) {
        out.push(Badge::MissingFile);
    }
    if members.iter().any(temp_unsigned) {
        out.push(Badge::TempUnsigned);
    }
    out
}

/// The values the search qualifier `image:` matches for a process.
pub(super) fn qualifier_tokens(process: &Value) -> Vec<String> {
    let mut tokens = Vec::new();
    match on_disk(process) {
        Some(false) => tokens.extend(["missing".into(), "offline".into(), "deleted".into()]),
        Some(true) => tokens.extend(["ondisk".into(), "present".into(), "exists".into()]),
        None => {}
    }
    if in_temp(process) {
        tokens.extend(["temp".into(), "temporary".into()]);
        if unsigned(process) {
            tokens.extend([
                "tempunsigned".into(),
                "temp-unsigned".into(),
                "temp_unsigned".into(),
            ]);
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::{Badge, badges, qualifier_tokens};
    use serde_json::json;

    #[test]
    fn badges_report_only_objective_file_facts() {
        let gone = json!({"imageOnDisk": false, "imageInTemp": false});
        assert_eq!(
            badges(std::slice::from_ref(&gone)),
            vec![Badge::MissingFile]
        );
        let temp_unsigned = json!({
            "imageOnDisk": true,
            "imageInTemp": true,
            "signature": {"state": "unsigned"}
        });
        assert_eq!(
            badges(std::slice::from_ref(&temp_unsigned)),
            vec![Badge::TempUnsigned]
        );
        // Temporary but signed is not the unsigned temporary badge.
        let temp_signed = json!({
            "imageOnDisk": true,
            "imageInTemp": true,
            "signature": {"state": "embedded", "signer": "Contoso"}
        });
        assert!(badges(std::slice::from_ref(&temp_signed)).is_empty());
        // An unchecked UNC path or missing signature data alone is not a badge.
        assert!(badges(&[json!({"path": r"\\server\share\app.exe"})]).is_empty());
        assert!(badges(&[json!({"imageInTemp": true})]).is_empty());
    }

    #[test]
    fn image_conditions_match_aliases() {
        let gone = json!({"imageOnDisk": false});
        let tokens = qualifier_tokens(&gone);
        assert!(tokens.iter().any(|t| t == "missing"));
        assert!(tokens.iter().any(|t| t == "offline"));
        let present = json!({"imageOnDisk": true});
        assert!(qualifier_tokens(&present).iter().any(|t| t == "present"));
        let temp_unsigned = json!({"imageInTemp": true, "signature": {"state": "unsigned"}});
        let tokens = qualifier_tokens(&temp_unsigned);
        assert!(tokens.iter().any(|t| t == "temp"));
        assert!(tokens.iter().any(|t| t == "tempunsigned"));
        let temp_signed = json!({"imageInTemp": true, "signature": {"state": "embedded"}});
        let tokens = qualifier_tokens(&temp_signed);
        assert!(tokens.iter().any(|t| t == "temp"));
        assert!(!tokens.iter().any(|t| t == "tempunsigned"));
        assert!(qualifier_tokens(&json!({})).is_empty());
    }
}
