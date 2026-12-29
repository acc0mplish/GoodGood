//! Saving an audit report from the page: the native save dialog, the file
//! name and filter of each format, and writing the encoded bytes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use goodgood_app::report::{self as document_report, Format};
use goodgood_core::{
    audit::report::{Options, save_bytes},
    i18n, tr,
};
use goodgood_document::Font;
use serde::Serialize;

use super::evidence;

/// What came of saving a report file.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Outcome {
    Saved {
        path: String,
        sensitive: bool,
        #[serde(rename = "missingGlyphs")]
        missing_glyphs: usize,
    },
    /// The chosen file appeared since it was picked and was not agreed to be
    /// replaced.
    Exists {
        path: String,
    },
    /// The report on the page is no longer the kept one.
    Refused {
        reason: String,
    },
    Failed {
        error: String,
    },
}

/// The file picked for a report, and whether it is already there.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Picked {
    pub path: String,
    pub exists: bool,
}

fn format_of(name: &str) -> Result<Format, Outcome> {
    Format::from_name(name).ok_or_else(|| Outcome::Failed {
        error: tr!("app.invalidRequest"),
    })
}

fn target_of(path: &str) -> Result<PathBuf, Outcome> {
    if path.trim().is_empty() {
        return Err(Outcome::Failed {
            error: tr!("app.invalidRequest"),
        });
    }
    Ok(PathBuf::from(path))
}

/// The default file name carries the local time of the check, so two reports
/// do not overwrite each other by default, and no account name.
fn default_name(checked_at: i64, format: Format) -> String {
    let at = time::OffsetDateTime::from_unix_timestamp(checked_at.div_euclid(1000))
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let offset = time::UtcOffset::local_offset_at(at).unwrap_or(time::UtcOffset::UTC);
    let at = at.to_offset(offset);
    format!(
        "GoodGood-KISA-{:04}{:02}{:02}-{:02}{:02}{:02}.{}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second(),
        format.extension()
    )
}

/// Options shared with the command line: original values only when asked,
/// a trimmed asset ID, and the local time of the check for the page's header.
fn options(sensitive: bool, asset_id: Option<String>, report_checked_at: i64) -> Options {
    Options {
        include_sensitive: sensitive,
        asset_id: asset_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty()),
        checked_at: crate::cli::local_time(report_checked_at),
        ..Options::default()
    }
}

/// The interface font from the preferences file, exactly as the command line
/// reads it.
pub(super) fn font_from_preferences(app: &crate::native_runtime::Host) -> Font {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("preferences.json"))
        .and_then(|path| goodgood_app::preferences::load(&path).ok())
        .map(|preferences| crate::cli::font_from_preferences(&preferences))
        .unwrap_or(Font::System)
}

/// Picks a destination with the native dialog; None when it is cancelled.
pub(super) fn pick(checked_at: i64, format: &str) -> Result<Option<Picked>, String> {
    let format = Format::from_name(format).ok_or_else(|| tr!("app.invalidRequest"))?;
    let filter = tr!(
        "auditPage.report.filter",
        format = format.extension().to_ascii_uppercase()
    );
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("auditPage.report.title"))
        .add_filter(filter, &[format.extension()])
        .set_file_name(default_name(checked_at, format))
        .save_file()
    else {
        return Ok(None);
    };
    let exists = path.exists();
    Ok(Some(Picked {
        path: path.to_string_lossy().into_owned(),
        exists,
    }))
}

/// Encodes the kept report and writes it through `save_bytes`: a temporary
/// file beside the target replaces it only after the bytes are written.
#[allow(clippy::too_many_arguments)]
pub(super) fn save(
    app: &crate::native_runtime::Host,
    path: &str,
    format: &str,
    sensitive: bool,
    asset_id: Option<String>,
    checked_at: i64,
    overwrite: bool,
    attachments: &[evidence::Attach],
    exceptions: BTreeMap<String, String>,
) -> Outcome {
    let format = match format_of(format) {
        Ok(format) => format,
        Err(outcome) => return outcome,
    };
    let target = match target_of(path) {
        Ok(target) => target,
        Err(outcome) => return outcome,
    };
    let Some(report) = evidence::report_at(checked_at) else {
        return Outcome::Refused {
            reason: tr!("auditPage.report.stale"),
        };
    };
    let mut options = options(sensitive, asset_id, report.checked_at);
    options.exceptions = exceptions;
    let font = font_from_preferences(app);
    let pictures = if matches!(format, Format::Json | Format::Csv) {
        Vec::new()
    } else {
        let attached = match evidence::report_attachments(
            &report,
            report.checked_at,
            attachments,
            sensitive,
        ) {
            Ok(attached) => attached,
            Err(reason) => return Outcome::Refused { reason },
        };
        let mut pictures =
            goodgood_core::audit::evidence::pictures(&report, &i18n::text, &options, &[]);
        pictures.extend(
            attached
                .iter()
                .map(|one| (one.item().to_owned(), one.png().to_vec())),
        );
        pictures
    };
    let output =
        match document_report::encode(format, &report, &i18n::text, &options, &[], &pictures, font)
        {
            Ok(output) => output,
            Err(error) => {
                log::warn!(
                    "audit report not encoded; format={}; error={}",
                    format.extension(),
                    error
                );
                return Outcome::Failed {
                    error: error.to_string(),
                };
            }
        };
    match save_bytes(&target, &output.bytes, overwrite) {
        Ok(()) => {
            log::info!(
                "audit report saved; format={}; bytes={}; missing_glyphs={}",
                format.extension(),
                output.bytes.len(),
                output.missing_glyphs
            );
            Outcome::Saved {
                path: path.to_owned(),
                sensitive,
                missing_glyphs: output.missing_glyphs,
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && !overwrite => {
            Outcome::Exists {
                path: path.to_owned(),
            }
        }
        Err(error) => {
            // The code only: a message could name a person's folder.
            log::warn!(
                "audit report not written; format={}; kind={:?}; os={:?}",
                format.extension(),
                error.kind(),
                error.raw_os_error()
            );
            Outcome::Failed {
                error: error.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use goodgood_app::report::Format;
    use serde_json::json;

    use super::{Outcome, Picked, default_name, format_of, options, target_of};

    #[test]
    fn formats_map_to_their_extensions_and_refuse_unknown_names() {
        for (name, extension) in [
            ("html", "html"),
            ("JSON", "json"),
            ("csv", "csv"),
            ("pdf", "pdf"),
            ("HWPX", "hwpx"),
            ("xlsx", "xlsx"),
        ] {
            let format = format_of(name).expect("known format");
            assert_eq!(format.extension(), extension);
            let default = default_name(0, format);
            assert!(default.starts_with("GoodGood-KISA-"), "{default}");
            assert!(default.ends_with(&format!(".{extension}")), "{default}");
        }
        assert!(matches!(format_of("docx"), Err(Outcome::Failed { .. })));
        assert!(matches!(format_of(""), Err(Outcome::Failed { .. })));
    }

    #[test]
    fn a_report_needs_a_file_name_and_trims_the_asset_id() {
        assert!(target_of("  ").is_err());
        assert!(target_of("report.pdf").is_ok());
        let trimmed = options(false, Some("  SRV-7  ".into()), 0);
        assert!(!trimmed.include_sensitive);
        assert_eq!(trimmed.asset_id.as_deref(), Some("SRV-7"));
        let blank = options(true, Some("   ".into()), 0);
        assert!(blank.include_sensitive);
        assert_eq!(blank.asset_id, None);
        assert_eq!(options(false, None, 0).asset_id, None);
    }

    #[test]
    fn outcomes_read_the_way_the_interface_expects() {
        let saved = serde_json::to_value(Outcome::Saved {
            path: "p.pdf".into(),
            sensitive: true,
            missing_glyphs: 2,
        })
        .unwrap();
        assert_eq!(
            saved,
            json!({"state": "saved", "path": "p.pdf", "sensitive": true, "missingGlyphs": 2})
        );
        assert_eq!(
            serde_json::to_value(Outcome::Exists {
                path: "p.pdf".into()
            })
            .unwrap(),
            json!({"state": "exists", "path": "p.pdf"})
        );
        assert_eq!(
            serde_json::to_value(Picked {
                path: "p.pdf".into(),
                exists: false
            })
            .unwrap(),
            json!({"path": "p.pdf", "exists": false})
        );
    }

    #[test]
    fn the_save_dialog_uses_the_format_extension() {
        // `rfd` opens a native dialog and cannot be driven here; the format
        // to filter mapping is the part the dialog is given.
        for (name, extension) in [
            ("html", "html"),
            ("json", "json"),
            ("csv", "csv"),
            ("pdf", "pdf"),
            ("hwpx", "hwpx"),
            ("xlsx", "xlsx"),
        ] {
            assert_eq!(
                Format::from_name(name).map(Format::extension),
                Some(extension)
            );
        }
    }
}
