//! The string literals of Rust source code, outside of test code.

#[derive(Debug, PartialEq, Eq)]
pub struct Literal {
    pub line: usize,
    pub text: String,
}

/// Macros and methods whose text is for a developer, not for the window.
const NOT_SHOWN: [&str; 10] = [
    "expect(",
    "panic!(",
    "unreachable!(",
    "assert!(",
    "debug_assert!(",
    "println!(",
    "eprintln!(",
    "debug!(",
    "warn!(",
    "Id::unique(",
];

/// The literals of `source` in order. Comments, character literals, byte strings and items under
/// `#[cfg(test)]` are passed over, as are arguments of macros that only developers read.
pub fn literals(source: &str) -> Vec<Literal> {
    let mut found = Vec::new();
    let mut rest = source;
    let mut line = 1;
    // Braces open in an item under `#[cfg(test)]`; `Some(0)` until its first brace.
    let mut skipping = None::<usize>;
    // The code since the last line break or `;`, to see what a literal is handed to.
    let mut code_start = source;
    while let Some(first) = rest.chars().next() {
        let previous = source[..source.len() - rest.len()].chars().next_back();
        let in_word = previous.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let taken = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            block_comment(rest)
        } else if let Some((len, text)) = (!in_word).then(|| string(rest)).flatten() {
            let before = &code_start[..code_start.len() - rest.len()];
            let shown = !NOT_SHOWN.iter().any(|call| before.contains(call));
            if let Some(text) = text
                && skipping.is_none()
                && shown
            {
                found.push(Literal { line, text });
            }
            len
        } else if first == '\'' {
            character(rest)
        } else if rest.starts_with("#[cfg(test)]") {
            skipping = Some(0);
            "#[cfg(test)]".len()
        } else {
            match (first, skipping.as_mut()) {
                ('{', Some(depth)) => *depth += 1,
                ('}', Some(depth)) => {
                    *depth = depth.saturating_sub(1);
                    if *depth == 0 {
                        skipping = None;
                    }
                }
                // `#[cfg(test)] use ...;` and `mod tests;` end here.
                (';', Some(0)) => skipping = None,
                _ => {}
            }
            first.len_utf8()
        };
        line += rest[..taken].matches('\n').count();
        rest = &rest[taken..];
        if first == ';' || first == '{' || first == '}' {
            code_start = rest;
        }
    }
    found
}

fn block_comment(text: &str) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with("/*") {
            depth += 1;
            at += 2;
        } else if text[at..].starts_with("*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    text.len()
}

/// The length of the character literal, or of the `'` of a lifetime.
fn character(text: &str) -> usize {
    let mut chars = text.char_indices().skip(1);
    match chars.next() {
        Some((_, '\\')) => chars
            .skip(1)
            .find(|&(_, c)| c == '\'')
            .map_or(1, |(at, _)| at + 1),
        Some(_) => match chars.next() {
            Some((at, '\'')) => at + 1,
            _ => 1,
        },
        None => 1,
    }
}

/// The string literal at the start of `text`: its length and, unless it is a byte string, its
/// value.
fn string(text: &str) -> Option<(usize, Option<String>)> {
    let bytes = text.starts_with('b');
    let body = text.strip_prefix(['b', 'c']).unwrap_or(text);
    if let Some(raw) = body.strip_prefix('r') {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        let inner = raw[hashes..].strip_prefix('"')?;
        let close = format!("\"{}", "#".repeat(hashes));
        let end = inner.find(&close)?;
        let len = text.len() - inner.len() + end + close.len();
        return Some((len, (!bytes).then(|| inner[..end].to_owned())));
    }
    let inner = body.strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = inner.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => {
                let len = text.len() - inner.len() + at + 1;
                return Some((len, (!bytes).then_some(value)));
            }
            '\\' => match chars.next()?.1 {
                'n' => value.push('\n'),
                't' => value.push('\t'),
                'r' => value.push('\r'),
                '0' => value.push('\0'),
                'x' => {
                    let hex: String = (0..2).filter_map(|_| Some(chars.next()?.1)).collect();
                    value.push(char::from(u8::from_str_radix(&hex, 16).ok()?));
                }
                'u' => {
                    let hex: String = chars
                        .by_ref()
                        .map(|(_, c)| c)
                        .take_while(|&c| c != '}')
                        .filter(char::is_ascii_hexdigit)
                        .collect();
                    value.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                // A `\` at the end of a line drops the break and the indentation.
                '\n' => {
                    let mut ahead = chars.clone();
                    while ahead.next().is_some_and(|(_, c)| c.is_whitespace()) {
                        chars.next();
                    }
                }
                other => value.push(other),
            },
            _ => value.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_literals_that_the_program_shows() {
        let source = r####"
            //! "doc"
            const A: &str = "one \
                             two"; // "comment"
            /* "block /* nested */ comment" */
            fn f<'a>(c: char) -> &'a str {
                let _ = ('"', '\'', b"bytes", br#"raw bytes"#);
                x.expect("not shown");
                eprintln!("not shown {}", 1);
                ui.label(r#"raw "quoted""#);
                format!("tab\there \u{2026} {}", c)
            }
            #[cfg(test)]
            mod tests {
                fn g() { let _ = "test"; }
            }
            const B: &str = "after";
        "####;
        let texts: Vec<(usize, String)> = literals(source)
            .into_iter()
            .map(|l| (l.line, l.text))
            .collect();
        let expected = [
            (3, "one two"),
            (10, "raw \"quoted\""),
            (11, "tab\there \u{2026} {}"),
            (17, "after"),
        ]
        .map(|(line, text)| (line, text.to_owned()));
        assert_eq!(texts, expected);
    }
}
