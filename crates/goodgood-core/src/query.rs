//! The search box's field qualifiers: `state:listen`, `port:443`, `cpu>50`.
//!
//! A word is a qualifier only when its key is one the page knows, so a path such
//! as `c:\tools` or any other text with a colon keeps searching as plain text. A
//! query with no qualifier is returned untouched, so existing searches behave as
//! they did.

/// A number with an optional unit: `50`, `50%`, `1.5g`, `500mb`. `k`, `m`, `g` and `t`
/// (each with an optional `b` or `ib`) scale by 1024, so sizes read as the
/// interface shows them.
pub(crate) fn number(value: &str) -> Option<f64> {
    let value = value.trim();
    let value = value.strip_suffix('%').unwrap_or(value);
    // A plain figure, in any form Rust reads (`5`, `+5`, `1e3`, `.5`).
    if let Ok(figure) = value.parse::<f64>()
        && figure.is_finite()
    {
        return Some(figure);
    }
    // A hexadecimal figure, as the inspector shows ids and addresses.
    if let Some(hex) = value.strip_prefix("0x") {
        return u64::from_str_radix(hex, 16)
            .ok()
            .map(|figure| figure as f64);
    }
    let digits = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    let (figure, unit) = value.split_at(digits);
    // One `b` or `ib` may follow the scale letter.
    let unit = unit
        .strip_suffix("ib")
        .or_else(|| unit.strip_suffix('b'))
        .unwrap_or(unit);
    let scale = match unit {
        "" => 1.,
        "k" => 1024.,
        "m" => 1024. * 1024.,
        "g" => 1024. * 1024. * 1024.,
        "t" => 1024f64.powi(4),
        _ => return None,
    };
    figure.parse::<f64>().ok().map(|figure| figure * scale)
}

/// How a qualifier compares its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `key:value`: the field contains the value (a number field must equal it).
    Has,
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
    /// `key:10..50`: from the first figure to the second, both included.
    Range,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Qualifier {
    /// `-key:value` or `!key:value`: the rows the condition does not match.
    pub negate: bool,
    /// The value was quoted: a comma in it is a comma, not another choice.
    pub literal: bool,
    pub key: String,
    pub op: Op,
    /// Lowercase, without the quotes that held it together.
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// What is left for the plain search, trimmed and lowercase.
    pub text: String,
    pub qualifiers: Vec<Qualifier>,
}

/// Words split on spaces; a double quote holds spaces inside one word. Each
/// comes with whether it had a quote: its commas are then part of the value.
fn words(raw: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut had_quote = false;
    let mut started = false;
    for c in raw.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                had_quote = true;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push((std::mem::take(&mut word), had_quote));
                    started = false;
                    had_quote = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push((word, had_quote));
    }
    out
}

/// The operator that starts at `at` in `word`, with its length.
fn operator(word: &str, at: usize) -> Option<(Op, usize)> {
    let rest = &word[at..];
    [
        (">=", Op::Ge),
        ("<=", Op::Le),
        (":", Op::Has),
        ("=", Op::Eq),
        (">", Op::Gt),
        ("<", Op::Lt),
    ]
    .into_iter()
    .find(|(symbol, _)| rest.starts_with(symbol))
    .map(|(symbol, op)| (op, symbol.len()))
}

/// Splits a search box string into its field conditions and the remaining text.
///
/// A word is a condition only when its key is in `known`; the rest stays text.
pub fn parse(raw: &str, known: &[&str]) -> Query {
    let plain = raw.trim().to_lowercase();
    let mut qualifiers = Vec::new();
    let mut rest = Vec::new();
    for (word, literal) in words(raw) {
        let split = word
            .char_indices()
            .find_map(|(at, _)| operator(&word, at).map(|found| (at, found)));
        let qualifier = split.and_then(|(at, (op, len))| {
            let key = word[..at].to_lowercase();
            let (negate, key) = match key.strip_prefix(['-', '!']) {
                Some(key) => (true, key.to_owned()),
                None => (false, key),
            };
            let mut value = word[at + len..].trim().to_lowercase();
            // `pid:>100` reads as `pid>100`.
            let mut op = op;
            if op == Op::Has
                && let Some((inner, skip)) =
                    operator(&value, 0).filter(|(inner, _)| *inner != Op::Has)
            {
                op = inner;
                value = value[skip..].trim().to_owned();
            }
            // `cpu:10..50` is one range, so a negated one leaves out all of it.
            if op == Op::Has
                && !literal
                && let Some((low, high)) = value.split_once("..")
                // `1...5` is not a range from 1 to .5.
                && !high.starts_with('.')
                && number(low).is_some()
                && number(high).is_some()
            {
                op = Op::Range;
            }
            // Longer names for the same field: `memory` is `mem`.
            let alias = match key.as_str() {
                "memory" => "mem",
                "command" => "cmd",
                "description" => "desc",
                _ => "",
            };
            let key =
                if !alias.is_empty() && !known.contains(&key.as_str()) && known.contains(&alias) {
                    alias.to_owned()
                } else {
                    key
                };
            // A value of only commas (`state:,`) names nothing: plain text.
            let named =
                !matches!(op, Op::Has | Op::Eq) || alternatives(&value, literal).next().is_some();
            (known.contains(&key.as_str()) && !value.is_empty() && named).then_some(Qualifier {
                negate,
                literal,
                key,
                op,
                value,
            })
        });
        match qualifier {
            Some(qualifier) => qualifiers.push(qualifier),
            None => rest.push(word),
        }
    }
    if qualifiers.is_empty() {
        return Query {
            text: plain,
            qualifiers,
        };
    }
    Query {
        text: rest.join(" ").to_lowercase(),
        qualifiers,
    }
}

impl Query {
    /// Whether a row passes every qualifier. `texts` gives a field's lowercase
    /// text values, `numbers` its numeric values; a key that is only text or only
    /// a number leaves the other empty.
    pub fn passes(
        &self,
        texts: impl Fn(&str) -> Vec<String>,
        numbers: impl Fn(&str) -> Vec<f64>,
    ) -> bool {
        self.qualifiers.iter().all(|q| {
            let numeric = numbers(&q.key);
            let found = if numeric.is_empty() {
                text_holds(q, &texts(&q.key))
            } else if q.negate {
                numeric.iter().any(|n| number_holds(q, *n))
            } else {
                // One value of the field must meet every condition on that key, so
                // `port>=1024 port<2000` is a range, not two separate checks.
                numeric.iter().any(|n| {
                    self.qualifiers
                        .iter()
                        .filter(|other| other.key == q.key && !other.negate)
                        .all(|other| number_holds(other, *n))
                })
            };
            found != q.negate
        })
    }
}

/// The alternatives of a value: `listen,established` is either.
fn alternatives(value: &str, literal: bool) -> Box<dyn Iterator<Item = &str> + '_> {
    if literal {
        Box::new(std::iter::once(value.trim()).filter(|part| !part.is_empty()))
    } else {
        Box::new(
            value
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty()),
        )
    }
}

fn number_holds(q: &Qualifier, n: f64) -> bool {
    let holds = |value: &str| match number(value) {
        Some(value) => match q.op {
            Op::Has | Op::Eq => (n - value).abs() < f64::EPSILON,
            Op::Gt => n > value,
            Op::Ge => n >= value,
            Op::Lt => n < value,
            Op::Le => n <= value,
            Op::Range => false,
        },
        None => false,
    };
    if q.op == Op::Range {
        return q.value.split_once("..").is_some_and(|(low, high)| {
            matches!((number(low), number(high)), (Some(a), Some(b)) if n >= a.min(b) && n <= a.max(b))
        });
    }
    match q.op {
        Op::Has | Op::Eq => alternatives(&q.value, q.literal).any(holds),
        _ => holds(&q.value),
    }
}

fn text_holds(q: &Qualifier, values: &[String]) -> bool {
    // Spaces are ignored on both sides: `"time wait"` finds `timeWait`.
    let squeeze = |text: &str| text.split_whitespace().collect::<String>();
    let wanted: Vec<String> = alternatives(&q.value, q.literal).map(squeeze).collect();
    values.iter().any(|text| {
        let text = squeeze(text);
        match q.op {
            Op::Eq => wanted.contains(&text),
            // Ordering a text field has no meaning: it never matches.
            Op::Gt | Op::Ge | Op::Lt | Op::Le => false,
            Op::Has | Op::Range => wanted.iter().any(|value| text.contains(value.as_str())),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Op, number, parse};

    const KEYS_NUM: [&str; 1] = ["cpu"];
    const KEYS: [&str; 3] = ["state", "port", "cpu"];

    #[test]
    fn a_query_without_qualifiers_is_left_as_typed() {
        for plain in ["  Chrome ", "c:\\tools", "a  b", "foo:bar", "unknown>1", ""] {
            let query = parse(plain, &KEYS);
            assert!(query.qualifiers.is_empty());
            assert_eq!(query.text, plain.trim().to_lowercase());
        }
    }

    #[test]
    fn known_keys_become_qualifiers_and_the_rest_stays_text() {
        let query = parse("Chrome STATE:Listen port>=80 cpu<2.5", &KEYS);
        assert_eq!(query.text, "chrome");
        let found = query
            .qualifiers
            .iter()
            .map(|q| (q.key.as_str(), q.op, q.value.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                ("state", Op::Has, "listen"),
                ("port", Op::Ge, "80"),
                ("cpu", Op::Lt, "2.5"),
            ]
        );
    }

    #[test]
    fn quotes_hold_a_value_with_spaces_and_an_empty_value_is_plain_text() {
        let query = parse("state:\"time wait\" port: cpu=", &KEYS);
        assert_eq!(query.qualifiers.len(), 1);
        assert_eq!(query.qualifiers[0].value, "time wait");
        assert_eq!(query.text, "port: cpu=");
    }

    #[test]
    fn qualifiers_compare_numbers_by_value_and_text_by_substring() {
        let query = parse("port>=80 state:est", &KEYS);
        let texts = |key: &str| match key {
            "state" => vec!["established".to_owned()],
            _ => vec![],
        };
        assert!(query.passes(texts, |key| if key == "port" { vec![443.] } else { vec![] }));
        assert!(!query.passes(texts, |key| if key == "port" { vec![22.] } else { vec![] }));
        // A text field cannot be ordered.
        assert!(!parse("state>a", &KEYS).passes(texts, |_| vec![]));
        // Equality on a number is exact: 80 is not 8080.
        assert!(!parse("port:80", &KEYS).passes(|_| vec![], |_| vec![8080.]));
        assert!(parse("port:80", &KEYS).passes(|_| vec![], |_| vec![80.]));
    }

    #[test]
    fn several_conditions_on_one_numeric_key_must_hold_for_the_same_value() {
        let range = parse("port>=1024 port<2000", &KEYS);
        // Local 50000 and remote 443: neither is in the range.
        assert!(!range.passes(|_| vec![], |_| vec![50000., 443.]));
        assert!(range.passes(|_| vec![], |_| vec![50000., 1500.]));
    }

    #[test]
    fn a_comparison_after_the_colon_and_spaced_values_are_understood() {
        let query = parse("port:>100 state:\"time wait\"", &KEYS);
        assert_eq!(query.qualifiers[0].op, Op::Gt);
        assert_eq!(query.qualifiers[0].value, "100");
        let texts = |_: &str| vec!["timewait".to_owned()];
        assert!(query.passes(texts, |key| if key == "port" { vec![200.] } else { vec![] }));
        // Non-ASCII text parses without cutting a character.
        let korean = parse("상태:종료 대기 state:종료 대기", &KEYS);
        assert_eq!(korean.qualifiers.len(), 1);
        assert_eq!(korean.text, "상태:종료 대기 대기");
    }

    #[test]
    fn numbers_read_units_and_percent_signs() {
        assert_eq!(number("50"), Some(50.));
        assert_eq!(number("50%"), Some(50.));
        assert_eq!(number("1.5"), Some(1.5));
        assert_eq!(number("2k"), Some(2048.));
        assert_eq!(
            number("500MB".to_lowercase().as_str()),
            Some(500. * 1048576.)
        );
        assert_eq!(number("1gib"), Some(1073741824.));
        assert_eq!(number("+5"), Some(5.));
        assert_eq!(number("1e3"), Some(1000.));
        assert_eq!(number(".5"), Some(0.5));
        assert_eq!(number("3kb"), Some(3072.));
        assert_eq!(number("3mib"), Some(3. * 1048576.));
        for bad in [
            "", "abc", "5x", "m", "1..2m", "5bb", "5ib b", "5kibib", "5kbib", "5ibb",
        ] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_leading_minus_or_bang_negates_and_commas_offer_alternatives() {
        let query = parse("-state:listen !port:80 state:a,b", &KEYS);
        assert_eq!(query.qualifiers.len(), 3);
        assert!(query.qualifiers[0].negate && query.qualifiers[1].negate);
        assert!(!query.qualifiers[2].negate);
        // A minus before an unknown key is ordinary text, and `-5` stays one.
        assert!(parse("-nope:1 -5", &KEYS).qualifiers.is_empty());

        let texts = |_: &str| vec!["established".to_owned()];
        let none = |_: &str| Vec::<f64>::new();
        assert!(parse("state:listen,establ", &KEYS).passes(texts, none));
        assert!(!parse("state:listen,closed", &KEYS).passes(texts, none));
        assert!(!parse("-state:establ", &KEYS).passes(texts, none));
        assert!(parse("-state:listen", &KEYS).passes(texts, none));
        let ports = |key: &str| {
            if key == "port" {
                vec![80., 443.]
            } else {
                vec![]
            }
        };
        assert!(parse("port:80,8080", &KEYS).passes(none_text, ports));
        assert!(!parse("-port:443", &KEYS).passes(none_text, ports));
        assert!(parse("-port:22,23", &KEYS).passes(none_text, ports));
        // A negated range excludes a row with any value in it.
        assert!(!parse("-port>=400", &KEYS).passes(none_text, ports));
    }

    fn none_text(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn quoted_values_keep_their_commas_and_empty_alternatives_are_plain_text() {
        let texts = |_: &str| vec!["contoso, inc.".to_owned()];
        let none = |_: &str| Vec::<f64>::new();
        // Quoted: one value with a comma. Unquoted: two choices.
        assert!(parse("state:\"contoso, inc.\"", &KEYS).passes(texts, none));
        assert!(!parse("state:\"inc.,zzz\"", &KEYS).passes(texts, none));
        assert!(parse("state:zzz,inc.", &KEYS).passes(texts, none));
        // Nothing to name: ordinary text, so it does not negate to "everything".
        for plain in ["state:,", "-state:,", "state:,,"] {
            let query = parse(plain, &KEYS);
            assert!(query.qualifiers.is_empty(), "{plain}");
        }
        // Double prefixes are not conditions, and `=` takes alternatives.
        assert!(parse("--state:x", &KEYS).qualifiers.is_empty());
        let established = |_: &str| vec!["established".to_owned()];
        assert!(parse("state=established,closed", &KEYS).passes(established, none));
        assert!(!parse("state=establ", &KEYS).passes(established, none));
    }

    #[test]
    fn ranges_hex_figures_and_long_key_names() {
        let none = |_: &str| Vec::<String>::new();
        let cpu = |n: f64| move |_: &str| vec![n];
        assert!(parse("cpu:10..50", &KEYS_NUM).passes(none, cpu(10.)));
        assert!(parse("cpu:10..50", &KEYS_NUM).passes(none, cpu(50.)));
        assert!(!parse("cpu:10..50", &KEYS_NUM).passes(none, cpu(50.5)));
        // A negated range leaves out the whole range, not each bound apart.
        assert!(!parse("-cpu:10..50", &KEYS_NUM).passes(none, cpu(30.)));
        assert!(parse("-cpu:10..50", &KEYS_NUM).passes(none, cpu(60.)));
        assert!(parse("-cpu:10..50", &KEYS_NUM).passes(none, cpu(5.)));
        assert!(parse("mem:1m..2m", &["mem"]).passes(none, cpu(1.5 * 1048576.)));
        // Not figures on both sides: ordinary text of the field.
        let path = |_: &str| vec!["a..b".to_owned()];
        assert!(parse("path:a..b", &["path"]).passes(path, |_| Vec::new()));
        // Either order, and a third dot is no range.
        assert!(parse("cpu:50..10", &KEYS_NUM).passes(none, cpu(30.)));
        assert!(parse("cpu:1...5", &KEYS_NUM).qualifiers[0].op != Op::Range);
        assert!(parse("cpu:\"10..50\"", &KEYS_NUM).qualifiers[0].op != Op::Range);
        assert!(parse("cpu:-10..5", &KEYS_NUM).passes(none, cpu(-3.)));
        assert!(parse("cpu:1.5..2.5", &KEYS_NUM).passes(none, cpu(2.)));
        // Together with another condition on the same field.
        let both = parse("cpu:10..50 -cpu:20..30", &KEYS_NUM);
        assert!(both.passes(none, cpu(15.)));
        assert!(!both.passes(none, cpu(25.)));
        assert!(both.passes(none, cpu(40.)));
        assert!(!parse("cpu:10..50 cpu>20", &KEYS_NUM).passes(none, cpu(15.)));
        let alias = parse("-memory>1", &["mem"]);
        assert_eq!(
            (alias.qualifiers[0].negate, alias.qualifiers[0].key.as_str()),
            (true, "mem")
        );
        assert_eq!(number("0X1F"), None);
        assert!(parse("PID:0X1F4", &["pid"]).passes(none, cpu(500.)));
        // Hex.
        assert_eq!(number("0x1f4"), Some(500.));
        assert!(parse("pid:0x1f4", &["pid"]).passes(none, cpu(500.)));
        assert_eq!(number("0xzz"), None);
        // Long names resolve only when the page lacks the long one itself.
        assert_eq!(parse("memory>1", &["mem"]).qualifiers[0].key, "mem");
        assert_eq!(parse("command:x", &["cmd"]).qualifiers[0].key, "cmd");
        assert_eq!(
            parse("command:x", &["command"]).qualifiers[0].key,
            "command"
        );
        assert!(parse("description:x", &["name"]).qualifiers.is_empty());
    }
}
