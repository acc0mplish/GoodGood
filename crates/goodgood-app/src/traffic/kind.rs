//! Flow kind classification from observable request and response fields.
//!
//! Nothing here reads bodies or guesses hidden intent: the kind comes from the
//! method, URL path, response `Content-Type`, WebSocket upgrade and status, so
//! the same rules apply to live captures and imported HAR entries.

use serde::{Deserialize, Serialize};

/// The primary kind shown for a captured flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FlowKind {
    Api,
    Sse,
    WebSocket,
    Static,
    Document,
    Other,
}

impl FlowKind {
    /// The key used by the kind filters and catalog labels.
    pub fn key(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Sse => "sse",
            Self::WebSocket => "ws",
            Self::Static => "static",
            Self::Document => "document",
            Self::Other => "other",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "api" => Some(Self::Api),
            "sse" => Some(Self::Sse),
            "ws" | "websocket" => Some(Self::WebSocket),
            "static" => Some(Self::Static),
            "document" => Some(Self::Document),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// The observable fields that decide a flow's kind.
#[derive(Clone, Copy, Debug, Default)]
pub struct KindInput<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub path: &'a str,
    pub content_type: &'a str,
    pub status: Option<u16>,
    pub websocket: bool,
}

fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn path_extension(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let segment = path.rsplit('/').next().unwrap_or_default();
    match segment.rsplit_once('.') {
        Some((_, extension)) if !extension.is_empty() => extension.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn is_static_media(media: &str) -> bool {
    media.starts_with("image/")
        || media.starts_with("audio/")
        || media.starts_with("video/")
        || media.starts_with("font/")
        || matches!(
            media,
            "text/css"
                | "text/javascript"
                | "application/javascript"
                | "application/x-javascript"
                | "application/ecmascript"
                | "application/wasm"
                | "application/pdf"
                | "application/vnd.ms-fontobject"
        )
}

fn is_static_extension(extension: &str) -> bool {
    matches!(
        extension,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "svg"
            | "ico"
            | "bmp"
            | "css"
            | "js"
            | "mjs"
            | "cjs"
            | "map"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "eot"
            | "wasm"
            | "mp3"
            | "mp4"
            | "webm"
            | "ogg"
            | "wav"
            | "pdf"
    )
}

fn is_document_media(media: &str) -> bool {
    matches!(media, "text/html" | "application/xhtml+xml")
}

fn is_document_extension(extension: &str) -> bool {
    matches!(extension, "html" | "htm" | "xhtml")
}

fn is_api_media(media: &str) -> bool {
    media == "application/json"
        || media == "text/json"
        || media.ends_with("+json")
        || media == "application/xml"
        || media == "text/xml"
        || media.ends_with("+xml")
        || media == "application/graphql"
        || media == "application/graphql-response+json"
        || media == "application/x-www-form-urlencoded"
        || media == "multipart/form-data"
}

fn is_api_path(path: &str) -> bool {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    path.starts_with("/api/")
        || path == "/api"
        || path.contains("/api/")
        || path.starts_with("/graphql")
        || path.contains("/graphql")
}

/// Classifies one flow using only observed fields. WebSocket and SSE take
/// precedence over generic media types, and static assets are recognized by
/// both media type and path extension.
pub fn classify(input: &KindInput) -> FlowKind {
    let media = media_type(input.content_type);
    let extension = path_extension(if input.path.is_empty() {
        input.url
    } else {
        input.path
    });
    let scheme_is_ws = input.url.starts_with("ws://") || input.url.starts_with("wss://");
    if input.websocket || scheme_is_ws || input.status == Some(101) {
        return FlowKind::WebSocket;
    }
    if media == "text/event-stream" {
        return FlowKind::Sse;
    }
    if is_static_media(&media) || is_static_extension(&extension) {
        return FlowKind::Static;
    }
    if is_document_media(&media) || is_document_extension(&extension) {
        return FlowKind::Document;
    }
    let method = input.method.trim().to_ascii_uppercase();
    if is_api_media(&media)
        || is_api_path(input.path)
        || is_api_path(input.url)
        || matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE")
    {
        return FlowKind::Api;
    }
    FlowKind::Other
}

#[cfg(test)]
mod tests {
    use super::{FlowKind, KindInput, classify};

    fn kind(
        method: &str,
        path: &str,
        content_type: &str,
        status: Option<u16>,
        websocket: bool,
    ) -> FlowKind {
        classify(&KindInput {
            method,
            url: &format!("https://example.test{path}"),
            path,
            content_type,
            status,
            websocket,
        })
    }

    #[test]
    fn websocket_and_sse_win_over_other_content_types() {
        assert_eq!(
            kind("GET", "/ws", "text/plain", Some(101), true),
            FlowKind::WebSocket
        );
        assert_eq!(
            kind(
                "GET",
                "/stream",
                "text/event-stream; charset=utf-8",
                Some(200),
                false
            ),
            FlowKind::Sse
        );
        assert_eq!(
            kind("GET", "/ws", "", Some(101), false),
            FlowKind::WebSocket
        );
    }

    #[test]
    fn static_assets_are_recognized_by_type_and_extension() {
        for (path, content_type) in [
            ("/app.css", ""),
            ("/app.js?v=2", ""),
            ("/logo.png", "image/png"),
            ("/font.woff2", "font/woff2"),
            ("/api/logo.svg", ""),
        ] {
            assert_eq!(
                kind("GET", path, content_type, Some(200), false),
                FlowKind::Static,
                "{path} {content_type}"
            );
        }
    }

    #[test]
    fn documents_and_api_flows_are_separated() {
        assert_eq!(
            kind("GET", "/", "text/html; charset=utf-8", Some(200), false),
            FlowKind::Document
        );
        assert_eq!(
            kind("GET", "/index.htm", "", Some(200), false),
            FlowKind::Document
        );
        for (method, path, content_type) in [
            ("GET", "/items", "application/json"),
            ("POST", "/submit", ""),
            ("PUT", "/api/users/1", ""),
            ("GET", "/graphql", "application/graphql"),
            ("GET", "/data", "application/vnd.api+json"),
        ] {
            assert_eq!(
                kind(method, path, content_type, Some(200), false),
                FlowKind::Api,
                "{method} {path} {content_type}"
            );
        }
        assert_eq!(
            kind("GET", "/plain.txt", "text/plain", Some(200), false),
            FlowKind::Other
        );
    }

    #[test]
    fn kind_keys_round_trip() {
        for kind in [
            FlowKind::Api,
            FlowKind::Sse,
            FlowKind::WebSocket,
            FlowKind::Static,
            FlowKind::Document,
            FlowKind::Other,
        ] {
            assert_eq!(FlowKind::from_key(kind.key()), Some(kind));
        }
        assert_eq!(FlowKind::from_key("websocket"), Some(FlowKind::WebSocket));
        assert_eq!(FlowKind::from_key(""), None);
        assert_eq!(FlowKind::from_key("bogus"), None);
    }
}
