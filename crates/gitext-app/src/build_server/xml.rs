//! A reader for the XML that TeamCity and a repository's `GitExtensions.settings` use: elements,
//! attributes and text. No namespaces, and no entities but XML's own, so that what a server
//! sends cannot make it grow.

/// An element with what is in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Element {
    pub(crate) name: String,
    attributes: Vec<(String, String)>,
    pub(crate) children: Vec<Element>,
    /// The text directly in it, without the blanks around it.
    pub(crate) text: String,
}

/// Deeper or larger documents are not read.
const DEPTH: usize = 64;
const ELEMENTS: usize = 200_000;

impl Element {
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    pub(crate) fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // No entity is longer: what a server sends is not searched for its end.
        let entity = rest
            .bytes()
            .take(11)
            .position(|b| b == b';')
            .map(|end| (&rest[1..end], end));
        let found = entity.and_then(|(name, end)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let code = name.strip_prefix('#')?;
                    let code = match code.strip_prefix('x') {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => code.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end))
        });
        match found {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where the tag that starts `text` ends: the first `>` outside quotes.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            (Some(open), _) if byte == open => quote = None,
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'>') => return Some(at),
            _ => {}
        }
    }
    None
}

/// The name and the attributes of what stands between `<` and `>`.
fn start_tag(inside: &str) -> Option<Element> {
    let end = inside
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(inside.len());
    let mut element = Element {
        name: inside[..end].to_owned(),
        ..Default::default()
    };
    if element.name.is_empty() {
        return None;
    }
    let mut rest = inside[end..].trim_start();
    while !rest.is_empty() {
        let (name, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, after) = after[1..].split_once(quote)?;
        element
            .attributes
            .push((name.trim().to_owned(), unescape(value)));
        rest = after.trim_start();
    }
    Some(element)
}

/// The root element of `text`; `None` if it is not XML.
pub(crate) fn parse(text: &str) -> Option<Element> {
    let mut rest = text.trim_start_matches('\u{feff}');
    // The elements that are open, the root first.
    let mut open: Vec<Element> = Vec::new();
    let mut count = 0;
    loop {
        let at = rest.find('<')?;
        if let Some(element) = open.last_mut() {
            element.text.push_str(&unescape(&rest[..at]));
        } else if !rest[..at].trim().is_empty() {
            return None;
        }
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.split_once("-->")?.1;
        } else if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let (data, after) = after.split_once("]]>")?;
            open.last_mut()?.text.push_str(data);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("<?") {
            rest = after.split_once("?>")?.1;
        } else if let Some(after) = rest.strip_prefix("<!") {
            // A document type, perhaps with declarations of its own in brackets.
            let close = after.find('>')?;
            rest = if after[..close].contains('[') {
                after.split_once("]>")?.1
            } else {
                &after[close + 1..]
            };
        } else {
            let end = tag_end(rest)?;
            let inside = &rest[1..end];
            rest = &rest[end + 1..];
            let closed = if let Some(name) = inside.strip_prefix('/') {
                let element = open.pop()?;
                if element.name != name.trim_end() {
                    return None;
                }
                Some(element)
            } else {
                let (inside, empty) = match inside.strip_suffix('/') {
                    Some(inside) => (inside, true),
                    None => (inside, false),
                };
                let element = start_tag(inside.trim_end())?;
                count += 1;
                if count > ELEMENTS || open.len() >= DEPTH {
                    return None;
                }
                if empty {
                    Some(element)
                } else {
                    open.push(element);
                    None
                }
            };
            if let Some(mut element) = closed {
                element.text = element.text.trim().to_owned();
                match open.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => return Some(element),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_attributes_and_text_are_read() {
        let text = "\u{feff}<?xml version=\"1.0\"?>\n<!-- c --><a x=\"1 &amp; &lt;2>\">\n  \
                    <b/><b y='&#65;&#x42;'>t &unknown; <![CDATA[<&>]]></b>\n</a>";
        let a = parse(text).unwrap();
        assert_eq!((a.name.as_str(), a.attr("x")), ("a", Some("1 & <2>")));
        assert_eq!(a.all("b").count(), 2);
        assert_eq!(a.children[1].attr("y"), Some("AB"));
        assert_eq!(a.children[1].text, "t &unknown; <&>");
    }

    #[test]
    fn a_large_answer_takes_time_in_proportion() {
        let start = std::time::Instant::now();
        let many = 1 << 20;
        let text = format!("<a>{}</a>", "&".repeat(many));
        assert_eq!(parse(&text).map(|a| a.text.len()), Some(many));
        let types = format!("{}<a/>", "<!x>".repeat(many / 2));
        assert!(parse(&types).is_some());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn what_is_not_xml_is_not_read() {
        for bad in [
            "",
            "{\"a\":1}",
            "<a>",
            "<a></b>",
            "text<a/>",
            "<a x=1/>",
            "<html><body><br></body></html>",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&"<a>".repeat(100_000)), None);
    }
}
