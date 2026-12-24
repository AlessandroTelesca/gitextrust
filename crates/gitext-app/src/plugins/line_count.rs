//! How the Statistics window counts lines: GE's `LineCounter` and `CodeFile`, rule by rule,
//! oddities included. One difference: the rules that look at the folder of a file see its path
//! in the repository, not where the repository happens to lie.

use std::collections::{HashMap, HashSet};

/// What one file adds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CodeFile {
    pub(super) total: u64,
    pub(super) blank: u64,
    pub(super) comment: u64,
    /// Lines of designer files and of generated regions.
    pub(super) designer: u64,
    pub(super) is_test: bool,
}

impl CodeFile {
    pub(super) fn code(&self) -> u64 {
        self.total - self.blank - self.comment - self.designer
    }
}

/// Which files are counted.
pub(super) struct Rules {
    /// With the dot, in lower case.
    extensions: HashSet<String>,
    /// What the folder of a file must not end with, in lower case.
    ignored: Vec<String>,
}

/// The file name of a path with `/`.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The folder of a path, with a `/` in front of it; empty for a file at the top.
fn folder(path: &str) -> String {
    path.rfind('/')
        .map_or_else(String::new, |at| format!("/{}", &path[..at]))
}

/// .NET's `Path.GetExtension`, in lower case: from the last dot of the name, if something
/// follows it.
pub(super) fn extension(path: &str) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(at) if at + 1 < name.len() => name[at..].to_lowercase(),
        _ => String::new(),
    }
}

impl Rules {
    /// The settings "Code files" (`*.c;*.h`) and "Directories to ignore (EndsWith)".
    pub(super) fn new(code_files: &str, directories: &str) -> Self {
        Self {
            extensions: code_files
                .replace('*', "")
                .split(';')
                .map(str::to_lowercase)
                .collect(),
            ignored: directories
                .replace('\\', "/")
                .split(';')
                // GE would ignore every folder for an empty entry.
                .filter(|d| !d.is_empty())
                .map(str::to_lowercase)
                .collect(),
        }
    }

    pub(super) fn counts(&self, path: &str) -> bool {
        self.extensions.contains(&extension(path)) && {
            let folder = folder(path).to_lowercase();
            !self.ignored.iter().any(|ignored| folder.ends_with(ignored))
        }
    }
}

/// The lines of all files counted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) total: u64,
    pub(super) blank: u64,
    pub(super) comment: u64,
    pub(super) designer: u64,
    pub(super) code: u64,
    /// Of `code`.
    pub(super) test: u64,
    /// Lines of code by extension.
    pub(super) per_extension: HashMap<String, u64>,
}

impl Counts {
    pub(super) fn add(&mut self, path: &str, data: &[u8]) {
        let file = count(path, data);
        self.total += file.total;
        self.blank += file.blank;
        self.comment += file.comment;
        self.designer += file.designer;
        self.code += file.code();
        *self.per_extension.entry(extension(path)).or_default() += file.code();
        if file.is_test || folder(path).to_lowercase().contains("test") {
            self.test += file.code();
        }
    }
}

/// The text of a file, by its byte order mark as .NET's `StreamReader` reads it.
fn decode(data: &[u8]) -> std::borrow::Cow<'_, str> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|&c| unit(c)).collect();
        String::from_utf16_lossy(&units).into()
    };
    match data {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest),
        _ => String::from_utf8_lossy(data),
    }
}

/// .NET's `ReadLine`: a line ends with `\n`, `\r\n` or `\r`.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(end) = rest.find(['\r', '\n']) else {
            return Some(std::mem::take(&mut rest));
        };
        let line = &rest[..end];
        let skip = if rest[end..].starts_with("\r\n") {
            2
        } else {
            1
        };
        rest = &rest[end + skip..];
        Some(line)
    })
}

const DESIGNER_REGIONS: [&str; 6] = [
    "#region Windows Form Designer generated code",
    "#Region \" Windows Form Designer generated code",
    "#region Component Designer generated code",
    "#Region \" Component Designer generated code \"",
    "#region Web Form Designer generated code",
    "#Region \" Web Form Designer Generated Code \"",
];

/// GE's `CodeFile.Parse`.
pub(super) fn count(path: &str, data: &[u8]) -> CodeFile {
    let extension = extension(path);
    let ext = extension.as_str();
    let name = file_name(path);
    let designer_file = (path.contains("Web References") && name == "Reference.cs")
        || name.to_lowercase().contains(".designer.");
    let markup = matches!(ext, ".xml" | ".html" | ".cshtml" | ".htm");
    let pascal = matches!(ext, ".pas" | ".inc");

    let mut file = CodeFile::default();
    let mut generated = false;
    let mut comment = false;
    for line in lines(&decode(data)) {
        let line = line.trim_start();
        let mut keep_flags = false;

        if DESIGNER_REGIONS.iter().any(|r| line.starts_with(r)) {
            generated = true;
        }
        if line.starts_with("/*") {
            comment = true;
        }
        if pascal
            && ((line.starts_with("(*") && !line.starts_with("(*$"))
                || (line.starts_with('{') && !line.starts_with("{$")))
        {
            comment = true;
        }
        if (ext == ".rb" || ext == ".pl") && line.starts_with("=begin") {
            comment = true;
        }
        if ext == ".lua" && line.starts_with("--[[") {
            comment = true;
        }
        if ext == ".m" && line.starts_with("%{") {
            comment = true;
        }
        let xml = markup || (ext == ".resx" && !generated);
        if xml && line.contains("<!--") {
            comment = true;
        }
        if ext == ".aspx" && line.contains("<%--") {
            comment = true;
        }
        let docstring = line.contains("'''") || line.contains("\"\"\"");
        if ext == ".py" && !comment && (line.starts_with("'''") || line.starts_with("\"\"\"")) {
            comment = true;
            keep_flags = true;
        }
        if !comment && !generated && line.starts_with("[Test") {
            file.is_test = true;
        }

        file.total += 1;
        if generated || designer_file {
            file.designer += 1;
        } else if line.is_empty() {
            file.blank += 1;
        } else if comment
            || line.starts_with('\'')
            || line.starts_with("//")
            || (matches!(ext, ".py" | ".rb" | ".pl") && line.starts_with('#'))
            || (ext == ".lua" && line.starts_with("--"))
            || (ext == ".cshtml" && line.contains("@*") && line.contains("*@"))
            || (ext == ".m" && line.starts_with('%'))
            || (matches!(ext, ".asm" | ".s" | ".inc") && line.starts_with(';'))
        {
            file.comment += 1;
        }

        if keep_flags {
            continue;
        }
        if generated && (line.contains("#endregion") || line.contains("#End Region")) {
            generated = false;
        }
        let ends = (comment && line.contains("*/"))
            || (pascal && (line.contains("*)") || line.contains('}')))
            || ((ext == ".rb" || ext == ".pl") && line.contains("=end"))
            || (ext == ".lua" && line.contains("]]"))
            || (ext == ".m" && line.contains("%}"))
            || ((markup || (ext == ".resx" && !generated)) && line.contains("-->"))
            || (ext == ".aspx" && line.contains("--%>"))
            || (ext == ".py" && docstring);
        if ends {
            comment = false;
        }
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (total, blank, comment, designer)
    fn lines_of(path: &str, text: &str) -> (u64, u64, u64, u64) {
        let file = count(path, text.as_bytes());
        (file.total, file.blank, file.comment, file.designer)
    }

    #[test]
    fn comments_blank_lines_and_code_are_told_apart() {
        let c = "// one\n\n/* two\n three\n*/\nint x; // code\n  \n' vb\n";
        assert_eq!(lines_of("a.c", c), (8, 2, 5, 0));
        assert_eq!(count("a.c", c.as_bytes()).code(), 1);
        // `#` is a comment in Python, not in C.
        assert_eq!(lines_of("a.c", "#include <x>\n"), (1, 0, 0, 0));
        let py = "# c\n\"\"\"\ndoc\n\"\"\"\nx = 1\n";
        assert_eq!(lines_of("a.py", py), (5, 0, 4, 0));
        let lua = "--[[\nblock\n]]\n-- line\nx=1\n";
        assert_eq!(lines_of("a.lua", lua), (5, 0, 4, 0));
        let html = "<!-- a\nb -->\n<p/>\n";
        assert_eq!(lines_of("a.HTML", html), (3, 0, 2, 0));
        let pas = "{ a\n}\n{$IFDEF}\n(* b *)\n; asm\n";
        assert_eq!(lines_of("a.pas", pas), (5, 0, 3, 0));
        assert_eq!(lines_of("a.inc", "; a\n"), (1, 0, 1, 0));
    }

    #[test]
    fn generated_code_counts_as_designer_lines() {
        let region = "a\n#region Windows Form Designer generated code\n\nb\n#endregion\nc\n";
        assert_eq!(lines_of("a.cs", region), (6, 0, 0, 4));
        assert_eq!(lines_of("x/Form.Designer.cs", "a\n\n// c\n"), (3, 0, 0, 3));
        assert_eq!(
            lines_of("Web References/s/Reference.cs", "a\n"),
            (1, 0, 0, 1)
        );
    }

    #[test]
    fn any_line_end_and_a_byte_order_mark_are_read() {
        assert_eq!(lines_of("a.c", "a\r\nb\rc\nd"), (4, 0, 0, 0));
        assert_eq!(count("a.c", b"\xEF\xBB\xBF// c\n").comment, 1);
        let utf16: Vec<u8> = "\u{FEFF}// c\r\nx\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let file = count("a.c", &utf16);
        assert_eq!((file.total, file.comment), (2, 1));
        assert_eq!(count("a.c", b"").total, 0);
    }

    #[test]
    fn files_are_chosen_by_extension_and_folder() {
        let rules = Rules::new("*.c;*.Cs", r"\Debug;/obj;");
        for (path, counted) in [
            ("a.c", true),
            ("a.CS", true),
            ("src/a.cs", true),
            ("a.h", false),
            ("Makefile", false),
            ("src/Debug/a.c", false),
            ("obj/a.c", false),
            ("obj/sub/a.c", true),
            ("myobj/a.c", true),
        ] {
            assert_eq!(rules.counts(path), counted, "{path}");
        }
        // A trailing `;` names the files without an extension.
        assert!(Rules::new("*.c;", "").counts("Makefile"));
    }

    #[test]
    fn test_code_is_a_test_file_or_lies_in_a_test_folder() {
        let mut counts = Counts::default();
        counts.add("src/a.cs", b"x\ny\n");
        counts.add("UnitTests/b.cs", b"x\n");
        counts.add("src/c.cs", b"[TestFixture]\nx\n");
        counts.add("test.cs", b"x\n");
        assert_eq!((counts.code, counts.test), (6, 3));
        assert_eq!(counts.per_extension[".cs"], 6);
    }
}
