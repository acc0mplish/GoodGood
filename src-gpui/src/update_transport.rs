//! Signed update transport. Application lifecycle and installation stay in updater.rs.
use futures_util::StreamExt;
use serde_json::Value;
use std::{fmt, time::Duration};
use url::Url;

#[derive(Debug)]
pub enum Error {
    Minisign,
    MissingSignedVersion,
    ReleaseNotFound,
    Reqwest(reqwest::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reqwest(error) => write!(f, "{error}"),
            Self::ReleaseNotFound => f.write_str(&goodgood_core::tr!("updater.notFound")),
            _ => f.write_str(&goodgood_core::tr!("updater.signatureFailed")),
        }
    }
}
impl std::error::Error for Error {}
impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Reqwest(error)
    }
}

#[derive(Clone)]
pub struct Update {
    pub version: String,
    pub body: Option<String>,
    pub date: Option<time::OffsetDateTime>,
    pub signature: String,
    pub download_url: Url,
    pub raw_json: Value,
    pub timeout: Option<Duration>,
    /// The signed artifact is the portable executable this build can replace
    /// itself with, rather than an installer or an older manifest's offer.
    pub portable_artifact: bool,
    pubkey: String,
}
/// What a manifest response status says before reading the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManifestStatus {
    /// Read the body as the manifest.
    Ok,
    /// A channel with no newer release.
    NoContent,
    /// The release has no manifest (e.g. a release published without one).
    NotFound,
    /// Any other status, handled by `error_for_status`.
    Other,
}

fn manifest_status(status: reqwest::StatusCode) -> ManifestStatus {
    match status {
        reqwest::StatusCode::OK => ManifestStatus::Ok,
        reqwest::StatusCode::NO_CONTENT => ManifestStatus::NoContent,
        reqwest::StatusCode::NOT_FOUND => ManifestStatus::NotFound,
        _ => ManifestStatus::Other,
    }
}

fn client(timeout: Duration) -> Result<reqwest::Client, Error> {
    Ok(reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(concat!("GoodGood/", env!("CARGO_PKG_VERSION")))
        .build()?)
}
pub async fn check(
    endpoint: Url,
    pubkey: &str,
    timeout: Duration,
    portable: bool,
) -> Result<Option<Update>, Error> {
    let response = client(timeout)?.get(endpoint).send().await?;
    match manifest_status(response.status()) {
        ManifestStatus::NoContent => return Ok(None),
        ManifestStatus::NotFound => return Err(Error::ReleaseNotFound),
        ManifestStatus::Ok | ManifestStatus::Other => {}
    }
    let response = response.error_for_status()?;
    if response
        .content_length()
        .is_some_and(|n| n > 2 * 1024 * 1024)
    {
        return Err(Error::ReleaseNotFound);
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(Error::ReleaseNotFound);
        }
        bytes.extend_from_slice(&chunk);
    }
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| Error::ReleaseNotFound)?;
    parse_release(raw, pubkey, portable)
}
fn parse_release(raw: Value, pubkey: &str, portable: bool) -> Result<Option<Update>, Error> {
    let version = raw["version"]
        .as_str()
        .ok_or(Error::ReleaseNotFound)?
        .trim_start_matches('v')
        .to_owned();
    let remote = semver::Version::parse(&version).map_err(|_| Error::ReleaseNotFound)?;
    if remote <= semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("package version") {
        return Ok(None);
    }
    let platforms = raw.get("platforms");
    let installed = || {
        crate::platform::update_targets()
            .iter()
            .find_map(|target| platforms.and_then(|list| list.get(target)))
    };
    let (platform, portable_artifact) = if portable {
        match platforms.and_then(|list| list.get("windows-x86_64-portable")) {
            Some(platform) => (platform, true),
            // An older manifest has no portable artifact: show the offer and
            // open the release page instead of downloading an installer.
            None => (
                installed()
                    .or_else(|| platforms.and_then(|_| raw["platforms"].get("windows-x86_64")))
                    .unwrap_or(&raw),
                false,
            ),
        }
    } else {
        (installed().unwrap_or(&raw), false)
    };
    let signature = platform["signature"]
        .as_str()
        .ok_or(Error::MissingSignedVersion)?
        .to_owned();
    let download_url = Url::parse(platform["url"].as_str().ok_or(Error::ReleaseNotFound)?)
        .map_err(|_| Error::ReleaseNotFound)?;
    if download_url.scheme() != "https" {
        return Err(Error::ReleaseNotFound);
    }
    let date = raw["pub_date"].as_str().and_then(|s| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
    });
    Ok(Some(Update {
        version,
        body: raw["notes"].as_str().map(str::to_owned),
        date,
        signature,
        download_url,
        raw_json: raw,
        timeout: None,
        portable_artifact,
        pubkey: pubkey.into(),
    }))
}
impl Update {
    pub async fn download(
        &self,
        mut progress: impl FnMut(usize, Option<u64>),
        finished: impl FnOnce(),
    ) -> Result<Vec<u8>, Error> {
        let response = client(self.timeout.unwrap_or(Duration::from_secs(300)))?
            .get(self.download_url.clone())
            .send()
            .await?
            .error_for_status()?;
        let total = response.content_length();
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            bytes.extend_from_slice(&chunk);
            progress(chunk.len(), total);
        }
        crate::updater::verify_signed(&bytes, &self.signature, &self.pubkey, &self.version)
            .map_err(|_| Error::Minisign)?;
        finished();
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_manifest_without_a_signed_artifact_cannot_be_offered() {
        assert!(matches!(
            parse_release(
                serde_json::json!({"version":"9999.0.0","platforms":{"windows-x86_64":{"url":"https://example.invalid/update.exe"}}}),
                "unused",
                false
            ),
            Err(Error::MissingSignedVersion)
        ));
    }
    #[test]
    fn portable_builds_use_the_portable_platform_and_fall_back_on_older_manifests() {
        let manifest = serde_json::json!({
            "version": "9999.0.0",
            "platforms": {
                "windows-x86_64-nsis": {"url": "https://example.invalid/setup.exe", "signature": "setup"},
                "windows-x86_64": {"url": "https://example.invalid/setup.exe", "signature": "setup"},
                "windows-x86_64-portable": {"url": "https://example.invalid/portable.exe", "signature": "portable"}
            }
        });
        let portable = parse_release(manifest.clone(), "unused", true)
            .unwrap()
            .unwrap();
        assert!(portable.portable_artifact);
        assert_eq!(
            portable.download_url.as_str(),
            "https://example.invalid/portable.exe"
        );
        let installed = parse_release(manifest, "unused", false).unwrap().unwrap();
        assert!(!installed.portable_artifact);
        assert_eq!(
            installed.download_url.as_str(),
            "https://example.invalid/setup.exe"
        );
        let old = serde_json::json!({
            "version": "9999.0.0",
            "platforms": {"windows-x86_64": {"url": "https://example.invalid/setup.exe", "signature": "setup"}}
        });
        let offer = parse_release(old, "unused", true).unwrap().unwrap();
        assert!(!offer.portable_artifact);
    }
    #[test]
    fn a_missing_manifest_is_reported_as_not_found() {
        assert_eq!(
            manifest_status(reqwest::StatusCode::NOT_FOUND),
            ManifestStatus::NotFound
        );
        assert_eq!(
            manifest_status(reqwest::StatusCode::NO_CONTENT),
            ManifestStatus::NoContent
        );
        assert_eq!(manifest_status(reqwest::StatusCode::OK), ManifestStatus::Ok);
        assert_eq!(
            manifest_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
            ManifestStatus::Other
        );
    }
    #[test]
    fn unsafe_download_schemes_are_rejected() {
        for scheme in ["http", "file", "javascript"] {
            assert!(parse_release(serde_json::json!({"version":"9999.0.0","url":format!("{scheme}://example.invalid/update"),"signature":"signature"}),"unused",false).is_err());
        }
    }
}
