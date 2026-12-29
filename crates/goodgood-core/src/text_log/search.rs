//! Finds the next line of a log that matches a problem or text.
use super::index::Index;
use super::line::{Format, Severity, parse};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
const BATCH: usize = 512;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want<'a> {
    Problem,
    Text(&'a str),
}
pub fn next(
    index: &Index,
    format: Format,
    from: Option<usize>,
    forward: bool,
    want: Want<'_>,
    cancel: &AtomicBool,
) -> io::Result<Option<usize>> {
    let needle = match want {
        Want::Text(text) if !text.is_empty() => text.to_lowercase(),
        Want::Text(_) => return Ok(None),
        Want::Problem if matches!(format, Format::Plain) => return Ok(None),
        Want::Problem => String::new(),
    };
    let hit = |line: &str| match want {
        Want::Problem => matches!(
            parse(format, line).severity,
            Some(Severity::Error | Severity::Warning)
        ),
        Want::Text(_) => line.to_lowercase().contains(&needle),
    };
    let total = index.len();
    let mut pos = if forward {
        from.map_or(0, |from| from.saturating_add(1))
    } else {
        from.map_or(total, |from| from.min(total))
    };
    while if forward { pos < total } else { pos > 0 } {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if forward {
            let start = pos;
            let end = pos.saturating_add(BATCH).min(total);
            let lines = index.lines(start..end)?;
            if lines.is_empty() {
                pos = pos.saturating_add(1);
                continue;
            }
            if let Some(offset) = lines.iter().position(|line| hit(line)) {
                return Ok(Some(start.saturating_add(offset)));
            }
            pos = start.saturating_add(lines.len());
        } else {
            let end = pos;
            let start = end.saturating_sub(BATCH);
            let mut cursor = start;
            let mut found = None;
            while cursor < end {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let lines = index.lines(cursor..end)?;
                if lines.is_empty() {
                    break;
                }
                for (offset, line) in lines.iter().enumerate() {
                    if hit(line) {
                        found = Some(cursor.saturating_add(offset));
                    }
                }
                cursor = cursor.saturating_add(lines.len());
            }
            if let Some(found) = found {
                return Ok(Some(found));
            }
            pos = if cursor > start {
                start
            } else {
                end.saturating_sub(1)
            };
        }
    }
    Ok(None)
}
/// Visits lines that contain `needle` (case-insensitive), in file order, up
/// to `limit` matches. Returns how many were visited.
pub fn find_all(
    index: &Index,
    needle: &str,
    limit: usize,
    cancel: &AtomicBool,
    mut visit: impl FnMut(usize, &str),
) -> io::Result<usize> {
    if needle.is_empty() || limit == 0 {
        return Ok(0);
    }
    let needle = needle.to_lowercase();
    let total = index.len();
    let mut pos = 0;
    let mut found = 0;
    while pos < total && found < limit {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let end = pos.saturating_add(BATCH).min(total);
        let lines = index.lines(pos..end)?;
        if lines.is_empty() {
            break;
        }
        for (offset, line) in lines.iter().enumerate() {
            if line.to_lowercase().contains(&needle) {
                visit(pos.saturating_add(offset), line);
                found += 1;
                if found >= limit {
                    break;
                }
            }
        }
        pos = pos.saturating_add(lines.len());
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::{Want, find_all, next};
    use crate::text_log::index::Index;
    use crate::text_log::line::Format;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str, content: &str) -> Self {
            let path = std::env::temp_dir().join(format!("gg-ts-{}-{name}", std::process::id()));
            fs::write(&path, content).unwrap();
            Temp(path)
        }
        fn index(&self) -> Index {
            Index::open(&self.0, &AtomicBool::new(false)).unwrap()
        }
        fn ask(&self, format: Format, from: usize, forward: bool, want: Want<'_>) -> Option<usize> {
            self.ask_from(format, Some(from), forward, want)
        }
        fn ask_from(
            &self,
            format: Format,
            from: Option<usize>,
            forward: bool,
            want: Want<'_>,
        ) -> Option<usize> {
            let cancel = AtomicBool::new(false);
            next(&self.index(), format, from, forward, want, &cancel).unwrap()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    fn log() -> String {
        (0..1500)
            .map(|line| {
                let level = match line {
                    100 | 512 | 1300 => "Error",
                    511 | 1024 => "Warning",
                    _ => "Info",
                };
                format!("2026-12-25 08:00:01, {level} CBS line {line}\n")
            })
            .collect()
    }
    #[test]
    fn finds_next_problem_both_ways() {
        let temp = Temp::new("next", &log());
        let p = |from, forward| temp.ask(Format::Servicing, from, forward, Want::Problem);
        assert_eq!(p(0, true), Some(100));
        assert_eq!(p(100, true), Some(511));
        assert_eq!(p(511, true), Some(512));
        assert_eq!(p(512, true), Some(1024));
        assert_eq!(p(1024, true), Some(1300));
        assert_eq!(p(1300, true), None);
        assert_eq!(p(1499, true), None);
        assert_eq!(p(1500, true), None);
        assert_eq!(p(1499, false), Some(1300));
        assert_eq!(p(1300, false), Some(1024));
        assert_eq!(p(1024, false), Some(512));
        assert_eq!(p(512, false), Some(511));
        assert_eq!(p(511, false), Some(100));
        assert_eq!(p(100, false), None);
        assert_eq!(p(0, false), None);
    }
    #[test]
    fn problem_at_batch_boundary() {
        let temp = Temp::new("boundary", &log());
        let p = |from, forward| temp.ask(Format::Servicing, from, forward, Want::Problem);
        assert_eq!(p(510, true), Some(511));
        assert_eq!(p(511, true), Some(512));
        assert_eq!(p(513, false), Some(512));
        assert_eq!(p(512, false), Some(511));
    }
    #[test]
    fn text_ignores_case_and_empty_is_none() {
        let temp = Temp::new("text", "alpha\nSomething FAILED here\nomega\n");
        let t = |from, forward, text| temp.ask(Format::Servicing, from, forward, Want::Text(text));
        assert_eq!(t(1, false, "ALPHA"), Some(0));
        assert_eq!(t(0, true, "failed"), Some(1));
        assert_eq!(t(0, true, "OMEGA"), Some(2));
        assert_eq!(t(3, false, "something"), Some(1));
        assert_eq!(t(0, true, ""), None);
    }
    #[test]
    fn plain_has_no_problems() {
        let temp = Temp::new("plain", &log());
        assert_eq!(temp.ask(Format::Plain, 0, true, Want::Problem), None);
        assert_eq!(temp.ask(Format::Plain, 1499, false, Want::Problem), None);
    }
    #[test]
    fn backward_search_covers_lines_over_budget() {
        let mut text = String::new();
        for number in 0..300 {
            let level = if matches!(number, 280 | 290) {
                "Error"
            } else {
                "Info"
            };
            let prefix = format!("2026-12-25 08:00:01, {level} CBS line {number} ");
            text.push_str(&prefix);
            let pad = (60usize * 1024).saturating_sub(prefix.len());
            text.push_str(&"a".repeat(pad));
            text.push('\n');
        }
        let temp = Temp::new("budget", &text);
        let found = temp.ask(Format::Servicing, 300, false, Want::Problem);
        assert_eq!(found, Some(290));
    }
    #[test]
    fn none_starts_at_first_or_last_line() {
        let temp = Temp::new("none", &log());
        let f = Format::Servicing;
        assert_eq!(temp.ask_from(f, None, true, Want::Problem), Some(100));
        assert_eq!(temp.ask_from(f, None, false, Want::Problem), Some(1300));
        let text = Temp::new("none-text", "first\nsecond\n");
        assert_eq!(text.ask_from(f, None, true, Want::Text("first")), Some(0));
        assert_eq!(text.ask_from(f, None, false, Want::Text("second")), Some(1));
        assert_eq!(text.ask_from(f, None, false, Want::Text("absent")), None);
    }
    #[test]
    fn find_all_lists_matching_lines_in_order_up_to_limit() {
        let temp = Temp::new("all", "alpha\nFailed ONE\nbeta\nFAILED two\nomega\n");
        let index = temp.index();
        let cancel = AtomicBool::new(false);
        let mut found = Vec::new();
        let count = find_all(&index, "failed", 10, &cancel, |line, text| {
            found.push((line, text.to_owned()));
        })
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(found[0].0, 1);
        assert_eq!(found[1].0, 3);
        assert!(found[1].1.contains("two"));
        let mut capped = Vec::new();
        let count = find_all(&index, "failed", 1, &cancel, |line, _| capped.push(line)).unwrap();
        assert_eq!((count, capped), (1, vec![1]));
        let mut none = Vec::new();
        let count = find_all(&index, "", 5, &cancel, |line, _| none.push(line)).unwrap();
        assert_eq!(count, 0);
        assert!(none.is_empty());
        let cancelled = AtomicBool::new(true);
        let err = find_all(&index, "failed", 5, &cancelled, |_, _| {}).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    }

    #[test]
    fn cancel_interrupts_batches() {
        let temp = Temp::new("cancel", &log());
        let index = temp.index();
        let c = AtomicBool::new(true);
        let f = Format::Servicing;
        for (from, forward) in [
            (None, true),
            (None, false),
            (Some(0), true),
            (Some(1499), false),
        ] {
            let err = next(&index, f, from, forward, Want::Problem, &c).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
        }
    }
    #[test]
    fn backward_cancel_checks_before_lines() {
        let temp = Temp::new("cancel-backward", &log());
        let index = temp.index();
        let c = AtomicBool::new(true);
        let err = next(
            &index,
            Format::Servicing,
            Some(1500),
            false,
            Want::Problem,
            &c,
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    }
}
