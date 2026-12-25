//! The file a deployment approves items with.
//!
//! ```json
//! {
//!   "version": 1,
//!   "profile": "server",
//!   "expires": "2027-06-30",
//!   "automatic": true,
//!   "items": ["W-04", "W-41", "W-57", "W-18"],
//!   "parameters": {
//!     "timeServer": "time.example.org",
//!     "noticeTitle": "Authorized use only",
//!     "noticeText": "Activity on this system is monitored.",
//!     "services": ["upnphost"]
//!   }
//! }
//! ```
//!
//! `version`, `profile` (`server` or `pc`) and `expires` are required; the
//! file holds until the end of that day, UTC. A key that is not shown here, an
//! item of the other profile and an item that no program may remedy refuse the
//! whole file.

use serde::Deserialize;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

use super::plan::{
    Parameters, Selection, valid_notice_text, valid_notice_title, valid_service_name,
    valid_time_server,
};
use crate::audit::{Grade, Profile, catalog};

const MOST_BYTES: usize = 64 * 1024;
const MOST_SERVICES: usize = 64;
const DAY_MS: i64 = 86_400_000;

/// What a policy file approves, and where it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub profile: Profile,
    pub selection: Selection,
    /// Unix ms; the file is refused after it.
    pub expires: i64,
}

/// Why a policy file is refused as a whole (`audit.policyError.<name>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyError {
    TooLarge,
    /// Not JSON, an unknown key, or a value of the wrong type.
    Malformed,
    UnsupportedVersion,
    Expired,
    UnknownItem,
    /// The SHA-256 given with the command is not the file's.
    HashMismatch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    #[serde(rename = "version")]
    _version: u32,
    profile: FileProfile,
    expires: String,
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    items: Vec<String>,
    #[serde(default)]
    parameters: FileParameters,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum FileProfile {
    Server,
    Pc,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileParameters {
    time_server: Option<String>,
    notice_title: Option<String>,
    notice_text: Option<String>,
    #[serde(default)]
    services: Vec<String>,
}

/// Parses the bytes that were hashed: the file is not read twice. `now` is Unix
/// ms.
pub fn parse(bytes: &[u8], sha256: &str, now: i64) -> Result<Policy, PolicyError> {
    if bytes.len() > MOST_BYTES {
        return Err(PolicyError::TooLarge);
    }
    if !hash_matches(bytes, sha256) {
        return Err(PolicyError::HashMismatch);
    }
    // Windows editors like to begin UTF-8 with a byte order mark.
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    // A later version may have other keys: say that, not "malformed".
    let version = serde_json::from_slice::<serde_json::Value>(text)
        .map_err(|_| PolicyError::Malformed)?
        .get("version")
        .and_then(serde_json::Value::as_u64);
    if version.is_some_and(|version| version != 1) {
        return Err(PolicyError::UnsupportedVersion);
    }
    // From the bytes, so that a key given twice is refused too.
    let file: File = serde_json::from_slice(text).map_err(|_| PolicyError::Malformed)?;
    let expires = end_of_day(&file.expires).ok_or(PolicyError::Malformed)?;
    if now > expires {
        return Err(PolicyError::Expired);
    }
    let profile = match file.profile {
        FileProfile::Server => Profile::Server,
        FileProfile::Pc => Profile::Pc,
    };
    let approvable = |id: &String| {
        catalog::items(profile)
            .iter()
            .any(|item| item.id == id && matches!(item.grade, Grade::Auto | Grade::Approve))
    };
    if !file.items.iter().all(approvable) {
        return Err(PolicyError::UnknownItem);
    }
    let FileParameters {
        time_server,
        notice_title,
        notice_text,
        services,
    } = file.parameters;
    let valid = time_server.as_deref().is_none_or(valid_time_server)
        && notice_title.as_deref().is_none_or(valid_notice_title)
        && notice_text.as_deref().is_none_or(valid_notice_text)
        && services.len() <= MOST_SERVICES
        && services.iter().all(|name| valid_service_name(name));
    if !valid {
        return Err(PolicyError::Malformed);
    }
    Ok(Policy {
        profile,
        selection: Selection {
            automatic: file.automatic,
            items: file.items,
            parameters: Parameters {
                time_server,
                notice_title,
                notice_text,
                services,
            },
        },
        expires,
    })
}

/// Whether `expected`, in hexadecimal, is the SHA-256 of the bytes. A hash that
/// cannot be computed matches nothing.
fn hash_matches(bytes: &[u8], expected: &str) -> bool {
    sha256(bytes).is_some_and(|hash| hash.eq_ignore_ascii_case(expected))
}

/// In lower-case hexadecimal.
pub(super) fn sha256(bytes: &[u8]) -> Option<String> {
    let mut digest = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) };
    let hex = || digest.iter().map(|byte| format!("{byte:02x}")).collect();
    status.is_ok().then(hex)
}

/// The last millisecond (Unix) of a `YYYY-MM-DD` day.
fn end_of_day(date: &str) -> Option<i64> {
    let bytes = date.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let year: i64 = date[..4].parse().ok()?;
    let month: i64 = date[5..7].parse().ok()?;
    let day: i64 = date[8..].parse().ok()?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if year < 1970 || !(1..=days_in_month).contains(&day) {
        return None;
    }
    // Days since 1970-01-01, counting years from March.
    let year = year - i64::from(month <= 2);
    let era = year / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some((days + 1) * DAY_MS - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256(bytes: &[u8]) -> String {
        super::sha256(bytes).unwrap()
    }

    // 2026-12-25T00:00:00Z
    const NOW: i64 = 1_798_156_800_000;

    fn read(text: &str) -> Result<Policy, PolicyError> {
        parse(text.as_bytes(), &sha256(text.as_bytes()), NOW)
    }

    fn file(rest: &str) -> String {
        format!(r#"{{"version":1,"profile":"server","expires":"2027-01-31"{rest}}}"#)
    }

    #[test]
    fn a_whole_file_is_read() {
        let text = file(
            r#","automatic":true,"items":["W-04","W-41"],"parameters":{"timeServer":"10.0.0.1","services":["upnphost"]}"#,
        );
        let policy = read(&text).unwrap();
        assert_eq!(policy.profile, Profile::Server);
        assert!(policy.selection.automatic);
        assert_eq!(policy.selection.items, ["W-04", "W-41"]);
        assert_eq!(
            policy.selection.parameters.time_server.as_deref(),
            Some("10.0.0.1")
        );
        assert_eq!(policy.selection.parameters.services, ["upnphost"]);
        let marked = format!("\u{feff}{text}");
        assert_eq!(read(&marked).unwrap(), policy);
    }

    #[test]
    fn only_the_file_with_the_given_hash_is_read() {
        // The SHA-256 of "abc", from FIPS 180-2.
        assert!(hash_matches(
            b"abc",
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        ));
        let text = file("");
        for hash in ["", "ab", &sha256(b"another file")] {
            assert_eq!(
                parse(text.as_bytes(), hash, NOW),
                Err(PolicyError::HashMismatch)
            );
        }
        let large = file(&" ".repeat(MOST_BYTES));
        assert_eq!(read(&large), Err(PolicyError::TooLarge));
    }

    #[test]
    fn what_is_not_understood_refuses_the_whole_file() {
        for (text, error) in [
            (file(r#","force":true"#), PolicyError::Malformed),
            (
                file(r#","parameters":{"password":"x"}"#),
                PolicyError::Malformed,
            ),
            (
                file(r#","items":[],"items":["W-04"]"#),
                PolicyError::Malformed,
            ),
            (file(r#","items":"W-04""#), PolicyError::Malformed),
            ("[]".into(), PolicyError::Malformed),
            (
                r#"{"version":1,"profile":"server"}"#.into(),
                PolicyError::Malformed,
            ),
            (
                r#"{"version":2,"profile":"server","later":1}"#.into(),
                PolicyError::UnsupportedVersion,
            ),
            // Guidance only, another profile's, and no item at all.
            (file(r#","items":["W-11"]"#), PolicyError::UnknownItem),
            (file(r#","items":["W-01"]"#), PolicyError::UnknownItem),
            (file(r#","items":["PC-01"]"#), PolicyError::UnknownItem),
            (file(r#","items":["W-99"]"#), PolicyError::UnknownItem),
            (
                file(r#","parameters":{"timeServer":"a.example,0x1 b.example"}"#),
                PolicyError::Malformed,
            ),
            (
                file(r#","parameters":{"noticeTitle":"a\u0000b"}"#),
                PolicyError::Malformed,
            ),
            (
                file(r#","parameters":{"services":["..\\x"]}"#),
                PolicyError::Malformed,
            ),
        ] {
            assert_eq!(read(&text), Err(error), "{text}");
        }
    }

    #[test]
    fn the_last_day_counts_to_its_end() {
        let text = file("");
        let hash = sha256(text.as_bytes());
        // 2027-02-01T00:00:00Z
        let next_day = 1_801_440_000_000;
        assert!(parse(text.as_bytes(), &hash, next_day - 1).is_ok());
        assert_eq!(
            parse(text.as_bytes(), &hash, next_day),
            Err(PolicyError::Expired)
        );
        assert_eq!(end_of_day("1970-01-01"), Some(DAY_MS - 1));
        assert_eq!(end_of_day("2000-02-29"), Some(951_868_799_999));
        for date in [
            "2027-02-29",
            "2100-02-29",
            "2027-13-01",
            "2027-00-10",
            "2027-1-31",
            "+027-01-31",
            "2027-01-31T00",
            "1969-12-31",
        ] {
            assert_eq!(end_of_day(date), None, "{date}");
        }
    }
}
