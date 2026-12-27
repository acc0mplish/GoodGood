//! How the process table and details pane tell a program file's digital
//! signature (`goodgood_core::signatures`).

use super::*;
use goodgood_core::signatures::State;

/// A signature as a process row carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Info {
    pub state: State,
    pub signer: Option<String>,
}

/// Reads a serialized `Signature`; None for a row that has none.
pub(super) fn parse(value: &Value) -> Option<Info> {
    let value = value.as_object()?;
    let state = match value.get("state").and_then(Value::as_str)? {
        "embedded" => State::Embedded,
        "catalog" => State::Catalog,
        "unsigned" => State::Unsigned,
        "modified" => State::Modified,
        "untrusted" => State::Untrusted,
        "expired" => State::Expired,
        "invalid" => State::Invalid,
        "unconfirmed" => State::Unconfirmed,
        _ => State::Unknown,
    };
    let signer = value
        .get("signer")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    Some(Info { state, signer })
}

pub(super) fn from_process(process: &Value) -> Option<Info> {
    parse(&process["signature"])
}

/// The name of the icon for a signature state; `None` while checking.
pub(super) fn icon(state: Option<State>) -> &'static str {
    match state {
        Some(state) if state.verified() => "ShieldCheckIcon",
        Some(State::Unsigned) => "ResultUnreadIcon",
        Some(state) if state.invalid() => "CriticalIcon",
        Some(State::Unconfirmed) => "ResultManualIcon",
        Some(State::Unknown) => "ResultSkippedIcon",
        None => "TimerIcon",
        _ => "ResultSkippedIcon",
    }
}

/// What a state reads as in the interface.
pub(super) fn state_text(state: State) -> String {
    if state.verified() {
        label("processes.signature.verified")
    } else if state.invalid() {
        tr!(
            "processes.signature.invalidReason",
            reason = label(&format!("processes.signature.{}", state.as_str()))
        )
    } else {
        match state {
            State::Unsigned => label("processes.signature.unsigned"),
            State::Unconfirmed => label("processes.signature.unconfirmed"),
            _ => label("processes.signature.unknown"),
        }
    }
}

/// The explanation shown over a signature state.
pub(super) fn hint(state: Option<State>) -> Option<String> {
    Some(match state {
        Some(State::Unsigned) => label("processes.signature.unsignedHint"),
        Some(state) if state.invalid() => state_text(state),
        Some(state) if state.verified() => label("processes.signature.verifiedHint"),
        Some(State::Unconfirmed) => label("processes.signature.unconfirmedHint"),
        Some(State::Unknown) => label("processes.signature.unknownHint"),
        None => label("processes.signature.checkingHint"),
        _ => label("processes.signature.unknownHint"),
    })
}

/// What the signature column shows for `row`.
pub(super) struct Cell {
    pub text: String,
    pub icon: &'static str,
    pub hint: Option<String>,
}

pub(super) fn cell(row: &Row) -> Cell {
    if row.section.is_some() {
        return Cell {
            text: String::new(),
            icon: "",
            hint: None,
        };
    }
    let info = from_process(&row.raw);
    let state = info.as_ref().map(|info| info.state);
    let text = match &info {
        Some(info) if info.state.verified() => info
            .signer
            .clone()
            .unwrap_or_else(|| state_text(info.state)),
        Some(info) => state_text(info.state),
        None if row.raw["path"]
            .as_str()
            .is_some_and(|path| !path.is_empty()) =>
        {
            label("processes.signature.checking")
        }
        None => label("format.missing"),
    };
    Cell {
        text,
        icon: icon(state),
        hint: hint(state),
    }
}

fn rank(info: &Info) -> (u8, String) {
    match info.state {
        state if state.invalid() => (0, state.as_str().to_owned()),
        State::Unsigned => (1, String::new()),
        state if state.verified() => (2, info.signer.clone().unwrap_or_default()),
        State::Unconfirmed => (3, String::new()),
        _ => (4, String::new()),
    }
}

/// Where a row's signature sorts; None while it is not known yet.
pub(super) fn row_rank(row: &Row) -> Option<(u8, String)> {
    from_process(&row.raw).map(|info| rank(&info))
}

/// The values the search qualifier `signature:` matches for a process.
pub(super) fn qualifier_tokens(process: &Value) -> Vec<String> {
    let Some(info) = from_process(process) else {
        return Vec::new();
    };
    let mut tokens = vec![info.state.as_str().to_owned()];
    match info.state {
        state if state.verified() => {
            tokens.extend(["verified".into(), "valid".into(), "signed".into()]);
            if let Some(signer) = info.signer {
                tokens.push(signer.to_lowercase());
            }
        }
        State::Unsigned => tokens.extend(["none".into(), "unsigned".into()]),
        state if state.invalid() => tokens.push("invalid".into()),
        State::Unconfirmed | State::Unknown => tokens.push("unknown".into()),
        _ => {}
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::{from_process, parse, qualifier_tokens};
    use goodgood_core::signatures::State;
    use serde_json::json;

    #[test]
    fn a_serialized_signature_keeps_its_state_and_signer() {
        assert_eq!(
            parse(&json!({"state":"embedded","signer":"Contoso Ltd."})),
            Some(super::Info {
                state: State::Embedded,
                signer: Some("Contoso Ltd.".into()),
            })
        );
        assert_eq!(
            parse(&json!({"state":"unsigned"})).map(|info| info.state),
            Some(State::Unsigned)
        );
        assert_eq!(
            parse(&json!({"state":"unknown"})).map(|info| info.state),
            Some(State::Unknown)
        );
        assert_eq!(parse(&json!(null)), None);
        assert_eq!(from_process(&json!({})), None);
    }

    #[test]
    fn signature_conditions_match_aliases() {
        let unsigned = json!({"signature":{"state":"unsigned"}});
        assert!(qualifier_tokens(&unsigned).iter().any(|t| t == "none"));
        let signed = json!({"signature":{"state":"catalog","signer":"Microsoft Windows"}});
        let tokens = qualifier_tokens(&signed);
        assert!(tokens.iter().any(|t| t == "valid"));
        assert!(tokens.iter().any(|t| t == "microsoft windows"));
        let modified = json!({"signature":{"state":"modified"}});
        assert!(qualifier_tokens(&modified).iter().any(|t| t == "invalid"));
        assert!(qualifier_tokens(&json!({})).is_empty());
    }
}
