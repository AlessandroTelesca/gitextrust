//! The canonical form of a text: what a lookup compares, and what a translation is returned as.
//!
//! Git Extensions' texts carry WinForms mnemonics: `&Push` marks the P, `&&` is a literal
//! ampersand, and translations into languages with another script append the letter, as in
//! `推送(&P)`. gitextrust draws no mnemonics, so they are removed. An `&` followed by a space or
//! by nothing is a literal ampersand (`fetch & merge`).

use std::borrow::Cow;

/// The pieces of the canonical form of an English text, without allocating: mnemonics and `\r`
/// removed, `…` written as `...`.
#[derive(Clone)]
pub(crate) struct Canon<'a> {
    rest: &'a str,
    /// Translations keep their own ellipsis; English texts are unified so that they are found.
    unify_ellipsis: bool,
}

impl<'a> Canon<'a> {
    /// For the English text of a lookup or a key.
    pub(crate) fn english(text: &'a str) -> Self {
        // A leading `_` is the mnemonic marker of the Avalonia port's XAML.
        let rest = match text.strip_prefix('_') {
            Some(after) if after.starts_with(char::is_alphabetic) => after,
            _ => text,
        };
        Self {
            rest,
            unify_ellipsis: true,
        }
    }

    /// For a translated text.
    fn translation(text: &'a str) -> Self {
        Self {
            rest: text,
            unify_ellipsis: false,
        }
    }

    /// The bytes of the canonical form.
    pub(crate) fn bytes(self) -> impl Iterator<Item = u8> + 'a {
        self.flat_map(str::bytes)
    }
}

impl<'a> Iterator for Canon<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        loop {
            let rest = self.rest;
            let first = rest.chars().next()?;
            if let Some(len) = appended_mnemonic(rest) {
                self.rest = &rest[len..];
                continue;
            }
            let after = &rest[first.len_utf8()..];
            match first {
                '\r' => self.rest = after,
                '…' if self.unify_ellipsis => {
                    self.rest = after;
                    return Some("...");
                }
                '&' => match after.chars().next() {
                    Some('&') => {
                        self.rest = &after[1..];
                        return Some("&");
                    }
                    Some(next) if !next.is_whitespace() => self.rest = after,
                    _ => {
                        self.rest = after;
                        return Some("&");
                    }
                },
                _ => {
                    // Everything up to the next character that may need work.
                    let end = after
                        .find(['&', '\r', '…', '(', '（', ' '])
                        .map_or(rest.len(), |i| i + first.len_utf8());
                    self.rest = &rest[end..];
                    return Some(&rest[..end]);
                }
            }
        }
    }
}

/// The length of an appended mnemonic such as ` (&P)` or `（&P）` at the start of `text`.
fn appended_mnemonic(text: &str) -> Option<usize> {
    let open = text.trim_start_matches(' ');
    let open = open.strip_prefix('(').or_else(|| open.strip_prefix('（'))?;
    let mut letter = open.strip_prefix('&')?.chars();
    if !letter.next()?.is_ascii_alphanumeric() {
        return None;
    }
    let close = letter.as_str();
    let rest = close
        .strip_prefix(')')
        .or_else(|| close.strip_prefix('）'))?;
    Some(text.len() - rest.len())
}

/// `text` as it is shown: without mnemonic markers (`&Push`, `推送(&P)`), with `&&` as `&`.
/// The ellipsis and everything else stay. Borrows when there is nothing to remove.
pub fn strip_mnemonic(text: &str) -> Cow<'_, str> {
    if !text.contains(['&', '\r']) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(Canon::translation(text).collect())
}

/// The canonical English text that the tables are keyed by.
pub(crate) fn english_key(text: &str) -> String {
    Canon::english(text).collect()
}

/// What follows the words of a text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Decoration {
    Plain,
    Ellipsis,
    Colon,
}

/// `text` without a trailing ellipsis or colon, and which one it had.
pub(crate) fn split_decoration(text: &str) -> (&str, Decoration) {
    // French writes a (no-break) space before the colon.
    let space = [' ', '\u{a0}', '\u{202f}'];
    if let Some(core) = text.strip_suffix("...") {
        (core.trim_end_matches(space), Decoration::Ellipsis)
    } else if text.ends_with('…') {
        let core = text.trim_end_matches('…');
        (core.trim_end_matches(space), Decoration::Ellipsis)
    } else if let Some(core) = text.strip_suffix([':', '：']) {
        (core.trim_end_matches(space), Decoration::Colon)
    } else {
        (text, Decoration::Plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonics_are_removed_and_literal_ampersands_stay() {
        for (text, key) in [
            ("Push", "Push"),
            ("&Push", "Push"),
            ("Save &as", "Save as"),
            ("Commit && &push", "Commit & push"),
            ("fetch & merge", "fetch & merge"),
            ("A &", "A &"),
            ("推送(&P)", "推送"),
            ("推送 (&P)...", "推送..."),
            ("推送（&P）：", "推送："),
            (
                "Create new branch here (&x)...",
                "Create new branch here...",
            ),
            ("Show (all)", "Show (all)"),
            ("Open (&& close)", "Open (& close)"),
            ("_Push", "Push"),
            ("LOST_AND_FOUND _x", "LOST_AND_FOUND _x"),
            ("Push…", "Push..."),
            ("a\r\nb", "a\nb"),
            ("", ""),
        ] {
            assert_eq!(english_key(text), key, "{text:?}");
        }
    }

    #[test]
    fn strip_mnemonic_keeps_the_ellipsis_and_borrows() {
        assert!(matches!(strip_mnemonic("Push…"), Cow::Borrowed("Push…")));
        assert_eq!(strip_mnemonic("&Push…"), "Push…");
        assert_eq!(strip_mnemonic("_Push"), "_Push");
    }

    #[test]
    fn decorations() {
        use Decoration::*;
        assert_eq!(split_decoration("Push"), ("Push", Plain));
        assert_eq!(split_decoration("Push..."), ("Push", Ellipsis));
        assert_eq!(split_decoration("推送……"), ("推送", Ellipsis));
        assert_eq!(split_decoration("Auteur\u{a0}:"), ("Auteur", Colon));
        assert_eq!(split_decoration("作者："), ("作者", Colon));
        assert_eq!(split_decoration("Done."), ("Done.", Plain));
    }
}
