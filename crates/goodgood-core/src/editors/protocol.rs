//! Request and response documents exchanged between the interface and the
//! elevated helper that performs system-scope and hosts writes.

use super::env::{self, Scope, Variable};
use super::hosts::{self, HostsDocument};
use super::{EditorError, SaveOutcome, decode_hex};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum EditorAction {
    EnvSave {
        scope: Scope,
        original: Vec<Variable>,
        draft: Vec<Variable>,
    },
    EnvRestore {
        scope: Scope,
        file: String,
    },
    HostsSave {
        document: HostsDocument,
        expected_raw_hex: Option<String>,
        overwrite: bool,
    },
    HostsRestore {
        file: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorRequest {
    pub backup_root: String,
    pub action: EditorAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<SaveOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<EditorError>,
}

impl EditorResponse {
    fn ok(outcome: SaveOutcome) -> Self {
        Self {
            ok: true,
            outcome: Some(outcome),
            error: None,
        }
    }

    fn failed(error: EditorError) -> Self {
        Self {
            ok: false,
            outcome: None,
            error: Some(error),
        }
    }
}

pub fn apply(request: &EditorRequest) -> EditorResponse {
    let backup_root = PathBuf::from(&request.backup_root);
    let result = match &request.action {
        EditorAction::EnvSave {
            scope,
            original,
            draft,
        } => env::save(*scope, original, draft, &backup_root),
        EditorAction::EnvRestore { scope, file } => env::restore(*scope, &backup_root, file),
        EditorAction::HostsSave {
            document,
            expected_raw_hex,
            overwrite,
        } => {
            let expected = match expected_raw_hex {
                Some(hex) => match decode_hex(hex) {
                    Some(bytes) => Some(bytes),
                    None => return EditorResponse::failed(EditorError::new("invalidRequest")),
                },
                None => None,
            };
            hosts::save(document, expected.as_deref(), *overwrite, &backup_root)
        }
        EditorAction::HostsRestore { file } => hosts::restore(&backup_root, file),
    };
    match result {
        Ok(outcome) => EditorResponse::ok(outcome),
        Err(error) => EditorResponse::failed(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{EditorAction, EditorRequest, EditorResponse};
    use crate::editors::EditorError;
    use crate::editors::env::{Scope, ValueKind, Variable};
    use crate::editors::hosts::{Encoding, HostsDocument, HostsLine};

    #[test]
    fn helper_requests_and_responses_round_trip_as_json() {
        let requests = vec![
            EditorRequest {
                backup_root: r"C:\Data\editors".into(),
                action: EditorAction::EnvSave {
                    scope: Scope::System,
                    original: vec![Variable::new("A", "1", ValueKind::String)],
                    draft: vec![Variable::new("A", "2", ValueKind::ExpandString)],
                },
            },
            EditorRequest {
                backup_root: r"C:\Data\editors".into(),
                action: EditorAction::EnvRestore {
                    scope: Scope::User,
                    file: "env-1.json".into(),
                },
            },
            EditorRequest {
                backup_root: r"C:\Data\editors".into(),
                action: EditorAction::HostsSave {
                    document: HostsDocument {
                        path: "hosts".into(),
                        exists: true,
                        encoding: Encoding::Utf16Le,
                        lines: vec![HostsLine {
                            text: "127.0.0.1 localhost".into(),
                            ending: "\r\n".into(),
                        }],
                    },
                    expected_raw_hex: Some("00ff".into()),
                    overwrite: false,
                },
            },
            EditorRequest {
                backup_root: r"C:\Data\editors".into(),
                action: EditorAction::HostsRestore {
                    file: "hosts-1.json".into(),
                },
            },
        ];
        for request in requests {
            let json = serde_json::to_string(&request).expect("serialize request");
            let parsed: EditorRequest = serde_json::from_str(&json).expect("parse request");
            assert_eq!(
                serde_json::to_value(&request).unwrap(),
                serde_json::to_value(&parsed).unwrap()
            );
        }
        let failed = EditorResponse {
            ok: false,
            outcome: None,
            error: Some(EditorError::with_os("accessDenied", 5).rollback_failed(32)),
        };
        let json = serde_json::to_value(&failed).unwrap();
        assert_eq!(json["ok"], false);
        assert_eq!(json["error"]["code"], "accessDenied");
        assert_eq!(json["error"]["osCode"], 5);
        assert_eq!(json["error"]["rollbackOsCode"], 32);
    }
}
