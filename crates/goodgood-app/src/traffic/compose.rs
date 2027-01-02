//! Editable replay and composed HTTP requests.
//!
//! A composed request is sent on a new connection without touching the original
//! captured exchange. Bodies are UTF-8 text; their byte length is the encoded
//! UTF-8 length. Redirects are not followed and Accept-Encoding is omitted so
//! responses arrive uncompressed, matching the existing replay behavior.

use super::breakpoint::valid_token;
use serde::{Deserialize, Serialize};

/// The most characters accepted in a composed header block.
pub const MAX_REPLAY_HEADERS: usize = 200;
/// The longest composed URL, in characters.
const MAX_URL_CHARS: usize = 8192;

/// One request entered by the user to replay or compose.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReplayRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Request body text, encoded as UTF-8 bytes.
    pub body: String,
    /// Captured exchange this request was edited from, if any.
    pub source_id: Option<u64>,
    /// `replay` or `compose`; missing derives it from `source_id`.
    pub kind: Option<String>,
}

/// How a newly added replay or composed flow relates to a captured flow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestOrigin {
    /// `replay` or `compose`.
    pub kind: String,
    pub source_id: Option<u64>,
}

/// Normalizes a request method. Empty defaults to `GET`.
pub fn replay_method(method: &str) -> Result<String, &'static str> {
    let method = method.trim();
    if method.is_empty() {
        return Ok("GET".into());
    }
    let method = method.to_ascii_uppercase();
    if !valid_token(&method) || method.len() > 32 {
        return Err("invalidMethod");
    }
    Ok(method)
}

/// Validates a composed URL: an `http` or `https` scheme and a host are
/// required.
pub fn replay_url(url: &str) -> Result<url::Url, &'static str> {
    let url = url.trim();
    if url.is_empty()
        || url.chars().count() > MAX_URL_CHARS
        || url
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("invalidUrl");
    }
    let parsed = url::Url::parse(url).map_err(|_| "invalidUrl")?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err("invalidUrl");
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err("invalidUrl");
    }
    parsed.port_or_known_default().ok_or("invalidUrl")?;
    Ok(parsed)
}

/// Headers that belong to the transport rather than the request. They are
/// left out of composed requests and regenerated on send.
pub fn is_transport_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "host"
            | "content-length"
            | "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authorization"
            | "transfer-encoding"
            | "expect"
            | "upgrade"
            | "sec-websocket-key"
            | "sec-websocket-version"
            | "sec-websocket-extensions"
            | "accept-encoding"
    )
}

/// Keeps request headers in their original order, spelling and multiplicity.
pub fn replay_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| !is_transport_header(name))
        .cloned()
        .collect()
}

/// How the new flow records its relation to the original.
pub fn origin_for(request: &ReplayRequest) -> RequestOrigin {
    let kind = match request.kind.as_deref() {
        Some("replay") => "replay",
        Some("compose") => "compose",
        _ if request.source_id.is_some() => "replay",
        _ => "compose",
    };
    RequestOrigin {
        kind: kind.into(),
        source_id: request.source_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_method_url_and_origin() {
        assert_eq!(replay_method(" post "), Ok("POST".into()));
        assert_eq!(replay_method(""), Ok("GET".into()));
        assert_eq!(replay_method("BAD METHOD"), Err("invalidMethod"));
        let parsed = replay_url("https://example.test:8443/a?b=1").unwrap();
        assert_eq!(parsed.port(), Some(8443));
        assert_eq!(parsed.host_str(), Some("example.test"));
        for bad in [
            "",
            "example.test/a",
            "ftp://example.test/a",
            "https://",
            "http://example.test/a b",
            "http://",
        ] {
            assert_eq!(replay_url(bad).err(), Some("invalidUrl"), "{bad}");
        }
        let replay = ReplayRequest {
            source_id: Some(3),
            ..ReplayRequest::default()
        };
        assert_eq!(
            origin_for(&replay),
            RequestOrigin {
                kind: "replay".into(),
                source_id: Some(3)
            }
        );
        let compose = ReplayRequest {
            kind: Some("compose".into()),
            ..ReplayRequest::default()
        };
        assert_eq!(origin_for(&compose).kind, "compose");
        assert_eq!(origin_for(&ReplayRequest::default()).kind, "compose");
    }

    #[test]
    fn preserves_order_case_and_multiplicity_while_dropping_transport_headers() {
        let headers = vec![
            ("Host".into(), "example.test".into()),
            ("X-B".into(), "2".into()),
            ("x-a".into(), "one".into()),
            ("x-a".into(), "two".into()),
            ("Accept-Encoding".into(), "gzip".into()),
            ("Connection".into(), "keep-alive".into()),
            ("Content-Length".into(), "3".into()),
        ];
        assert_eq!(
            replay_headers(&headers),
            vec![
                ("X-B".into(), "2".into()),
                ("x-a".into(), "one".into()),
                ("x-a".into(), "two".into()),
            ]
        );
    }
}
