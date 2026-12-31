//! A small case-insensitive regular expression matcher for search boxes.
//!
//! It covers the common syntax without an external dependency: literals,
//! `.`, `^`, `$`, character classes (`[a-z]`, `[^...]`, `\d`, `\w`, `\s`),
//! groups, alternation (`|`) and quantifiers (`*`, `+`, `?`, `{m,n}`).
//! Matching is bounded and never panics on malformed input: callers receive
//! a short error for an invalid pattern.

#[derive(Clone, Debug)]
enum Item {
    Char(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Clone, Debug)]
struct Class {
    negate: bool,
    items: Vec<Item>,
}

impl Class {
    fn matches(&self, c: char) -> bool {
        let found = self.items.iter().any(|item| match item {
            Item::Char(want) => same(*want, c),
            Item::Range(lo, hi) => {
                let lower = c.to_lowercase().next().unwrap_or(c);
                let upper = c.to_uppercase().next().unwrap_or(c);
                (*lo <= lower && lower <= *hi) || (*lo <= upper && upper <= *hi)
            }
            Item::Digit => c.is_ascii_digit(),
            Item::NotDigit => !c.is_ascii_digit(),
            Item::Word => c.is_ascii_alphanumeric() || c == '_',
            Item::NotWord => !(c.is_ascii_alphanumeric() || c == '_'),
            Item::Space => c.is_whitespace(),
            Item::NotSpace => !c.is_whitespace(),
        });
        found != self.negate
    }
}

fn same(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Literal(char),
    Any,
    Class(Class),
    Start,
    End,
    Boundary,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, usize, Option<usize>),
}

pub struct Regex {
    root: Node,
    anchored_start: bool,
    anchored_end: bool,
}

pub fn compile(pattern: &str) -> Result<Regex, String> {
    if pattern.is_empty() {
        return Err("empty pattern".into());
    }
    if pattern.len() > 512 {
        return Err("pattern is too long".into());
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut parser = Parser {
        chars: &chars,
        at: 0,
    };
    let root = parser.alt()?;
    if parser.at != chars.len() {
        return Err(format!("unexpected '{}'", chars[parser.at]));
    }
    let anchored_start =
        matches!(root, Node::Seq(ref nodes) if matches!(nodes.first(), Some(Node::Start)));
    let anchored_end =
        matches!(root, Node::Seq(ref nodes) if matches!(nodes.last(), Some(Node::End)));
    Ok(Regex {
        root,
        anchored_start,
        anchored_end,
    })
}

struct Parser<'a> {
    chars: &'a [char],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }
    fn take(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }
    fn alt(&mut self) -> Result<Node, String> {
        let mut parts = vec![self.seq()?];
        while self.peek() == Some('|') {
            self.at += 1;
            parts.push(self.seq()?);
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Node::Alt(parts)
        })
    }
    fn seq(&mut self) -> Result<Node, String> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek() {
            if c == ')' || c == '|' {
                break;
            }
            nodes.push(self.repeat()?);
        }
        Ok(match nodes.len() {
            0 => Node::Empty,
            1 => nodes.remove(0),
            _ => Node::Seq(nodes),
        })
    }
    fn repeat(&mut self) -> Result<Node, String> {
        let atom = self.atom()?;
        let mut node = atom;
        loop {
            match self.peek() {
                Some('*') => {
                    self.at += 1;
                    node = Node::Repeat(Box::new(node), 0, None);
                }
                Some('+') => {
                    self.at += 1;
                    node = Node::Repeat(Box::new(node), 1, None);
                }
                Some('?') => {
                    self.at += 1;
                    node = Node::Repeat(Box::new(node), 0, Some(1));
                }
                Some('{') => {
                    let save = self.at;
                    self.at += 1;
                    let mut low = String::new();
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        low.push(self.take().unwrap());
                    }
                    if low.is_empty() {
                        self.at = save;
                        break;
                    }
                    let min: usize = low
                        .parse()
                        .map_err(|_| "invalid repeat count".to_string())?;
                    if min > 1024 {
                        return Err("repeat count is too large".into());
                    }
                    let (max_opt, closed) = if self.peek() == Some(',') {
                        self.at += 1;
                        let mut high = String::new();
                        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                            high.push(self.take().unwrap());
                        }
                        if high.is_empty() {
                            (None, self.peek() == Some('}'))
                        } else {
                            let max: usize = high
                                .parse()
                                .map_err(|_| "invalid repeat count".to_string())?;
                            if max < min {
                                return Err("repeat range is reversed".into());
                            }
                            if max > 1024 {
                                return Err("repeat count is too large".into());
                            }
                            (Some(max), self.peek() == Some('}'))
                        }
                    } else {
                        (Some(min), self.peek() == Some('}'))
                    };
                    if !closed {
                        self.at = save;
                        break;
                    }
                    self.at += 1;
                    node = Node::Repeat(Box::new(node), min, max_opt);
                }
                _ => break,
            }
        }
        Ok(node)
    }
    fn atom(&mut self) -> Result<Node, String> {
        let Some(c) = self.take() else {
            return Err("pattern ends too early".into());
        };
        match c {
            '(' => {
                if self.peek() == Some('?') {
                    // `(?:...)`: same as a plain group.
                    self.at += 1;
                    if self.peek() == Some(':') {
                        self.at += 1;
                    } else {
                        return Err("unsupported group syntax".into());
                    }
                }
                let inner = self.alt()?;
                if self.take() != Some(')') {
                    return Err("missing ')'".into());
                }
                Ok(inner)
            }
            '[' => self.class(),
            '.' => Ok(Node::Any),
            '^' => Ok(Node::Start),
            '$' => Ok(Node::End),
            '\\' => self.escape(),
            '*' | '+' | '?' => Err(format!("nothing to repeat before '{c}'")),
            other => Ok(Node::Literal(other)),
        }
    }
    fn escape(&mut self) -> Result<Node, String> {
        let Some(c) = self.take() else {
            return Err("pattern ends with '\\'".into());
        };
        Ok(match c {
            'd' => Node::Class(Class {
                negate: false,
                items: vec![Item::Digit],
            }),
            'D' => Node::Class(Class {
                negate: false,
                items: vec![Item::NotDigit],
            }),
            'w' => Node::Class(Class {
                negate: false,
                items: vec![Item::Word],
            }),
            'W' => Node::Class(Class {
                negate: false,
                items: vec![Item::NotWord],
            }),
            's' => Node::Class(Class {
                negate: false,
                items: vec![Item::Space],
            }),
            'S' => Node::Class(Class {
                negate: false,
                items: vec![Item::NotSpace],
            }),
            'b' => Node::Boundary,
            'n' => Node::Literal('\n'),
            't' => Node::Literal('\t'),
            'r' => Node::Literal('\r'),
            other => Node::Literal(other),
        })
    }
    fn class(&mut self) -> Result<Node, String> {
        let negate = self.peek() == Some('^');
        if negate {
            self.at += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        while let Some(c) = self.peek() {
            if c == ']' && !first {
                self.at += 1;
                return Ok(Node::Class(Class { negate, items }));
            }
            first = false;
            self.at += 1;
            let item = match c {
                '\\' => match self.take() {
                    Some('d') => Item::Digit,
                    Some('D') => Item::NotDigit,
                    Some('w') => Item::Word,
                    Some('W') => Item::NotWord,
                    Some('s') => Item::Space,
                    Some('S') => Item::NotSpace,
                    Some(other) => Item::Char(other),
                    None => return Err("class ends with '\\'".into()),
                },
                other => Item::Char(other),
            };
            // `[a-z]`: a range between two plain characters.
            if let Item::Char(lo) = item
                && self.peek() == Some('-')
                && self.chars.get(self.at + 1).is_some_and(|c| *c != ']')
            {
                self.at += 1;
                let hi = match self.take() {
                    Some('\\') => self
                        .take()
                        .ok_or_else(|| "class ends with '\\'".to_string())?,
                    Some(c) => c,
                    None => return Err("class ends too early".into()),
                };
                if lo > hi {
                    return Err("character range is reversed".into());
                }
                items.push(Item::Range(lo, hi));
            } else {
                items.push(item);
            }
        }
        Err("missing ']'".into())
    }
}

impl Regex {
    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let starts: Box<dyn Iterator<Item = usize>> = if self.anchored_start {
            Box::new(std::iter::once(0))
        } else {
            Box::new(0..=chars.len())
        };
        starts.into_iter().any(|start| {
            let mut ends = Vec::new();
            match_node(&self.root, &chars, start, &mut ends);
            ends.into_iter().any(|end| {
                if self.anchored_end {
                    end == chars.len()
                } else {
                    true
                }
            })
        })
    }
}

fn match_node(node: &Node, chars: &[char], at: usize, out: &mut Vec<usize>) {
    match node {
        Node::Empty => push_once(out, at),
        Node::Literal(want) => {
            if chars.get(at).copied().is_some_and(|c| same(*want, c)) {
                push_once(out, at + 1);
            }
        }
        Node::Any => {
            if at < chars.len() && chars[at] != '\n' {
                push_once(out, at + 1);
            }
        }
        Node::Class(class) => {
            if chars.get(at).copied().is_some_and(|c| class.matches(c)) {
                push_once(out, at + 1);
            }
        }
        Node::Start => {
            if at == 0 {
                push_once(out, at);
            }
        }
        Node::End => {
            if at == chars.len() {
                push_once(out, at);
            }
        }
        Node::Boundary => {
            let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let before = at > 0 && chars.get(at - 1).is_some_and(|c| word(*c));
            let after = chars.get(at).is_some_and(|c| word(*c));
            if before != after {
                push_once(out, at);
            }
        }
        Node::Seq(nodes) => {
            let mut current = vec![at];
            for node in nodes {
                let mut next = Vec::new();
                for pos in current {
                    match_node(node, chars, pos, &mut next);
                }
                if next.is_empty() {
                    return;
                }
                current = next;
            }
            for pos in current {
                push_once(out, pos);
            }
        }
        Node::Alt(parts) => {
            for part in parts {
                match_node(part, chars, at, out);
            }
        }
        Node::Repeat(inner, min, max) => {
            let mut current = vec![at];
            let mut accepted = Vec::new();
            if *min == 0 {
                accepted.push(at);
            }
            let cap = max.unwrap_or(chars.len().saturating_sub(at) + 1);
            for count in 1..=cap.max(*min).min(chars.len().saturating_sub(at) + 1 + *min) {
                let mut next = Vec::new();
                for pos in &current {
                    match_node(inner, chars, *pos, &mut next);
                }
                next.sort_unstable();
                next.dedup();
                // Stop when every path consumed nothing new.
                if next == current && count > *min {
                    break;
                }
                current = next;
                if current.is_empty() {
                    break;
                }
                if count >= *min {
                    for pos in &current {
                        push_once(&mut accepted, *pos);
                    }
                }
            }
            for pos in accepted {
                push_once(out, pos);
            }
        }
    }
}

fn push_once(out: &mut Vec<usize>, at: usize) {
    if !out.contains(&at) {
        out.push(at);
    }
}

#[cfg(test)]
mod tests {
    use super::compile;

    #[test]
    fn common_patterns_match_case_insensitively() {
        let hit = |pattern: &str, text: &str| compile(pattern).unwrap().is_match(text);
        assert!(hit("^chrome", "Chrome.exe"));
        assert!(hit("chrome\\.exe$", "C:/app/chrome.exe"));
        assert!(!hit("^chrome", "notchrome"));
        assert!(hit("edge|firefox", "Mozilla Firefox"));
        assert!(hit("^msedge(webview2)?\\.exe$", "msedge.exe"));
        assert!(hit("^msedge(webview2)?\\.exe$", "msedgewebview2.exe"));
        assert!(hit("[0-9]{2,3}$", "worker-42"));
        assert!(!hit("[0-9]{2,3}$", "worker-4"));
        assert!(hit("\\bsvc_\\w+", "host svc_abc"));
        assert!(!hit("\\d+", "abc"));
    }

    #[test]
    fn malformed_patterns_report_an_error() {
        for pattern in ["(", "[abc", "a{3,1}", "*a", "a\\", "[z-a]"] {
            assert!(compile(pattern).is_err(), "{pattern}");
        }
    }
}
