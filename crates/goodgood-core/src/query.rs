//! The search box's field qualifiers: `state:listen`, `port:443`, `cpu>50`.
//!
//! A word is a qualifier only when its key is one the page knows, so a path such
//! as `c:\tools` or any other text with a colon keeps searching as plain text. A
//! query with no qualifier is returned untouched, so existing searches behave as
//! they did.

pub mod regex;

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
    /// The value was quoted: it matches the whole field value, and a comma in
    /// it is a comma rather than another choice.
    pub literal: bool,
    pub key: String,
    pub op: Op,
    /// The figures of `value` read once: each choice of `a,b`, both ends of a
    /// range, or the one figure a comparison uses. Empty for a text value.
    pub figures: Vec<f64>,
    /// Lowercase, without the quotes that held it together.
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// What is left for the plain search, trimmed and lowercase.
    pub text: String,
    pub qualifiers: Vec<Qualifier>,
    /// How the conditions join when the query uses `or` or parentheses; `None`
    /// means every condition must hold.
    pub expr: Option<Node>,
}

/// A condition expression: `a or (b and c)`.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// The condition at this index of `Query::qualifiers`.
    Cond(usize),
    Not(Box<Node>),
    And(Vec<Node>),
    Or(Vec<Node>),
}

/// A word of the query: its text, whether it was quoted, and its trailing `)`.
type Word = (String, bool, usize);

/// Words split on spaces; a double quote holds spaces inside one word. Each
/// comes with whether it had a quote (its commas are then part of the value)
/// and how many `)` end it outside any quote.
fn words(raw: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut had_quote = false;
    let mut tail = 0;
    let mut started = false;
    for c in raw.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                had_quote = true;
                tail = 0;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push((std::mem::take(&mut word), had_quote, tail));
                    started = false;
                    had_quote = false;
                    tail = 0;
                }
            }
            c => {
                word.push(c);
                tail = if c == ')' && !quoted { tail + 1 } else { 0 };
                started = true;
            }
        }
    }
    if started {
        out.push((word, had_quote, tail));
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

/// The condition a word makes, when its key is one the page knows.
fn qualifier_of(word: &str, literal: bool, known: &[&str]) -> Option<Qualifier> {
    let split = word
        .char_indices()
        .find_map(|(at, _)| operator(word, at).map(|found| (at, found)));
    split.and_then(|(at, (op, len))| {
        let key = word[..at].to_lowercase();
        let (negate, key) = match key.strip_prefix(['-', '!']) {
            Some(key) => (true, key.to_owned()),
            None => (false, key),
        };
        let mut value = word[at + len..].trim().to_lowercase();
        // `pid:>100` reads as `pid>100`.
        let mut op = op;
        if op == Op::Has
            && let Some((inner, skip)) = operator(&value, 0).filter(|(inner, _)| *inner != Op::Has)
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
        let key = if !alias.is_empty() && !known.contains(&key.as_str()) && known.contains(&alias) {
            alias.to_owned()
        } else {
            key
        };
        // A value of only commas (`state:,`) names nothing: plain text.
        let named =
            !matches!(op, Op::Has | Op::Eq) || alternatives(&value, literal).next().is_some();
        let figures: Vec<f64> = match op {
            Op::Has | Op::Eq => alternatives(&value, literal).filter_map(number).collect(),
            Op::Range => value
                .split_once("..")
                .map(|(low, high)| [low, high].into_iter().filter_map(number).collect())
                .unwrap_or_default(),
            _ => number(&value).into_iter().collect(),
        };
        (known.contains(&key.as_str()) && !value.is_empty() && named).then_some(Qualifier {
            negate,
            literal,
            key,
            op,
            figures,
            value,
        })
    })
}

/// Splits a search box string into its field conditions and the remaining text.
///
/// A word is a condition only when its key is in `known`; the rest stays text.
pub fn parse(raw: &str, known: &[&str]) -> Query {
    let plain = raw.trim().to_lowercase();
    let all = words(raw);
    if let Some(grouped) = grouped(&all, known) {
        return grouped;
    }
    let mut qualifiers = Vec::new();
    let mut rest = Vec::new();
    for (word, literal, _) in all {
        match qualifier_of(&word, literal, known) {
            Some(qualifier) => qualifiers.push(qualifier),
            None => rest.push(word),
        }
    }
    if qualifiers.is_empty() {
        return Query {
            text: plain,
            qualifiers,
            expr: None,
        };
    }
    Query {
        text: rest.join(" ").to_lowercase(),
        qualifiers,
        expr: None,
    }
}

#[derive(Debug)]
enum Token {
    Cond(usize),
    Plain(String),
    Open,
    NotOpen,
    Close,
    Or,
    And,
}

/// The query read as an expression, when it uses `or`, `and` or parentheses
/// and reads cleanly: operators sit between conditions and the parentheses
/// balance. Anything else is `None`, so the words keep their plain meaning.
fn grouped(all: &[Word], known: &[&str]) -> Option<Query> {
    let mut qualifiers: Vec<Qualifier> = Vec::new();
    let mut tokens: Vec<Token> = Vec::new();
    let mut structured = false;
    for (word, literal, tail) in all {
        if !*literal {
            match word.to_lowercase().as_str() {
                "or" | "||" => {
                    tokens.push(Token::Or);
                    structured = true;
                    continue;
                }
                "and" | "&&" => {
                    tokens.push(Token::And);
                    structured = true;
                    continue;
                }
                "(" => {
                    tokens.push(Token::Open);
                    structured = true;
                    continue;
                }
                "-(" | "!(" => {
                    tokens.push(Token::NotOpen);
                    structured = true;
                    continue;
                }
                ")" => {
                    tokens.push(Token::Close);
                    structured = true;
                    continue;
                }
                _ => {}
            }
        }
        let mut core = word.as_str();
        let mut opens = Vec::new();
        let mut closes = 0;
        {
            // Opening parentheses count only in front of a condition.
            loop {
                let (token, rest) = if let Some(rest) = core.strip_prefix('(') {
                    (Token::Open, rest)
                } else if let Some(rest) =
                    core.strip_prefix("-(").or_else(|| core.strip_prefix("!("))
                {
                    (Token::NotOpen, rest)
                } else {
                    break;
                };
                let follows = rest.starts_with(['(', '-', '!'])
                    || qualifier_of(rest, *literal, known).is_some();
                if rest.is_empty() || !follows {
                    break;
                }
                opens.push(token);
                core = rest;
            }
            // Closing ones only when the word has more of them than it opens.
            let mut spare = core.matches(')').count() as isize - core.matches('(').count() as isize;
            let mut trimmed = core;
            // After a quoted value only the parentheses outside the quotes count.
            let mut room = if *literal { *tail } else { usize::MAX };
            while room > 0 && spare > 0 && trimmed.ends_with(')') {
                room -= 1;
                trimmed = &trimmed[..trimmed.len() - 1];
                spare -= 1;
                closes += 1;
            }
            if closes > 0 && qualifier_of(trimmed, *literal, known).is_some() {
                core = trimmed;
            } else {
                closes = 0;
            }
            // Parentheses that end up in front of no condition are just text.
            if qualifier_of(core, *literal, known).is_none() {
                opens.clear();
                closes = 0;
                core = word.as_str();
            }
        }
        structured |= !opens.is_empty() || closes > 0;
        tokens.extend(opens);
        match qualifier_of(core, *literal, known) {
            Some(qualifier) => {
                qualifiers.push(qualifier);
                tokens.push(Token::Cond(qualifiers.len() - 1));
            }
            None => tokens.push(Token::Plain(word.clone())),
        }
        tokens.extend((0..closes).map(|_| Token::Close));
    }
    if !structured || qualifiers.is_empty() {
        return None;
    }
    // An operator needs a condition or a group on both sides.
    for (at, token) in tokens.iter().enumerate() {
        if matches!(token, Token::Or | Token::And) {
            let before = at
                .checked_sub(1)
                .is_some_and(|i| matches!(tokens[i], Token::Cond(_) | Token::Close));
            let after = tokens
                .get(at + 1)
                .is_some_and(|t| matches!(t, Token::Cond(_) | Token::Open | Token::NotOpen));
            if !before || !after {
                return None;
            }
        }
    }
    let mut at = 0;
    let node = parse_or(&tokens, &mut at, 0)?;
    if at != tokens.len() {
        return None;
    }
    let text = tokens
        .iter()
        .filter_map(|t| match t {
            Token::Plain(word) => Some(word.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    Some(Query {
        text,
        qualifiers,
        expr: Some(node),
    })
}

/// How deeply parentheses may nest: the search box takes any text, so a long run
/// of them must not exhaust the stack.
const MAX_DEPTH: usize = 32;

fn parse_or(tokens: &[Token], at: &mut usize, depth: usize) -> Option<Node> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut nodes = vec![parse_and(tokens, at, depth)?];
    while matches!(tokens.get(*at), Some(Token::Or)) {
        *at += 1;
        nodes.push(parse_and(tokens, at, depth)?);
    }
    Some(if nodes.len() == 1 {
        nodes.remove(0)
    } else {
        Node::Or(nodes)
    })
}

fn parse_and(tokens: &[Token], at: &mut usize, depth: usize) -> Option<Node> {
    let mut nodes = Vec::new();
    loop {
        match tokens.get(*at) {
            Some(Token::Cond(index)) => {
                nodes.push(Node::Cond(*index));
                *at += 1;
            }
            Some(token @ (Token::Open | Token::NotOpen)) => {
                let negate = matches!(token, Token::NotOpen);
                *at += 1;
                let inner = parse_or(tokens, at, depth + 1)?;
                if !matches!(tokens.get(*at), Some(Token::Close)) {
                    return None;
                }
                *at += 1;
                nodes.push(if negate {
                    Node::Not(Box::new(inner))
                } else {
                    inner
                });
            }
            Some(Token::And) | Some(Token::Plain(_)) => *at += 1,
            _ => break,
        }
    }
    match nodes.len() {
        0 => None,
        1 => Some(nodes.remove(0)),
        _ => Some(Node::And(nodes)),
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
        match &self.expr {
            Some(node) => self.eval(node, &texts, &numbers),
            None => self
                .qualifiers
                .iter()
                .all(|q| self.holds(q, &texts, &numbers, false)),
        }
    }

    fn eval(
        &self,
        node: &Node,
        texts: &impl Fn(&str) -> Vec<String>,
        numbers: &impl Fn(&str) -> Vec<f64>,
    ) -> bool {
        match node {
            Node::Cond(index) => self.holds(&self.qualifiers[*index], texts, numbers, true),
            Node::Not(inner) => !self.eval(inner, texts, numbers),
            Node::And(all) => {
                // As in a plain list, conditions on one number field joined by
                // `and` must hold for the same value of it.
                let cond = |n: &Node| match n {
                    Node::Cond(index) if !self.qualifiers[*index].negate => {
                        Some(&self.qualifiers[*index])
                    }
                    _ => None,
                };
                let ranged = |n: &Node| cond(n).is_some_and(|q| !numbers(&q.key).is_empty());
                for n in all.iter().filter(|n| ranged(n)) {
                    let q = cond(n).unwrap();
                    let same: Vec<&Qualifier> = all
                        .iter()
                        .filter_map(cond)
                        .filter(|other| other.key == q.key)
                        .collect();
                    if !numbers(&q.key)
                        .iter()
                        .any(|v| same.iter().all(|other| number_holds(other, *v)))
                    {
                        return false;
                    }
                }
                all.iter()
                    .filter(|n| !ranged(n))
                    .all(|n| self.eval(n, texts, numbers))
            }
            Node::Or(any) => any.iter().any(|n| self.eval(n, texts, numbers)),
        }
    }

    /// One condition. In an expression each stands alone; in a plain list of
    /// them, conditions on one number field must hold for the same value.
    fn holds(
        &self,
        q: &Qualifier,
        texts: &impl Fn(&str) -> Vec<String>,
        numbers: &impl Fn(&str) -> Vec<f64>,
        alone: bool,
    ) -> bool {
        let numeric = numbers(&q.key);
        let found = if numeric.is_empty() {
            text_holds(q, &texts(&q.key))
        } else if q.negate || alone {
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
    let first = q.figures.first().copied();
    match q.op {
        Op::Has | Op::Eq => q.figures.iter().any(|v| (n - v).abs() < f64::EPSILON),
        Op::Gt => first.is_some_and(|v| n > v),
        Op::Ge => first.is_some_and(|v| n >= v),
        Op::Lt => first.is_some_and(|v| n < v),
        Op::Le => first.is_some_and(|v| n <= v),
        Op::Range => match q.figures[..] {
            [a, b] => n >= a.min(b) && n <= a.max(b),
            _ => false,
        },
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
            // A quoted single word names one exact value; a quoted phrase
            // keeps the familiar substring search (spaces are squeezed out).
            Op::Has if q.literal && !q.value.chars().any(char::is_whitespace) => {
                wanted.contains(&text)
            }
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
        // Quoted text is exact; unquoted text still matches a substring.
        let exe = |_: &str| vec!["chrome.exe".to_owned()];
        assert!(!parse("state:\"chrome\"", &KEYS).passes(exe, none));
        assert!(parse("state:\"chrome.exe\"", &KEYS).passes(exe, none));
        assert!(parse("state:chrome", &KEYS).passes(exe, none));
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

    #[test]
    fn or_and_groups_join_conditions_and_odd_input_stays_plain() {
        let keys = ["state", "port", "cpu"];
        let eval = |query: &str, state: &str, port: f64| {
            let state = state.to_owned();
            parse(query, &keys).passes(
                move |k| {
                    if k == "state" {
                        vec![state.clone()]
                    } else {
                        Vec::new()
                    }
                },
                move |k| if k == "port" { vec![port] } else { Vec::new() },
            )
        };
        assert!(eval("state:listen or port:80", "closed", 80.));
        assert!(eval("state:listen || port:80", "listen", 1.));
        assert!(!eval("state:listen or port:80", "closed", 1.));
        assert!(eval("state:listen and port:80", "listen", 80.));
        assert!(!eval("state:listen && port:80", "listen", 1.));
        // Groups, nested, and negated groups.
        assert!(eval(
            "(state:listen or state:closed) port>50",
            "closed",
            80.
        ));
        assert!(!eval(
            "(state:listen or state:closed) port>50",
            "closed",
            5.
        ));
        assert!(eval(
            "( state:listen or port:80 ) state:listen",
            "listen",
            1.
        ));
        assert!(!eval("-(state:listen or port:80)", "listen", 1.));
        assert!(eval("!(state:listen or port:80)", "closed", 1.));
        assert!(eval(
            "state:x or (port>10 and (port<20 or port:99))",
            "a",
            99.
        ));
        // Alone each side is its own condition: no shared-range rule across `or`.
        assert!(eval("port<10 or port>100", "a", 200.));
        // Plain text stays plain and is left for the caller.
        let q = parse("chrome state:listen or port:80", &keys);
        assert_eq!(q.text, "chrome");
        // Anything that does not read as an expression is ordinary words.
        for odd in [
            "or state:listen",
            "state:listen or",
            "state:listen or chrome",
            "(state:listen",
            "state:listen)",
            "foo (x86) state:listen",
            "state:listen or or port:80",
        ] {
            let q = parse(odd, &keys);
            assert!(q.expr.is_none(), "{odd}");
        }
        // A value with its own parentheses is not a group.
        let q = parse("state:foo(1)", &keys);
        assert!(q.expr.is_none());
        assert_eq!(q.qualifiers[0].value, "foo(1)");
        // No conditions: the query is returned untouched.
        assert_eq!(parse("a or (b)", &keys).text, "a or (b)");
    }

    #[test]
    fn expression_edge_cases_keep_their_meaning() {
        let keys = ["state", "port"];
        let two = |query: &str, local: f64, remote: f64| {
            parse(query, &keys).passes(
                |_| Vec::new(),
                move |k| {
                    if k == "port" {
                        vec![local, remote]
                    } else {
                        Vec::new()
                    }
                },
            )
        };
        // `and` shares the range rule: one value must meet both bounds.
        assert!(!two("port>=1024 and port<2000", 3000., 80.));
        assert!(two("port>=1024 and port<2000", 1500., 80.));
        assert!(!two("(port>=1024 port<2000)", 3000., 80.));
        assert!(two("port<10 or port>2500", 3000., 80.));
        // A long run of parentheses falls back to text instead of recursing.
        let deep = format!("{}state:a{}", "(".repeat(5000), ")".repeat(5000));
        assert!(parse(&deep, &keys).expr.is_none());
        let ok = format!("{}state:a{}", "(".repeat(30), ")".repeat(30));
        assert!(parse(&ok, &keys).expr.is_some());
        // A quoted value in front of a group still reads as a group.
        let named = |query: &str| {
            parse(query, &keys).passes(
                |k| {
                    if k == "state" {
                        vec!["time wait".to_owned()]
                    } else {
                        Vec::new()
                    }
                },
                |_| Vec::new(),
            )
        };
        assert!(!named("(state:\"time wait\" or port:80) port:1"));
        assert!(named("(state:\"time wait\" or state:zzz)"));
        assert!(named("state:zzz or (state:\"time wait\")"));
        assert!(!named("state:zzz or (state:\"nope\")"));
        // Parentheses before no condition stay text, and the group is not read.
        let q = parse("(-v state:a) or state:b", &keys);
        assert!(q.expr.is_none() && q.text.contains("(-v"));
        // Fallback keeps conditions and text apart.
        let q = parse("state:a or chrome", &keys);
        assert_eq!((q.qualifiers.len(), q.text.as_str()), (1, "or chrome"));
        let q = parse("( ) state:a", &keys);
        assert!(q.expr.is_none() && q.text == "( )");
        assert!(parse("state:a and and state:b", &keys).expr.is_none());
        assert!(parse("-(-(state:a))", &keys).expr.is_some());
    }

    #[test]
    fn a_list_of_pids_matches_any_of_them_and_figures_are_read_once() {
        let none = |_: &str| Vec::<String>::new();
        let pid = |n: f64| move |_: &str| vec![n];
        let q = parse("pid:10,20,30", &["pid"]);
        assert_eq!(q.qualifiers[0].figures, [10., 20., 30.]);
        assert!(q.passes(none, pid(20.)));
        assert!(!q.passes(none, pid(25.)));
        assert!(!parse("-pid:10,20", &["pid"]).passes(none, pid(20.)));
        assert_eq!(parse("pid:5..9", &["pid"]).qualifiers[0].figures, [5., 9.]);
        assert!(parse("pid:abc", &["pid"]).qualifiers[0].figures.is_empty());
    }
}
