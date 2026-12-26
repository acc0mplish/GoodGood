//! Turns a `Filter` into the query Windows evaluates.
use super::{Audit, Filter, Level};
/// Why a filter cannot be written as a query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    TooMany,
    Range,
    Name,
}
/// Most comparisons one query may contain.
pub const MOST_TERMS: usize = 20;
/// Builds the Windows XPath condition for `filter`.
///
/// Levels and audits share one `or` group. Windows XPath has no `not()`, so a
/// query for Information can also match audit events; the result may be wider
/// than the rule, and exact results are filtered with `admits_kind`.
pub fn xpath(filter: &Filter) -> Result<String, Invalid> {
    let sections = [
        kinds(&filter.levels, &filter.audits),
        ids(&filter.ids)?,
        without_ids(&filter.without_ids),
        providers(&filter.providers, false)?,
        providers(&filter.without_providers, true)?,
        time(filter.from, filter.to)?,
    ];
    let terms: usize = sections.iter().map(|(_, n)| n).sum();
    if terms > MOST_TERMS {
        return Err(Invalid::TooMany);
    }
    let parts: Vec<&str> = sections
        .iter()
        .map(|(s, _)| s.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        Ok("*".to_string())
    } else {
        Ok(format!("*[System[{}]]", parts.join(" and ")))
    }
}
fn unique<T: PartialEq>(items: &[T]) -> Vec<&T> {
    let mut out: Vec<&T> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}
fn join<T: AsRef<str>>(cmp: &[T], sep: &str) -> String {
    if cmp.is_empty() {
        return String::new();
    }
    let text: Vec<&str> = cmp.iter().map(AsRef::as_ref).collect();
    format!("({})", text.join(sep))
}
fn level_terms(list: &[Level]) -> Vec<&'static str> {
    let mut cmp: Vec<&str> = Vec::new();
    for level in unique(list) {
        let items: &[&str] = match level {
            Level::Critical => &["Level=1"],
            Level::Error => &["Level=2"],
            Level::Warning => &["Level=3"],
            Level::Information => &["Level=4", "Level=0"],
            Level::Verbose => &["Level=5"],
        };
        cmp.extend_from_slice(items);
    }
    cmp
}
fn audit_terms(list: &[Audit]) -> Vec<&'static str> {
    unique(list)
        .into_iter()
        .map(|audit| match audit {
            Audit::Success => "band(Keywords,9007199254740992)",
            Audit::Failure => "band(Keywords,4503599627370496)",
        })
        .collect()
}
fn kinds(levels: &[Level], audits: &[Audit]) -> (String, usize) {
    let mut cmp = level_terms(levels);
    let mut audit = audit_terms(audits);
    cmp.append(&mut audit);
    (join(&cmp, " or "), cmp.len())
}
fn ids(ranges: &[(u16, u16)]) -> Result<(String, usize), Invalid> {
    let mut cmp: Vec<String> = Vec::new();
    let mut terms = 0usize;
    for &(start, end) in unique(ranges) {
        if start > end {
            return Err(Invalid::Range);
        }
        if start == end {
            cmp.push(format!("EventID={start}"));
            terms += 1;
        } else {
            cmp.push(format!("(EventID>={start} and EventID<={end})"));
            terms += 2;
        }
    }
    Ok((join(&cmp, " or "), terms))
}
fn without_ids(list: &[u16]) -> (String, usize) {
    let cmp: Vec<String> = unique(list)
        .into_iter()
        .map(|id| format!("EventID!={id}"))
        .collect();
    (join(&cmp, " and "), cmp.len())
}
fn quote(name: &str) -> Result<String, Invalid> {
    let (single, double) = (name.contains('\''), name.contains('"'));
    if name.is_empty() || name.chars().any(char::is_control) || (single && double) {
        return Err(Invalid::Name);
    }
    let quote = if single { '"' } else { '\'' };
    Ok(format!("{quote}{name}{quote}"))
}
fn providers(list: &[String], exclude: bool) -> Result<(String, usize), Invalid> {
    let op = if exclude { "!=" } else { "=" };
    let join_with = if exclude { " and " } else { " or " };
    let mut cmp: Vec<String> = Vec::new();
    for name in unique(list) {
        cmp.push(format!("@Name{op}{}", quote(name)?));
    }
    if cmp.is_empty() {
        return Ok((String::new(), 0));
    }
    Ok((format!("Provider[{}]", cmp.join(join_with)), cmp.len()))
}
fn time(from: Option<i64>, to: Option<i64>) -> Result<(String, usize), Invalid> {
    if from.zip(to).is_some_and(|(f, t)| f > t) {
        return Err(Invalid::Range);
    }
    let mut cmp: Vec<String> = Vec::new();
    if let Some(f) = from {
        cmp.push(format!("@SystemTime>='{}'", utc(f)));
    }
    if let Some(t) = to {
        cmp.push(format!("@SystemTime<='{}'", utc(t)));
    }
    if cmp.is_empty() {
        return Ok((String::new(), 0));
    }
    Ok((format!("TimeCreated[{}]", cmp.join(" and ")), cmp.len()))
}
fn utc(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    let hour = rem / 3_600_000;
    let minute = rem / 60_000 % 60;
    let second = rem / 1_000 % 60;
    let milli = rem % 1_000;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z")
}
#[cfg(test)]
mod tests {
    use super::{Invalid, MOST_TERMS, xpath};
    use crate::event_log::{Audit, Filter, Level};
    fn check(filter: &Filter, want: &str) {
        assert_eq!(xpath(filter), Ok(format!("*[System[{want}]]")));
    }
    fn make(build: impl FnOnce(&mut Filter)) -> Filter {
        let mut filter = Filter::default();
        build(&mut filter);
        filter
    }
    fn provider(name: &str) -> Filter {
        make(|f| f.providers = vec![name.to_string()])
    }
    #[test]
    fn empty_levels_audits() {
        assert_eq!(xpath(&Filter::default()), Ok("*".to_string()));
        let info = make(|f| f.levels = vec![Level::Information]);
        check(&info, "(Level=4 or Level=0)");
        let ok = make(|f| f.audits = vec![Audit::Success]);
        check(&ok, "(band(Keywords,9007199254740992))");
        let fail = make(|f| f.audits = vec![Audit::Failure]);
        check(&fail, "(band(Keywords,4503599627370496))");
    }
    #[test]
    fn levels_and_audits_share_one_or_group() {
        let levels_only = make(|f| f.levels = vec![Level::Error, Level::Warning]);
        check(&levels_only, "(Level=2 or Level=3)");
        let audits_only = make(|f| f.audits = vec![Audit::Failure]);
        check(&audits_only, "(band(Keywords,4503599627370496))");
        let both = make(|f| {
            f.levels = vec![Level::Error, Level::Warning];
            f.audits = vec![Audit::Failure];
        });
        check(
            &both,
            "(Level=2 or Level=3 or band(Keywords,4503599627370496))",
        );
        assert_eq!(xpath(&Filter::default()), Ok("*".to_string()));
    }
    #[test]
    fn ids_ranges_and_time() {
        let ids = make(|f| f.ids = vec![(5, 5), (7, 9)]);
        check(&ids, "(EventID=5 or (EventID>=7 and EventID<=9))");
        let ids = make(|f| f.ids = vec![(9, 7)]);
        assert_eq!(xpath(&ids), Err(Invalid::Range));
        let time = make(|f| {
            f.from = Some(10);
            f.to = Some(5);
        });
        assert_eq!(xpath(&time), Err(Invalid::Range));
        let cases = [
            (0, "1970-01-01T00:00:00.000Z"),
            (1_709_251_199_999, "2024-02-29T23:59:59.999Z"),
            (951_868_800_000, "2000-03-01T00:00:00.000Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
        ];
        for (ms, text) in cases {
            let time = make(|f| f.from = Some(ms));
            check(&time, &format!("TimeCreated[@SystemTime>='{text}']"));
        }
        let to = make(|f| f.to = Some(0));
        check(&to, "TimeCreated[@SystemTime<='1970-01-01T00:00:00.000Z']");
    }
    #[test]
    fn provider_quoting() {
        check(&provider("plain"), "Provider[@Name='plain']");
        check(&provider("it's"), "Provider[@Name=\"it's\"]");
        check(&provider("a\"b"), "Provider[@Name='a\"b']");
        for bad in ["a'b\"c", "a\nb", ""] {
            assert_eq!(xpath(&provider(bad)), Err(Invalid::Name));
        }
    }
    #[test]
    fn all_parts_duplicates_and_term_limit() {
        let all = Filter {
            levels: vec![Level::Critical, Level::Error],
            audits: vec![Audit::Failure],
            ids: vec![(5, 5), (7, 9)],
            without_ids: vec![1, 2],
            providers: vec!["a".into(), "b".into()],
            without_providers: vec!["c".into()],
            from: Some(1_798_243_200_000),
            to: Some(1_798_329_600_000),
        };
        let want = "(Level=1 or Level=2 or band(Keywords,4503599627370496)) and (EventID=5 or (EventID>=7 and EventID<=9)) and (EventID!=1 and EventID!=2) and Provider[@Name='a' or @Name='b'] and Provider[@Name!='c'] and TimeCreated[@SystemTime>='2026-12-26T00:00:00.000Z' and @SystemTime<='2026-12-27T00:00:00.000Z']";
        check(&all, want);
        let dup = Filter {
            levels: vec![Level::Error, Level::Error, Level::Critical],
            audits: vec![Audit::Success, Audit::Success],
            ids: vec![(5, 5), (5, 5)],
            without_ids: vec![1, 1],
            providers: vec!["a".into(), "a".into()],
            without_providers: vec!["c".into(), "c".into()],
            ..Default::default()
        };
        let want = "(Level=2 or Level=1 or band(Keywords,9007199254740992)) and (EventID=5) and (EventID!=1) and Provider[@Name='a'] and Provider[@Name!='c']";
        check(&dup, want);
        let fill = |count: u16| Filter {
            ids: (1..=count).map(|id| (id, id)).collect(),
            ..Default::default()
        };
        assert!(xpath(&fill(MOST_TERMS as u16)).is_ok());
        assert_eq!(xpath(&fill(MOST_TERMS as u16 + 1)), Err(Invalid::TooMany));
    }
}
