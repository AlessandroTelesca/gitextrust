//! A text the user reads goes through the lookup (`gitext_i18n::tr`, `tr_in`, `trf`), else it
//! stays English in every language. This reads the sources of gitext-app and gitext-ui and fails
//! on a literal that is given straight to something that shows it: a label, a button, a tooltip,
//! a menu entry, a dialog title, or a `format!` given to one of them.
//!
//! It knows the widgets and helpers by name (`METHODS` and `FUNCTIONS`); a new helper that shows
//! its argument belongs in the list. A text that is not to be translated (a product name, a word
//! of git's) says so with a comment `untranslated` on its line.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// `value.name(..)`: the positions of the arguments that are shown.
const METHODS: &[(&str, &[usize])] = &[
    ("label", &[0]),
    ("heading", &[0]),
    ("button", &[0]),
    ("small_button", &[0]),
    ("link", &[0]),
    ("hyperlink_to", &[0]),
    ("colored_label", &[1]),
    ("monospace", &[0]),
    ("code", &[0]),
    ("small", &[0]),
    ("strong", &[0]),
    ("weak", &[0]),
    ("on_hover_text", &[0]),
    ("on_disabled_hover_text", &[0]),
    ("hint_text", &[0]),
    ("selected_text", &[0]),
    ("menu_button", &[0]),
    ("collapsing", &[0]),
    ("with_title", &[0]),
    ("checkbox", &[1]),
    ("radio", &[1]),
    ("radio_value", &[2]),
    ("toggle_value", &[1]),
    ("selectable_label", &[1]),
    ("selectable_value", &[2]),
];

/// `name(..)`, `Type::name(..)`: the same.
const FUNCTIONS: &[(&str, &[usize])] = &[
    ("RichText::new", &[0]),
    ("Button::new", &[0]),
    ("Label::new", &[0]),
    ("Checkbox::new", &[1]),
    ("ViewportCommand::Title", &[0]),
    ("bar_menu", &[1]),
    ("button", &[1, 2]),
    ("choice", &[1]),
    ("choose", &[1, 2]),
    ("column", &[0]),
    ("commit_row", &[1]),
    ("dashboard_link", &[2]),
    ("default_button", &[2]),
    ("default_button_response", &[2]),
    ("dialog", &[2]),
    ("disabled_submenu", &[2]),
    ("entry", &[1, 2]),
    ("error_box", &[1, 2]),
    ("error_line", &[1]),
    ("field", &[1]),
    ("filter_label", &[1, 2]),
    ("group", &[1]),
    ("header_row", &[2]),
    ("inert", &[2]),
    ("inform", &[0, 1]),
    ("labeled", &[1]),
    ("link", &[2, 3]),
    ("menu_check", &[1]),
    ("menu_entry", &[2]),
    ("menu_item", &[2]),
    ("menu_radio", &[1]),
    ("message", &[1, 2]),
    ("mono", &[0]),
    ("note", &[1]),
    ("offer_resolve", &[1, 2]),
    ("offer_stash_resolve", &[1, 2]),
    ("path_box", &[3]),
    ("path_list", &[2]),
    ("perform_on_lines", &[1]),
    ("progress", &[1]),
    ("radio", &[2]),
    ("radio_value", &[3]),
    ("row", &[1]),
    ("say", &[0, 1]),
    ("secret_field", &[1]),
    ("show_message", &[1]),
    ("split_button", &[2, 3]),
    ("steady_dialog", &[2]),
    ("submenu", &[2]),
    ("submit_button", &[1]),
    ("tab_header", &[2]),
    ("tell", &[0, 1]),
    ("ticked_field", &[2]),
    ("token_field", &[1]),
    ("toolbar_button", &[2]),
    ("toolbar_button_text", &[2, 3]),
    ("upkeep_item", &[2]),
    ("url_row", &[1]),
    ("warning", &[0, 1]),
];

/// Names of `FUNCTIONS` that other functions have too; these draw only with `ui` first.
const GENERIC: &[&str] = &[
    "button", "entry", "field", "group", "link", "note", "row", "toggle",
];

#[test]
fn every_shown_literal_is_looked_up() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect(&manifest.join("src"), &mut files);
    collect(&manifest.join("../gitext-ui/src"), &mut files);
    assert!(files.len() > 100, "the sources were not found");
    let mut found = String::new();
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        for (line, text) in bypasses(&source) {
            let file = file.strip_prefix(manifest).unwrap_or(&file);
            let _ = writeln!(found, "{}:{line}: \"{text}\"", file.display());
        }
    }
    assert!(
        found.is_empty(),
        "shown to the user without the lookup: wrap in tr() or trf(), or mark the line with a \
         comment `untranslated` (docs/dev.md, Translations)\n{found}"
    );
}

#[test]
fn the_scan_sees_what_it_is_meant_to() {
    let caught = |code: &str| !bypasses(code).is_empty();
    assert!(caught(r#"ui.label("Name");"#));
    assert!(caught(r#"if ui.button("Close").clicked() {}"#));
    assert!(caught(r#"ui.link("Show all");"#));
    assert!(caught(
        r#"ui.colored_label(palette().error_text, "(unmerged)");"#
    ));
    assert!(caught(r#"ui.checkbox(&mut self.force, "Force");"#));
    assert!(caught(
        r#"menu_item(ui, Some(Icon::Push), "Push...", None, true);"#
    ));
    assert!(caught(r#"widgets::radio(ui, a == b, "Merge");"#));
    assert!(caught(r#"egui::Button::new("OK").min_size(size)"#));
    assert!(caught(r#"ui.label(format!("{n} commits"));"#));
    assert!(caught(
        r#"ui.label(RichText::new(if a { "Yes" } else { tr("No") }));"#
    ));
    assert!(caught(r#"error_line(ui, &format!("Failed: {e}"));"#));
    assert!(caught(r#"self.field(ui, "Project name", key, "");"#));
    assert!(!caught(r#"let project = group(found, "project");"#));
    assert!(!caught(r#"ui.label(tr("Name"));"#));
    assert!(!caught(r#"ui.label(trf("{0} commits", &[&n]));"#));
    assert!(!caught(r#"ui.label(format!("{} ({n})", tr("Commit")));"#));
    assert!(!caught(
        r#"ui.label("→"); ui.label(name); run(&["log", "--all"]);"#
    ));
    assert!(!caught(
        r#"let id = ui.make_persistent_id("list"); // ui.label("x y")"#
    ));
    assert!(!caught(r#"ui.label("SHA-1"); // untranslated"#));
    assert!(!caught(
        "#[cfg(test)]\nmod tests {\n    fn f() { ui.label(\"Name\"); }\n}\n"
    ));
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}

/// The literals of `source` that are shown as they are: (line, text).
fn bypasses(source: &str) -> Vec<(usize, String)> {
    let (code, literals) = strip(source);
    let code = code.as_bytes();
    literals
        .into_iter()
        .filter(|l| has_words(&l.text) && is_shown(code, l.at))
        .filter(|l| {
            // On its line or, where rustfmt has no room there, the one above.
            !source
                .lines()
                .skip(l.line.saturating_sub(2))
                .take(2)
                .any(|line| line.contains("untranslated"))
        })
        .map(|l| (l.line, l.text))
        .collect()
}

struct Literal {
    /// Where it starts in the stripped code.
    at: usize,
    line: usize,
    text: String,
}

/// `source` without comments, test modules and the insides of its literals (each literal is left
/// as `""`), so that brackets and commas can be counted; and the literals.
fn strip(source: &str) -> (String, Vec<Literal>) {
    let source = without_tests(source);
    let bytes = source.as_bytes();
    let mut code = Vec::with_capacity(bytes.len());
    let mut literals = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < bytes.len() {
        let rest = &source[i..];
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let end = rest.find("*/").map_or(rest.len(), |e| e + 2);
            line += rest[..end].matches('\n').count();
            i += end;
        } else if let Some((text, len)) = literal(rest, i.checked_sub(1).map(|p| bytes[p])) {
            literals.push(Literal {
                at: code.len(),
                line,
                text: text.to_owned(),
            });
            line += rest[..len].matches('\n').count();
            code.extend_from_slice(b"\"\"");
            i += len;
        } else if let Some(len) = char_literal(rest) {
            code.extend_from_slice(b"' '");
            i += len;
        } else {
            line += usize::from(bytes[i] == b'\n');
            code.push(bytes[i]);
            i += 1;
        }
    }
    (String::from_utf8(code).unwrap(), literals)
}

/// The string literal at the start of `rest`: its text as written and its length.
fn literal(rest: &str, before: Option<u8>) -> Option<(&str, usize)> {
    let in_a_word = before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    if let Some(raw) = rest.strip_prefix('r').filter(|_| !in_a_word) {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        let body = raw[hashes..].strip_prefix('"')?;
        let close = format!("\"{}", "#".repeat(hashes));
        let end = body.find(&close)?;
        return Some((&body[..end], 1 + hashes + 1 + end + close.len()));
    }
    let body = rest.strip_prefix('"')?;
    let mut chars = body.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => return Some((&body[..at], at + 2)),
            _ => {}
        }
    }
    None
}

/// The length of the character literal at the start of `rest`; a lifetime is none.
fn char_literal(rest: &str) -> Option<usize> {
    let body = rest.strip_prefix('\'')?;
    if body.starts_with('\\') {
        return body.get(2..)?.find('\'').map(|end| end + 4);
    }
    let first = body.chars().next()?;
    body[first.len_utf8()..]
        .starts_with('\'')
        .then(|| first.len_utf8() + 2)
}

/// `source` with the lines of its `#[cfg(test)]` modules emptied.
fn without_tests(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    // The indentation of the test module being skipped.
    let mut skipping: Option<usize> = None;
    let mut after_cfg = false;
    for line in source.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(of_module) = skipping {
            if indent == of_module && trimmed.starts_with('}') {
                skipping = None;
            }
        } else if after_cfg && trimmed.contains("mod ") && trimmed.ends_with('{') {
            skipping = Some(indent);
        } else {
            out.push_str(line);
        }
        after_cfg = trimmed.starts_with("#[cfg(test)]");
        out.push('\n');
    }
    out
}

/// Two letters in a row outside the `{}` of a `format!` and the escapes.
fn has_words(text: &str) -> bool {
    let mut braces = 0;
    let mut letters = 0;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
                letters = 0;
            }
            '{' => braces += 1,
            '}' => braces -= 1,
            c if braces == 0 && c.is_alphabetic() => {
                letters += 1;
                if letters == 2 {
                    return true;
                }
            }
            _ => letters = 0,
        }
    }
    false
}

/// Whether the literal at `at` is an argument a widget or helper shows, directly, through `if`
/// and `match`, or through a `format!`.
fn is_shown(code: &[u8], at: usize) -> bool {
    let mut end = at;
    loop {
        let Some((open, argument)) = enclosing(code, end) else {
            return false;
        };
        let (name, method, start) = callee(code, open);
        if name == "format!" {
            end = start;
            continue;
        }
        // `self.name(..)` is a helper of the type it is in, as `name(..)` is.
        let own = method && code[..start - 1].ends_with(b"self");
        let tables: &[&[(&str, &[usize])]] = match (method, own) {
            (true, false) => &[METHODS],
            (true, true) => &[METHODS, FUNCTIONS],
            (false, _) => &[FUNCTIONS],
        };
        return tables.iter().copied().flatten().any(|(sink, positions)| {
            // A helper's name that others have too is one only where it draws.
            let drawn = code[open + 1..].trim_ascii_start().starts_with(b"ui");
            let ours = (method && !own) || drawn || !GENERIC.contains(sink);
            let named = name == *sink || name.ends_with(&format!("::{sink}"));
            named && ours && positions.contains(&argument)
        });
    }
}

/// The `(` of the call that `end` is an argument of, and which argument.
fn enclosing(code: &[u8], end: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut argument = 0;
    let mut i = end;
    while i > 0 {
        i -= 1;
        match code[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
            b'(' => return Some((i, argument)),
            b'[' => return None,
            // The block of an `if`, an `else` or a `match` is part of the argument; any other
            // block ends the search.
            b'{' => {
                if !is_branch(&code[..i]) {
                    return None;
                }
                argument = 0;
            }
            b',' if depth == 0 => argument += 1,
            b';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Whether the text before a `{` is the head of an `if`, an `else`, a `match` or a match arm.
fn is_branch(before: &[u8]) -> bool {
    let head = before
        .rsplit(|b| matches!(b, b'(' | b',' | b';' | b'{' | b'}' | b'&'))
        .next()
        .unwrap_or_default();
    let head = String::from_utf8_lossy(head);
    let head = head.trim();
    head.starts_with("if ") || head.starts_with("match ") || head == "else" || head.ends_with("=>")
}

/// What is called at the `(` at `open`: its name, whether it is a method, and where the call
/// starts.
fn callee(code: &[u8], open: usize) -> (String, bool, usize) {
    let part = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'!');
    let mut start = open;
    while start > 0 && part(code[start - 1]) {
        start -= 1;
    }
    let name = String::from_utf8_lossy(&code[start..open]).into_owned();
    let method = start > 0 && code[start - 1] == b'.';
    (name, method, start)
}
