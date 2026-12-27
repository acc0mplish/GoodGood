//! Device Manager problem codes (`CM_PROB_*`). The meaning and the things to
//! check follow the public Microsoft document "Error codes in Device Manager
//! in Windows"; codes that document does not cover have no description.
//!
//! The text lives in `locales/*/devices.json` under `problem.<code>`.

use serde::Serialize;

/// No reported problem.
pub const NO_PROBLEM: u32 = 0;

/// `CM_PROB_DISABLED`: the user disabled the device. Not counted as an error.
pub const USER_DISABLED: u32 = 22;

/// Locale key for a device whose problem code has no description.
pub const UNKNOWN_KEY: &str = "devices.problem.unknown";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub code: u32,
    /// Locale key for what the code means.
    pub meaning_key: &'static str,
    /// Locale key for what to check.
    pub check_key: &'static str,
    /// False for code 0 and for a device the user disabled (code 22).
    pub is_error: bool,
}

impl Problem {
    pub fn meaning(&self) -> String {
        crate::i18n::text(self.meaning_key)
    }

    pub fn check(&self) -> String {
        crate::i18n::text(self.check_key)
    }
}

/// Code 22 is a disabled device, not an error; code 0 means no problem.
pub fn is_error(code: u32) -> bool {
    code != NO_PROBLEM && code != USER_DISABLED
}

pub fn is_disabled(code: u32) -> bool {
    code == USER_DISABLED
}

struct Entry {
    code: u32,
    meaning_key: &'static str,
    check_key: &'static str,
}

const PROBLEMS: &[Entry] = &[
    Entry {
        code: 1,
        meaning_key: "devices.problem.1.meaning",
        check_key: "devices.problem.1.check",
    },
    Entry {
        code: 3,
        meaning_key: "devices.problem.3.meaning",
        check_key: "devices.problem.3.check",
    },
    Entry {
        code: 9,
        meaning_key: "devices.problem.9.meaning",
        check_key: "devices.problem.9.check",
    },
    Entry {
        code: 10,
        meaning_key: "devices.problem.10.meaning",
        check_key: "devices.problem.10.check",
    },
    Entry {
        code: 12,
        meaning_key: "devices.problem.12.meaning",
        check_key: "devices.problem.12.check",
    },
    Entry {
        code: 14,
        meaning_key: "devices.problem.14.meaning",
        check_key: "devices.problem.14.check",
    },
    Entry {
        code: 16,
        meaning_key: "devices.problem.16.meaning",
        check_key: "devices.problem.16.check",
    },
    Entry {
        code: 18,
        meaning_key: "devices.problem.18.meaning",
        check_key: "devices.problem.18.check",
    },
    Entry {
        code: 19,
        meaning_key: "devices.problem.19.meaning",
        check_key: "devices.problem.19.check",
    },
    Entry {
        code: 21,
        meaning_key: "devices.problem.21.meaning",
        check_key: "devices.problem.21.check",
    },
    Entry {
        code: 22,
        meaning_key: "devices.problem.22.meaning",
        check_key: "devices.problem.22.check",
    },
    Entry {
        code: 24,
        meaning_key: "devices.problem.24.meaning",
        check_key: "devices.problem.24.check",
    },
    Entry {
        code: 28,
        meaning_key: "devices.problem.28.meaning",
        check_key: "devices.problem.28.check",
    },
    Entry {
        code: 29,
        meaning_key: "devices.problem.29.meaning",
        check_key: "devices.problem.29.check",
    },
    Entry {
        code: 31,
        meaning_key: "devices.problem.31.meaning",
        check_key: "devices.problem.31.check",
    },
    Entry {
        code: 32,
        meaning_key: "devices.problem.32.meaning",
        check_key: "devices.problem.32.check",
    },
    Entry {
        code: 33,
        meaning_key: "devices.problem.33.meaning",
        check_key: "devices.problem.33.check",
    },
    Entry {
        code: 34,
        meaning_key: "devices.problem.34.meaning",
        check_key: "devices.problem.34.check",
    },
    Entry {
        code: 35,
        meaning_key: "devices.problem.35.meaning",
        check_key: "devices.problem.35.check",
    },
    Entry {
        code: 36,
        meaning_key: "devices.problem.36.meaning",
        check_key: "devices.problem.36.check",
    },
    Entry {
        code: 37,
        meaning_key: "devices.problem.37.meaning",
        check_key: "devices.problem.37.check",
    },
    Entry {
        code: 38,
        meaning_key: "devices.problem.38.meaning",
        check_key: "devices.problem.38.check",
    },
    Entry {
        code: 39,
        meaning_key: "devices.problem.39.meaning",
        check_key: "devices.problem.39.check",
    },
    Entry {
        code: 40,
        meaning_key: "devices.problem.40.meaning",
        check_key: "devices.problem.40.check",
    },
    Entry {
        code: 41,
        meaning_key: "devices.problem.41.meaning",
        check_key: "devices.problem.41.check",
    },
    Entry {
        code: 42,
        meaning_key: "devices.problem.42.meaning",
        check_key: "devices.problem.42.check",
    },
    Entry {
        code: 43,
        meaning_key: "devices.problem.43.meaning",
        check_key: "devices.problem.43.check",
    },
    Entry {
        code: 44,
        meaning_key: "devices.problem.44.meaning",
        check_key: "devices.problem.44.check",
    },
    Entry {
        code: 45,
        meaning_key: "devices.problem.45.meaning",
        check_key: "devices.problem.45.check",
    },
    Entry {
        code: 46,
        meaning_key: "devices.problem.46.meaning",
        check_key: "devices.problem.46.check",
    },
    Entry {
        code: 47,
        meaning_key: "devices.problem.47.meaning",
        check_key: "devices.problem.47.check",
    },
    Entry {
        code: 48,
        meaning_key: "devices.problem.48.meaning",
        check_key: "devices.problem.48.check",
    },
    Entry {
        code: 49,
        meaning_key: "devices.problem.49.meaning",
        check_key: "devices.problem.49.check",
    },
    Entry {
        code: 50,
        meaning_key: "devices.problem.50.meaning",
        check_key: "devices.problem.50.check",
    },
    Entry {
        code: 51,
        meaning_key: "devices.problem.51.meaning",
        check_key: "devices.problem.51.check",
    },
    Entry {
        code: 52,
        meaning_key: "devices.problem.52.meaning",
        check_key: "devices.problem.52.check",
    },
    Entry {
        code: 53,
        meaning_key: "devices.problem.53.meaning",
        check_key: "devices.problem.53.check",
    },
    Entry {
        code: 54,
        meaning_key: "devices.problem.54.meaning",
        check_key: "devices.problem.54.check",
    },
];

/// Description for a problem code, or `None` when the Microsoft document
/// does not cover it.
pub fn describe(code: u32) -> Option<Problem> {
    PROBLEMS
        .iter()
        .find(|entry| entry.code == code)
        .map(|entry| Problem {
            code: entry.code,
            meaning_key: entry.meaning_key,
            check_key: entry.check_key,
            is_error: is_error(code),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENTED: [u32; 38] = [
        1, 3, 9, 10, 12, 14, 16, 18, 19, 21, 22, 24, 28, 29, 31, 32, 33, 34, 35, 36, 37, 38, 39,
        40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54,
    ];

    #[test]
    fn documented_codes_have_meaning_and_check_keys() {
        for code in DOCUMENTED {
            let problem = describe(code).expect("documented code");
            assert_eq!(problem.code, code);
            assert_eq!(
                problem.meaning_key,
                format!("devices.problem.{code}.meaning")
            );
            assert_eq!(problem.check_key, format!("devices.problem.{code}.check"));
            assert_eq!(problem.is_error, is_error(code));
        }
    }

    #[test]
    fn undocumented_codes_return_none() {
        for code in [0, 2, 4, 15, 17, 20, 23, 25, 26, 27, 30, 55, 56, 999] {
            assert!(describe(code).is_none(), "code {code}");
        }
    }

    #[test]
    fn disabled_device_is_not_an_error() {
        assert!(!is_error(NO_PROBLEM));
        assert!(!is_error(USER_DISABLED));
        assert!(!is_disabled(NO_PROBLEM));
        assert!(is_disabled(USER_DISABLED));
        assert!(!describe(USER_DISABLED).expect("code 22").is_error);
        assert!(is_error(10));
        assert!(describe(10).expect("code 10").is_error);
        assert!(is_error(2));
    }
}
