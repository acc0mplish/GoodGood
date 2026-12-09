//! The search box's field qualifiers: `state:listen`, `port:443`, `cpu>50`.
//!
//! A word is a qualifier only when its key is one the page knows, so a path such
//! as `c:\tools` or any other text with a colon keeps searching as plain text. A
//! query with no qualifier is returned untouched, so existing searches behave as
//! they did.

/// How a qualifier compares its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    /// `key:value`: the field contains the value (a number field must equal it).
    Has,
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Qualifier {
    pub key: String,
    pub op: Op,
    /// Lowercase, without the quotes that held it together.
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Query {
    /// What is left for the plain search, trimmed and lowercase.
    pub text: String,
    pub qualifiers: Vec<Qualifier>,
}

/// Words split on spaces; a double quote holds spaces inside one word.
fn words(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in raw.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(word);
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

pub(super) fn parse(raw: &str, known: &[&str]) -> Query {
    let plain = raw.trim().to_lowercase();
    let mut qualifiers = Vec::new();
    let mut rest = Vec::new();
    for word in words(raw) {
        let split = word
            .char_indices()
            .find_map(|(at, _)| operator(&word, at).map(|found| (at, found)));
        let qualifier = split.and_then(|(at, (op, len))| {
            let key = word[..at].to_lowercase();
            let value = word[at + len..].trim().to_lowercase();
            (known.contains(&key.as_str()) && !value.is_empty()).then_some(Qualifier {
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
            if !numeric.is_empty() {
                return match q.value.parse::<f64>() {
                    Ok(value) => numeric.iter().any(|n| match q.op {
                        Op::Has | Op::Eq => (n - value).abs() < f64::EPSILON,
                        Op::Gt => *n > value,
                        Op::Ge => *n >= value,
                        Op::Lt => *n < value,
                        Op::Le => *n <= value,
                    }),
                    Err(_) => false,
                };
            }
            texts(&q.key).iter().any(|text| match q.op {
                Op::Eq => *text == q.value,
                // Ordering a text field has no meaning: it never matches.
                Op::Gt | Op::Ge | Op::Lt | Op::Le => false,
                Op::Has => text.contains(&q.value),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Op, parse};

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
}
