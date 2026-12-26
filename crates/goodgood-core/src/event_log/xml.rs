//! Reads the values out of an event's XML. Windows wrote it, but any program
//! may have chosen the names and texts in it.

/// The text of the entities XML predefines and of numeric references.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|end| *end <= 10);
        let decoded = end.and_then(|end| {
            let name = &rest[1..end];
            let number =
                name.strip_prefix('#')
                    .and_then(|number| match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => number.parse().ok(),
                    });
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => char::from_u32(number?)?,
            };
            Some((c, end + 1))
        });
        let (c, taken) = decoded.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[taken..];
    }
    out.push_str(rest);
    out
}

/// The value of the attribute `name` in a tag's text.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before = rest[..at].chars().next_back();
        rest = &rest[at + name.len()..];
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let value = &value[1..];
        return Some(unescape(&value[..value.find(quote)?]));
    }
    None
}

/// The content of the first element called `name`.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    loop {
        let at = from + xml.get(from..)?.find(&open)? + open.len();
        let rest = &xml[at..];
        if !rest.starts_with(['>', ' ', '\t', '\r', '\n', '/']) {
            from = at;
            continue;
        }
        let end = rest.find('>')?;
        if rest[..end].ends_with('/') {
            return Some("");
        }
        let body = &rest[end + 1..];
        return Some(&body[..body.find(&format!("</{name}>"))?]);
    }
}

/// The computer that wrote the event.
pub fn computer(xml: &str) -> Option<String> {
    element(xml, "Computer").map(unescape)
}

/// An event's named values in order. `Data` takes its name from the attribute;
/// a value without a name has an empty one.
pub fn fields(xml: &str) -> Vec<(String, String)> {
    let Some(body) = element(xml, "EventData").or_else(|| element(xml, "UserData")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // The tag whose text is being read, if nothing else has started inside it.
    let mut open: Option<&str> = None;
    let mut rest = body;
    while let Some(at) = rest.find('<') {
        let text = &rest[..at];
        let Some(end) = rest[at..].find('>') else {
            break;
        };
        let tag = &rest[at + 1..at + end];
        rest = &rest[at + end + 1..];
        if tag.starts_with('/') {
            if let Some(tag) = open.take() {
                out.push((name(tag), unescape(text)));
            }
        } else if let Some(tag) = tag.strip_suffix('/') {
            open = None;
            out.push((name(tag), String::new()));
        } else {
            open = Some(tag);
        }
    }
    out
}

fn name(tag: &str) -> String {
    let element = tag.split_whitespace().next().unwrap_or_default();
    match element {
        "Data" | "Binary" => attribute(tag, "Name").unwrap_or_default(),
        other => other.rsplit(':').next().unwrap_or(other).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{computer, fields};

    fn pairs(xml: &str) -> Vec<(String, String)> {
        fields(xml)
    }
    fn pair(name: &str, value: &str) -> (String, String) {
        (name.into(), value.into())
    }

    #[test]
    fn data_elements_keep_their_names_and_order() {
        let xml = "<Event><System><Computer>PC-1</Computer></System><EventData><Data Name='param1'>Print &amp; Fax</Data><Data Name=\"empty\"/><Data>plain &#xAC00;&#65;</Data></EventData></Event>";
        assert_eq!(
            pairs(xml),
            [
                pair("param1", "Print & Fax"),
                pair("empty", ""),
                pair("", "plain 가A")
            ]
        );
        assert_eq!(computer(xml).as_deref(), Some("PC-1"));
    }

    #[test]
    fn user_data_gives_its_innermost_elements() {
        let xml = "<Event><UserData><LogFileCleared xmlns='http://x'><SubjectUserName>a</SubjectUserName><n:Channel>Security</n:Channel></LogFileCleared></UserData></Event>";
        assert_eq!(
            pairs(xml),
            [pair("SubjectUserName", "a"), pair("Channel", "Security")]
        );
    }

    #[test]
    fn damaged_or_odd_xml_never_panics() {
        for xml in [
            "",
            "<EventData",
            "<EventData>",
            "<EventData><Data Name='x</EventData>",
            "<EventData><Data Name=>v</Data></EventData>",
            "<EventDataX>a</EventDataX>",
            "<EventData>가&가;&#x110000;<Data>&amp</Data></EventData>",
        ] {
            pairs(xml);
        }
        assert_eq!(
            pairs("<EventData><Data MyName='no' Name = 'yes'>1</Data></EventData>"),
            [pair("yes", "1")]
        );
    }
}
