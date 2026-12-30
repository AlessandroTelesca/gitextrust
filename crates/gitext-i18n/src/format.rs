//! .NET-style placeholders, as Git Extensions' texts have them: `{0}`, `{0:N0}`, `{0,5}` and
//! SmartFormat's plural choice `{1:second|seconds}`.

use std::fmt::{Display, Write as _};

/// One `{...}` of a template.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Placeholder<'a> {
    pub(crate) index: usize,
    /// The text after `:`.
    pub(crate) spec: Option<&'a str>,
    /// Bytes from the `{` to the `}`.
    len: usize,
}

/// The placeholder at the start of `text`, if there is a well-formed one.
fn placeholder(text: &str) -> Option<Placeholder<'_>> {
    let inner = text.strip_prefix('{')?;
    let end = inner.find(['{', '}'])?;
    if !inner[end..].starts_with('}') {
        return None;
    }
    let body = &inner[..end];
    // Chinese translations also write the colon full-width.
    let (head, spec) = match body.split_once([':', '：']) {
        Some((head, spec)) => (head, Some(spec)),
        None => (body, None),
    };
    let index = head.split_once(',').map_or(head, |(index, _align)| index);
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Placeholder {
        index: index.parse().ok()?,
        spec,
        len: end + 2,
    })
}

/// The argument numbers a text uses; `None` if it has a `{` with a digit that does not form a
/// placeholder, which a broken translation has.
pub(crate) fn arguments(text: &str) -> Option<Vec<usize>> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("{{") {
            rest = after;
        } else if let Some(p) = placeholder(rest) {
            found.push(p.index);
            rest = &rest[p.len..];
        } else if rest[1..].starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        } else {
            rest = &rest[1..];
        }
    }
    found.sort_unstable();
    found.dedup();
    Some(found)
}

/// Which of `choices` plural forms the number `n` takes in the language `code`.
fn plural_form(code: &str, n: u64, choices: usize) -> usize {
    let language = code.split('-').next().unwrap_or(code);
    let last = choices.saturating_sub(1);
    let few = (2..=4).contains(&(n % 10)) && !(12..=14).contains(&(n % 100));
    let form = match (language, choices) {
        // 1, 21, 31 ... but not 11.
        ("ru" | "uk" | "sr" | "hr", 2 | 3) => {
            if n % 10 == 1 && n % 100 != 11 {
                0
            } else if choices == 3 && few {
                1
            } else {
                last
            }
        }
        ("pl", 3) => match n {
            1 => 0,
            _ if few => 1,
            _ => 2,
        },
        ("cs", 3) => match n {
            1 => 0,
            2..=4 => 1,
            _ => 2,
        },
        // French and Brazilian Portuguese count 0 as singular.
        ("fr", _) if n < 2 => 0,
        _ if code == "pt-BR" && n < 2 => 0,
        _ if n == 1 => 0,
        _ => last,
    };
    form.min(last)
}

/// Puts `args` into the placeholders of `template`, with the plural rules of the language `code`.
///
/// Never fails: a placeholder without an argument and a brace that forms no placeholder stay as
/// written, an argument without a placeholder is left out, and a repeated placeholder is filled
/// each time. Number formats (`:N0`) are ignored; format the argument yourself. For a plural
/// choice the argument's text must be an integer, else the last form is used.
pub(crate) fn fill(code: &str, template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            out.push_str(&rest[..1]);
            rest = &rest[2..];
        } else if let Some(p) = placeholder(rest) {
            match args.get(p.index) {
                Some(arg) => put(&mut out, code, p.spec, *arg),
                None => out.push_str(&rest[..p.len]),
            }
            rest = &rest[p.len..];
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn put(out: &mut String, code: &str, spec: Option<&str>, arg: &dyn Display) {
    match spec {
        Some(forms) if forms.contains('|') => {
            let mut number = String::new();
            // A `Display` that fails leaves a partial number, which then does not parse.
            let _ = write!(number, "{arg}");
            let count = forms.split('|').count();
            let form = number
                .trim()
                .parse::<i64>()
                .map_or(count - 1, |n| plural_form(code, n.unsigned_abs(), count));
            out.push_str(forms.split('|').nth(form).unwrap_or_default());
        }
        _ => {
            let _ = write!(out, "{arg}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders_in_any_order() {
        assert_eq!(
            fill("en", "{1} of {0}: {1}", &[&"a", &2]),
            "2 of a: 2".to_owned()
        );
        assert_eq!(fill("en", "{0:N0} commits, {0,5}", &[&7]), "7 commits, 7");
        assert_eq!(fill("zh-Hant", "{0：訊息|訊息}", &[&2]), "訊息");
    }

    #[test]
    fn missing_extra_and_broken_placeholders_are_safe() {
        assert_eq!(fill("en", "a {0} b {3} c", &[&1]), "a 1 b {3} c");
        assert_eq!(fill("en", "nothing", &[&1, &2]), "nothing");
        assert_eq!(fill("en", "{ {0 {x} } {", &[&1]), "{ {0 {x} } {");
        assert_eq!(fill("en", "{{0}} @{u}", &[&1]), "{0} @{u}");
        assert_eq!(fill("en", "{99999999999999999999999}", &[&1]).len(), 25);
        assert_eq!(
            fill("lv", "{0} {1: diena] pirms", &[&1]),
            "1 {1: diena] pirms"
        );
    }

    #[test]
    fn plural_choices_follow_the_language() {
        let ago = |code: &str, template: &str, n: i64| fill(code, template, &[&n, &n]);
        let english = "{0} {1:day|days}";
        assert_eq!(ago("en", english, 1), "1 day");
        assert_eq!(ago("en", english, 0), "0 days");
        assert_eq!(ago("en", english, -1), "-1 day");
        assert_eq!(ago("fr", "{0} {1:jour|jours}", 0), "0 jour");
        let russian = "{0} {1:день|дня|дней}";
        for (n, word) in [
            (1, "день"),
            (3, "дня"),
            (5, "дней"),
            (11, "дней"),
            (21, "день"),
        ] {
            assert_eq!(ago("ru", russian, n), format!("{n} {word}"));
        }
        let polish = "{0} {1:dzień|dni|dni!}";
        assert_eq!(ago("pl", polish, 21), "21 dni!");
        assert_eq!(ago("pl", polish, 22), "22 dni");
        assert_eq!(fill("en", "{0:Author|Authors}", &[&"x"]), "Authors");
    }

    #[test]
    fn arguments_of_a_text() {
        assert_eq!(arguments("{1} {0} {1:a|b} {{2}} @{u}"), Some(vec![0, 1]));
        assert_eq!(arguments("{0} {1: a] b"), None);
    }
}
