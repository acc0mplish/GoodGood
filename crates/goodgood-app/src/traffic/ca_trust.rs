//! CA trust classification and fingerprint comparison.
//!
//! The caller reads the current user's trusted root store and passes its
//! certificates together with GoodGood's own CA here. This module is pure so
//! trust, fingerprint mismatch and check failures can be tested without
//! changing a real certificate store.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The trust state shown for GoodGood's local CA.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustState {
    Trusted,
    Untrusted,
    Unknown,
}

impl TrustState {
    pub fn key(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
            Self::Unknown => "unknown",
        }
    }
}

/// The outcome of comparing GoodGood's CA with the trusted root store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaTrust {
    pub state: TrustState,
    /// `notInstalled`, `fingerprintChanged`, `caUnavailable`,
    /// `storeUnavailable` or `unsupported`, when relevant.
    pub reason: Option<String>,
    /// SHA-256 fingerprint of GoodGood's current CA certificate.
    pub fingerprint: String,
}

/// The CA's SHA-256 fingerprint as colon-separated uppercase hex pairs.
pub fn fingerprint(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    digest
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Whether a DER certificate carries the local CA's common name. Used only
/// to tell a missing CA from a previously generated CA whose fingerprint
/// changed; it does not change trust decisions.
fn looks_like_local_ca(der: &[u8]) -> bool {
    const MARKER: &[u8] = b"GoodGood Local CA";
    der.windows(MARKER.len()).any(|window| window == MARKER)
}

/// Classifies GoodGood's CA against the certificates read from the current
/// user's trusted root store.
///
/// A store read failure is unknown rather than untrusted, and a CA that is
/// absent or replaced by a different GoodGood CA is untrusted. The fingerprint
/// is included in every state where the CA certificate itself is available.
pub fn classify(our_der: Option<&[u8]>, store: Result<Vec<Vec<u8>>, &'static str>) -> CaTrust {
    let Some(der) = our_der else {
        return CaTrust {
            state: TrustState::Unknown,
            reason: Some("caUnavailable".into()),
            fingerprint: String::new(),
        };
    };
    let fingerprint = fingerprint(der);
    let certificates = match store {
        Ok(certificates) => certificates,
        Err(code) => {
            return CaTrust {
                state: TrustState::Unknown,
                reason: Some(code.into()),
                fingerprint,
            };
        }
    };
    if certificates.iter().any(|certificate| certificate == der) {
        return CaTrust {
            state: TrustState::Trusted,
            reason: None,
            fingerprint,
        };
    }
    let replaced = certificates
        .iter()
        .any(|certificate| certificate != der && looks_like_local_ca(certificate));
    CaTrust {
        state: TrustState::Untrusted,
        reason: Some(if replaced {
            "fingerprintChanged".into()
        } else {
            "notInstalled".into()
        }),
        fingerprint,
    }
}

#[cfg(test)]
mod tests {
    use super::{TrustState, classify, fingerprint};

    const CA_ONE: &[u8] = b"test certificate GoodGood Local CA one";
    const CA_TWO: &[u8] = b"test certificate GoodGood Local CA two";
    const OTHER: &[u8] = b"test certificate Some Other Root";

    #[test]
    fn fingerprint_is_stable_and_changes_with_the_certificate() {
        let first = fingerprint(CA_ONE);
        assert_eq!(first, fingerprint(CA_ONE));
        assert_ne!(first, fingerprint(CA_TWO));
        assert_eq!(fingerprint(CA_ONE), first);
        assert_eq!(first.len(), 32 * 3 - 1);
        assert!(first.split(':').all(|part| part.len() == 2));
        assert!(first.chars().all(|c| c.is_ascii_hexdigit() || c == ':'));
    }

    #[test]
    fn trusted_root_store_containing_the_current_ca_is_trusted() {
        let trust = classify(Some(CA_ONE), Ok(vec![OTHER.to_vec(), CA_ONE.to_vec()]));
        assert_eq!(trust.state, TrustState::Trusted);
        assert_eq!(trust.reason, None);
        assert_eq!(trust.fingerprint, fingerprint(CA_ONE));
    }

    #[test]
    fn missing_or_regenerated_ca_is_untrusted_with_a_reason() {
        let missing = classify(Some(CA_ONE), Ok(vec![OTHER.to_vec()]));
        assert_eq!(missing.state, TrustState::Untrusted);
        assert_eq!(missing.reason.as_deref(), Some("notInstalled"));
        assert_eq!(missing.fingerprint, fingerprint(CA_ONE));

        let replaced = classify(Some(CA_ONE), Ok(vec![CA_TWO.to_vec()]));
        assert_eq!(replaced.state, TrustState::Untrusted);
        assert_eq!(replaced.reason.as_deref(), Some("fingerprintChanged"));
        assert_ne!(fingerprint(CA_ONE), fingerprint(CA_TWO));

        let empty = classify(Some(CA_ONE), Ok(Vec::new()));
        assert_eq!(empty.state, TrustState::Untrusted);
        assert_eq!(empty.reason.as_deref(), Some("notInstalled"));
    }

    #[test]
    fn store_or_ca_read_failures_are_unknown_not_untrusted() {
        let store = classify(Some(CA_ONE), Err("storeUnavailable"));
        assert_eq!(store.state, TrustState::Unknown);
        assert_eq!(store.reason.as_deref(), Some("storeUnavailable"));
        assert_eq!(store.fingerprint, fingerprint(CA_ONE));

        let unsupported = classify(Some(CA_ONE), Err("unsupported"));
        assert_eq!(unsupported.state, TrustState::Unknown);
        assert_eq!(unsupported.reason.as_deref(), Some("unsupported"));

        let no_ca = classify(None, Ok(vec![CA_ONE.to_vec()]));
        assert_eq!(no_ca.state, TrustState::Unknown);
        assert_eq!(no_ca.reason.as_deref(), Some("caUnavailable"));
        assert!(no_ca.fingerprint.is_empty());
    }

    #[test]
    fn trust_states_use_stable_keys() {
        assert_eq!(TrustState::Trusted.key(), "trusted");
        assert_eq!(TrustState::Untrusted.key(), "untrusted");
        assert_eq!(TrustState::Unknown.key(), "unknown");
    }
}
