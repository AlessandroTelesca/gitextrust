//! Reports which texts of the program have a translation.
//!
//! ```sh
//! scripts/cargo.sh run -p gitext-i18n --example coverage -- [--language de] [--out FILE]
//! ```
//!
//! It reads the string literals of `gitext-app` and `gitext-ui` and guesses which of them are
//! shown to the user, so the counts are estimates. A *near* text differs from one of Git
//! Extensions only in case, punctuation, ellipsis or spaces; changing it to theirs translates it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gitext_i18n::Language;

mod literals;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("coverage: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut language = "de".to_owned();
    let mut out = None::<PathBuf>;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        match arg.as_str() {
            "--language" => language = value,
            "--out" => out = Some(value.into()),
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    let language =
        Language::from_code(&language).ok_or_else(|| format!("unknown language {language}"))?;

    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("no parent folder")?;
    let mut files = Vec::new();
    for name in ["gitext-app", "gitext-ui"] {
        sources(&crates.join(name).join("src"), &mut files)?;
    }
    // Not texts of the window: descriptions of icons and fonts, and the output of `--bench`.
    files.retain(|path| {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        !["icons.rs", "fonts.rs", "bench.rs"].contains(&name)
    });
    files.sort();

    // (file, text) -> first line.
    let mut texts = BTreeMap::new();
    for path in &files {
        let source =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path
            .strip_prefix(crates)
            .unwrap_or(path)
            .display()
            .to_string();
        for literal in literals::literals(&source) {
            let text = numbered(&literal.text);
            if is_shown(&text) {
                texts.entry((name.clone(), text)).or_insert(literal.line);
            }
        }
    }

    let report = report(language, &texts);
    match out {
        Some(out) => {
            std::fs::write(&out, &report).map_err(|e| format!("{}: {e}", out.display()))?
        }
        None => print!("{report}"),
    }
    // The summary also goes to the terminal when the report does not.
    eprint!("{}", report.split("\n\n").next().unwrap_or_default());
    eprintln!();
    Ok(())
}

fn sources(folder: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            sources(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// Rust's placeholders as .NET's: `{} of {name}` becomes `{0} of {1}`.
fn numbered(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let mut next = 0;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("{{") {
            out.push('{');
            rest = after;
        } else if let Some(end) = rest.find('}') {
            let _ = write!(out, "{{{next}}}");
            next += 1;
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    out.push_str(rest);
    out.replace("}}", "}")
}

/// A guess whether a literal is a text of the window and not a name, key, path or git argument.
fn is_shown(text: &str) -> bool {
    let words = {
        // What is left without placeholders.
        let mut left = text.to_owned();
        for n in 0..10 {
            left = left.replace(&format!("{{{n}}}"), "");
        }
        left
    };
    let Some(first) = words.trim().chars().next() else {
        return false;
    };
    if !words.chars().any(char::is_lowercase) || "-/.~%$<[#:=".contains(first) {
        return false;
    }
    // Shortcuts and command lines stay as they are.
    if [
        "refs/", "http://", "https://", "git ", "gdbus ", "busctl ", "Ctrl+", "Alt+", "Shift+",
    ]
    .iter()
    .any(|prefix| words.starts_with(prefix))
    {
        return false;
    }
    let one_word = !words.trim().contains(char::is_whitespace);
    if one_word {
        let core = words.trim_end_matches(['.', '…', ':', '?', '!']);
        return first.is_uppercase() && !core.contains(['_', '.', '/', '=', ':', '-', '(']);
    }
    // Two or more words; lower case ones are fragments such as "and {0} more".
    !words.contains("::")
}

/// What two texts must share to be near each other.
fn loose(text: &str) -> String {
    let mut text = text.to_owned();
    for n in 0..10 {
        text = text.replace(&format!("{{{n}}}"), "");
    }
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn report(language: Language, texts: &BTreeMap<(String, String), usize>) -> String {
    let entries = language.entries();
    let mut near_to = BTreeMap::new();
    for &(english, translated) in entries {
        near_to
            .entry(loose(english))
            .or_insert((english, translated));
    }

    let (mut found, mut near, mut missing) = (Vec::new(), Vec::new(), Vec::new());
    let mut distinct: [BTreeSet<&str>; 3] = Default::default();
    for ((file, text), line) in texts {
        let translated = language.tr(text);
        let at = format!("{file}:{line}");
        // A translation that is the English text is still one.
        if translated != text
            || entries
                .binary_search_by_key(&text.as_str(), |e| e.0)
                .is_ok()
        {
            found.push(format!("  {at}  {text:?} -> {translated:?}"));
            distinct[0].insert(text);
        } else if let Some((english, translated)) = near_to.get(&loose(text)) {
            near.push(format!(
                "  {at}  {text:?}\n      Git Extensions has {english:?} -> {translated:?}"
            ));
            distinct[1].insert(text);
        } else {
            missing.push((file, format!("  {line:5}  {text:?}")));
            distinct[2].insert(text);
        }
    }

    let mut per_file: BTreeMap<&str, [usize; 2]> = BTreeMap::new();
    for (file, text) in texts.keys() {
        let counts = per_file.entry(file).or_default();
        counts[1] += 1;
        counts[0] += usize::from(distinct[0].contains(text.as_str()));
    }

    let mut out = format!(
        "Translation coverage for {} ({}): {} distinct texts in the sources\n\
         translated {}, near {}, none {}\n\
         (by place in a file: {} translated, {} near, {} none)\n",
        language.english_name(),
        language.code(),
        distinct.iter().map(BTreeSet::len).sum::<usize>(),
        distinct[0].len(),
        distinct[1].len(),
        distinct[2].len(),
        found.len(),
        near.len(),
        missing.len(),
    );
    out.push_str("\n== Per file: translated / texts ==\n");
    for (file, [translated, all]) in &per_file {
        let _ = writeln!(out, "  {translated:4} / {all:4}  {file}");
    }
    let _ = write!(out, "\n== Near ({}) ==\n{}\n", near.len(), near.join("\n"));
    let _ = write!(out, "\n== No translation ({}) ==\n", missing.len());
    let mut last = None;
    for (file, line) in &missing {
        if last != Some(*file) {
            let _ = writeln!(out, "{file}");
            last = Some(*file);
        }
        let _ = writeln!(out, "{line}");
    }
    let _ = write!(
        out,
        "\n== Translated ({}) ==\n{}\n",
        found.len(),
        found.join("\n")
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_which_literals_are_texts() {
        for text in [
            "Push",
            "Push...",
            "Author:",
            "Create branch",
            "and {0} more",
            "{0} files changed",
        ] {
            assert!(is_shown(text), "{text}");
        }
        for text in [
            "",
            "{0}",
            "HEAD",
            "--all",
            "status",
            "refs/heads/{0}",
            "create_branch_dialog",
            "Cargo.toml",
            "{0}/{1}",
            "gitext_app::{0} x",
            "Ctrl+Shift+B",
        ] {
            assert!(!is_shown(text), "{text}");
        }
        assert_eq!(numbered("{} of {name:?} {{x}}"), "{0} of {1} {x}");
        assert_eq!(loose("Commit & push..."), loose("Commit && Push"));
    }
}
