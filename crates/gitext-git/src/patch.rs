//! Patches: parsing unified diffs, and reading the patch of one file of a commit.
//!
//! Port of `GitCommands/Patches/PatchProcessor.cs` (splitting and header parsing) with the line
//! numbering of `DiffLineNumAnalyzer`. Differences: hunks and lines are parsed out, driven by
//! the line counts of the `@@` header; there are no ANSI colours because git is never asked for
//! them; content is decoded as UTF-8 (lossily), the raw bytes are kept beside it.
//!
//! # Command
//!
//! ```text
//! git --literal-pathspecs -c core.quotepath=false diff-tree -r -p --find-renames --find-copies
//!     --unified=<n> --submodule=short --ignore-submodules=none --no-ext-diff --no-textconv
//!     --src-prefix=a/ --dst-prefix=b/ <base> <commit> -- [<old path>] <path>
//! ```
//!
//! Combined diffs, of conflicts and merges (`diff --cc`, `diff --combined`), are parsed too
//! ([`FilePatch::is_combined`]). Their lines have a column per parent in front.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::cache::CommandCache;
use crate::diff::{DiffSpec, MODE_SUBMODULE, MODE_SYMLINK, parse_mode};
use crate::error::Result;
use crate::path;
use crate::runner::GitRunner;

/// Which whitespace differences are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IgnoreWhitespace {
    /// Show everything.
    #[default]
    None,
    /// `--ignore-space-at-eol`
    AtEol,
    /// `--ignore-space-change`
    Changes,
    /// `--ignore-all-space`
    All,
}

/// How a patch is produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchOptions {
    /// Unchanged lines around each change (`--unified`).
    pub context_lines: u32,
    /// Whitespace handling.
    pub ignore_whitespace: IgnoreWhitespace,
}

impl Default for PatchOptions {
    fn default() -> Self {
        PatchOptions {
            context_lines: 3,
            ignore_whitespace: IgnoreWhitespace::None,
        }
    }
}

/// What a [`Line`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// Present on both sides.
    Context,
    /// Only on the new side.
    Added,
    /// Only on the old side.
    Removed,
    /// `\ No newline at end of file`; it refers to the line just before it.
    NoNewlineMarker,
}

/// One line of a hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Added, removed, ...
    pub kind: LineKind,
    /// The content without the leading `+`, `-` or space, and without the `\n`; a `\r` of a
    /// CRLF file is kept. For [`LineKind::NoNewlineMarker`] the whole marker line. In a
    /// [combined diff](FilePatch::is_combined) the columns of the parents are **kept**, one per
    /// [`Hunk::parents`].
    pub text: String,
    /// Line number in the old file (context and removed lines).
    pub old_lineno: Option<u32>,
    /// Line number in the new file (context and added lines).
    pub new_lineno: Option<u32>,
}

/// One `@@` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// First old line.
    pub old_start: u32,
    /// Number of old lines.
    pub old_len: u32,
    /// First new line.
    pub new_start: u32,
    /// Number of new lines.
    pub new_len: u32,
    /// Text after the closing `@@` (usually the enclosing function), may be empty.
    pub section_header: String,
    /// The lines in patch order.
    pub lines: Vec<Line>,
    /// The first line and the number of lines in each parent, of a hunk of a combined diff;
    /// `old_start` and `old_len` are then the first of them, and no line has an old number.
    /// Empty for any other hunk.
    pub parents: Vec<(u32, u32)>,
}

/// The part of a patch that belongs to one `diff --git` header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FilePatch {
    /// All lines from `diff --git` up to the first hunk (mode, index, rename, `---`, `+++`,
    /// `Binary files`, ...), without newlines.
    pub header: Vec<String>,
    /// Path before the change; `None` for an added file.
    pub old_path: Option<PathBuf>,
    /// Path after the change; `None` for a deleted file.
    pub new_path: Option<PathBuf>,
    /// Mode before (from `old mode`, `deleted file mode` or `index`), if the header says so.
    pub old_mode: Option<u32>,
    /// Mode after (from `new mode`, `new file mode` or `index`), if the header says so.
    pub new_mode: Option<u32>,
    /// Similarity in percent of a rename or copy.
    pub similarity: Option<u8>,
    /// `true` if this is a copy (`copy from` / `copy to`).
    pub is_copy: bool,
    /// git treats the content as binary (`Binary files ... differ`); there are no hunks.
    pub is_binary: bool,
    /// A combined diff (`diff --cc`): what the result differs in from each of several parents.
    /// It cannot be applied, so none of it can be staged by lines.
    pub is_combined: bool,
    /// The changed blocks; empty for pure renames, mode changes, empty files and binary files.
    pub hunks: Vec<Hunk>,
}

impl FilePatch {
    /// The new path, or the old one for a deletion.
    pub fn path(&self) -> Option<&Path> {
        self.new_path.as_deref().or(self.old_path.as_deref())
    }

    /// Either side is a symbolic link, whose content is its target: it has no lines that could
    /// be staged or reset one by one.
    pub fn is_symlink(&self) -> bool {
        [self.old_mode, self.new_mode].contains(&Some(MODE_SYMLINK))
    }

    /// The old and new mode differ.
    pub fn mode_changed(&self) -> bool {
        matches!((self.old_mode, self.new_mode), (Some(a), Some(b)) if a != b)
    }

    /// Either side is a submodule; the hunk then holds `Subproject commit <id>` lines.
    pub fn is_submodule(&self) -> bool {
        self.old_mode == Some(MODE_SUBMODULE) || self.new_mode == Some(MODE_SUBMODULE)
    }
}

/// The patch of one file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDiff {
    /// Usually one entry. A type change (file to symlink, ...) has two: the deletion and the
    /// addition. Empty if the file did not change.
    pub files: Vec<FilePatch>,
    /// git's output for these entries, byte for byte.
    pub raw: Vec<u8>,
}

impl FileDiff {
    /// [`raw`](Self::raw) as text, invalid UTF-8 replaced.
    pub fn raw_text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.raw)
    }
}

/// The patch of `path` in `spec`. Cached.
///
/// For a rename or copy pass the source in `old_path` ([`ChangedFile::old_path`]); without it
/// git cannot pair the two and the file shows as added.
///
/// [`ChangedFile::old_path`]: crate::ChangedFile::old_path
pub fn file_diff(
    runner: &GitRunner,
    cache: &CommandCache,
    spec: &DiffSpec,
    path: &Path,
    old_path: Option<&Path>,
    options: &PatchOptions,
) -> Result<FileDiff> {
    let base = spec.resolve_base(runner, cache)?;
    let mut args: Vec<OsString> = [
        "--literal-pathspecs",
        "-c",
        "core.quotepath=false",
        "diff-tree",
        "-r",
        "-p",
        "--find-renames",
        "--find-copies",
        "--submodule=short",
        "--ignore-submodules=none",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(format!("--unified={}", options.context_lines).into());
    match options.ignore_whitespace {
        IgnoreWhitespace::None => {}
        IgnoreWhitespace::AtEol => args.push("--ignore-space-at-eol".into()),
        IgnoreWhitespace::Changes => args.push("--ignore-space-change".into()),
        IgnoreWhitespace::All => args.push("--ignore-all-space".into()),
    }
    args.push(base.to_hex().into());
    args.push(spec.commit.to_hex().into());
    args.push("--".into());
    if let Some(old) = old_path {
        args.push(old.into());
    }
    args.push(path.into());
    let out = runner.run_cached(cache, args)?;

    // With a copy, the output also holds the change of the source file: keep only `path`
    // (`GitModule.GetPatch`).
    let mut diff = FileDiff::default();
    for (file, range) in split_patch(&out.stdout) {
        if file.path() == Some(path) {
            diff.raw.extend_from_slice(&out.stdout[range]);
            diff.files.push(file);
        }
    }
    Ok(diff)
}

/// Parses any number of concatenated file patches (`git diff`, `diff-tree -p`, `format-patch`).
/// Text before the first `diff` header is skipped. Never fails: what cannot be understood is left
/// out. Paths are expected to carry one prefix component (`a/`, `b/`), git's default.
pub fn parse_patch(patch: &[u8]) -> Vec<FilePatch> {
    split_patch(patch).into_iter().map(|(f, _)| f).collect()
}

/// [`parse_patch`] with the byte range of each entry.
pub(crate) fn split_patch(patch: &[u8]) -> Vec<(FilePatch, std::ops::Range<usize>)> {
    let mut lines = Lines {
        data: patch,
        pos: 0,
    };
    let mut result = Vec::new();
    while let Some(line) = lines.peek() {
        let start = lines.pos;
        lines.next();
        let file = if let Some(rest) = line.strip_prefix(b"diff --git ") {
            parse_file(line, rest, &mut lines)
        } else if let Some(rest) = line
            .strip_prefix(b"diff --cc ")
            .or_else(|| line.strip_prefix(b"diff --combined "))
        {
            parse_combined(line, rest, &mut lines)
        } else {
            continue;
        };
        result.push((file, start..lines.pos));
    }
    result
}

/// Lines split at `\n` only, so that `\r` stays part of the content.
struct Lines<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Lines<'a> {
    fn peek(&self) -> Option<&'a [u8]> {
        let rest = self.data.get(self.pos..).filter(|r| !r.is_empty())?;
        let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        Some(&rest[..end])
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        let line = self.peek()?;
        self.pos = (self.pos + line.len() + 1).min(self.data.len());
        Some(line)
    }
}

fn is_diff_header(line: &[u8]) -> bool {
    line.starts_with(b"diff --git ")
        || line.starts_with(b"diff --cc ")
        || line.starts_with(b"diff --combined ")
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Removes the `a/` (or other one-component) prefix.
fn strip_prefix_component(name: &[u8]) -> &[u8] {
    match name.iter().position(|&b| b == b'/') {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

/// The path of a `---` / `+++` line: `None` for `/dev/null`.
fn side_path(rest: &[u8]) -> Option<PathBuf> {
    // git ends a name containing spaces with a tab; a name containing a tab is quoted.
    let name = match path::unquote(rest) {
        Some((bytes, _)) => bytes,
        None => rest.split(|&b| b == b'\t').next().unwrap_or(rest).to_vec(),
    };
    (name != b"/dev/null").then(|| path::from_bytes(strip_prefix_component(&name)))
}

/// The two names of a `diff --git a/x b/y` line. Ambiguous when unquoted names contain spaces,
/// so this is only used when no `rename`, `---` or `+++` line says more (mode changes, binary
/// and empty files), and then both names are the same.
fn header_paths(rest: &[u8]) -> Option<(PathBuf, PathBuf)> {
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    let name = |raw: &[u8]| path::from_bytes(strip_prefix_component(&path::unquoted(raw)));
    if rest.starts_with(b"\"") {
        let (_, used) = path::unquote(rest)?;
        let b = rest.get(used + 1..)?;
        return Some((name(&rest[..used]), name(b)));
    }
    if let Some(i) = rest.windows(2).position(|w| w == b" \"") {
        return Some((name(&rest[..i]), name(&rest[i + 1..])));
    }
    let spaces = || (0..rest.len()).filter(|&i| rest[i] == b' ');
    let split = spaces()
        .find(|&i| name(&rest[..i]) == name(&rest[i + 1..]))
        .or_else(|| spaces().next())?;
    Some((name(&rest[..split]), name(&rest[split + 1..])))
}

/// Parses the header and hunks that follow a `diff --git` line.
fn parse_file(first: &[u8], rest: &[u8], lines: &mut Lines<'_>) -> FilePatch {
    let mut file = FilePatch {
        header: vec![lossy(first)],
        ..FilePatch::default()
    };
    // `Some(None)` is `/dev/null`.
    let mut minus: Option<Option<PathBuf>> = None;
    let mut plus: Option<Option<PathBuf>> = None;
    let mut from = None;
    let mut to = None;
    let mut added = false;
    let mut deleted = false;
    let plain = |raw: &[u8]| path::from_bytes(&path::unquoted(raw));

    while let Some(line) = lines.peek() {
        let mode = |v: &[u8]| parse_mode(v.trim_ascii_end());
        if let Some(v) = line.strip_prefix(b"old mode ") {
            file.old_mode = mode(v);
        } else if let Some(v) = line.strip_prefix(b"new mode ") {
            file.new_mode = mode(v);
        } else if let Some(v) = line.strip_prefix(b"new file mode ") {
            file.new_mode = mode(v);
            added = true;
        } else if let Some(v) = line.strip_prefix(b"deleted file mode ") {
            file.old_mode = mode(v);
            deleted = true;
        } else if let Some(v) = line.strip_prefix(b"index ") {
            // "index <old>..<new> <mode>": the mode is there when it did not change.
            if let Some(m) = v.split(|&b| b == b' ').nth(1).and_then(mode) {
                file.old_mode = Some(m);
                file.new_mode = Some(m);
            }
        } else if let Some(v) = line.strip_prefix(b"similarity index ") {
            file.similarity = std::str::from_utf8(v)
                .ok()
                .and_then(|s| s.trim_end().strip_suffix('%'))
                .and_then(|s| s.parse().ok());
        } else if let Some(v) = line.strip_prefix(b"rename from ") {
            from = Some(plain(v));
        } else if let Some(v) = line.strip_prefix(b"rename to ") {
            to = Some(plain(v));
        } else if let Some(v) = line.strip_prefix(b"copy from ") {
            from = Some(plain(v));
            file.is_copy = true;
        } else if let Some(v) = line.strip_prefix(b"copy to ") {
            to = Some(plain(v));
        } else if let Some(v) = line.strip_prefix(b"--- ") {
            minus = Some(side_path(v));
        } else if let Some(v) = line.strip_prefix(b"+++ ") {
            plus = Some(side_path(v));
        } else if line.starts_with(b"Binary files ") {
            file.is_binary = true;
        } else if line.starts_with(b"GIT binary patch") {
            // `--binary` output: encoded data up to the next header.
            file.is_binary = true;
            file.header.push(lossy(line));
            while lines.peek().is_some_and(|l| !is_diff_header(l)) {
                lines.next();
            }
            break;
        } else if !line.starts_with(b"dissimilarity index ") {
            break;
        }
        file.header.push(lossy(line));
        lines.next();
    }

    while let Some(hunk) = parse_hunk(lines, &mut Vec::new()) {
        file.hunks.push(hunk);
    }

    let (a, b) = header_paths(rest).unzip();
    file.old_path = (!added)
        .then(|| from.or_else(|| minus.unwrap_or(a)))
        .flatten();
    file.new_path = (!deleted)
        .then(|| to.or_else(|| plus.unwrap_or(b)))
        .flatten();
    file
}

/// A combined diff: header and hunks.
fn parse_combined(first: &[u8], rest: &[u8], lines: &mut Lines<'_>) -> FilePatch {
    let name = path::from_bytes(&path::unquoted(rest.trim_ascii_end()));
    let mut file = FilePatch {
        header: vec![lossy(first)],
        old_path: Some(name.clone()),
        new_path: Some(name),
        is_combined: true,
        ..FilePatch::default()
    };
    // `* Unmerged path x` and the like may follow instead of hunks.
    while let Some(line) = lines.peek() {
        if is_diff_header(line) || line.starts_with(b"@@") || line.starts_with(b"* ") {
            break;
        }
        file.is_binary |= line.starts_with(b"Binary files ");
        file.header.push(lossy(line));
        lines.next();
    }
    while let Some(hunk) = parse_combined_hunk(lines) {
        file.hunks.push(hunk);
    }
    file
}

/// `@@@ -a,b -c,d +e,f @@@[ section]`, with one `@` more and one `-` range more per parent.
fn parse_combined_header(line: &[u8]) -> Option<Hunk> {
    let ats = line.iter().take_while(|&&b| b == b'@').count();
    if ats < 3 {
        return None;
    }
    let rest = line.get(ats..)?;
    let end = rest
        .windows(ats + 1)
        .position(|w| w.first() == Some(&b' ') && w[1..].iter().all(|&b| b == b'@'))?;
    let mut ranges = std::str::from_utf8(&rest[..end]).ok()?.split_whitespace();
    let parents = (1..ats)
        .map(|_| parse_range(ranges.next()?.strip_prefix('-')?))
        .collect::<Option<Vec<_>>>()?;
    let (new_start, new_len) = parse_range(ranges.next()?.strip_prefix('+')?)?;
    let (old_start, old_len) = *parents.first()?;
    let section = &rest[end + 1 + ats..];
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        section_header: lossy(section.strip_prefix(b" ").unwrap_or(section)),
        lines: Vec::new(),
        parents,
    })
}

/// The next hunk of a combined diff. It goes on as long as lines start with a column per parent,
/// which nothing that may follow does.
fn parse_combined_hunk(lines: &mut Lines<'_>) -> Option<Hunk> {
    let mut hunk = parse_combined_header(lines.peek()?)?;
    lines.next();
    let columns = hunk.parents.len();
    let mut new = hunk.new_start;
    while let Some(line) = lines.peek() {
        let marks = line.get(..columns);
        let kind = match marks {
            _ if line.starts_with(b"\\") => LineKind::NoNewlineMarker,
            Some(marks) if marks.iter().all(|b| b" +-".contains(b)) => {
                if marks.contains(&b'-') {
                    LineKind::Removed
                } else if marks.contains(&b'+') {
                    LineKind::Added
                } else {
                    LineKind::Context
                }
            }
            _ => break,
        };
        lines.next();
        let in_result = matches!(kind, LineKind::Context | LineKind::Added);
        hunk.lines.push(Line {
            kind,
            text: lossy(line),
            old_lineno: None,
            new_lineno: in_result.then_some(new),
        });
        if in_result {
            new = new.saturating_add(1);
        }
    }
    Some(hunk)
}

/// `start[,len]`, the length defaulting to 1.
fn parse_range(text: &str) -> Option<(u32, u32)> {
    match text.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// `@@ -a[,b] +c[,d] @@[ section]`
fn parse_hunk_header(line: &[u8]) -> Option<Hunk> {
    let rest = line.strip_prefix(b"@@ -")?;
    let end = rest.windows(3).position(|w| w == b" @@")?;
    let (old, new) = std::str::from_utf8(&rest[..end]).ok()?.split_once(" +")?;
    let (old_start, old_len) = parse_range(old)?;
    let (new_start, new_len) = parse_range(new)?;
    let section = &rest[end + 3..];
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        section_header: lossy(section.strip_prefix(b" ").unwrap_or(section)),
        lines: Vec::new(),
        parents: Vec::new(),
    })
}

/// One file patch as raw bytes, for building partial patches ([`crate::partial`]). Line `l` of
/// `hunks[h]` here is line `l` of `hunks[h]` in the parsed [`FilePatch`].
pub(crate) struct RawFile<'a> {
    /// The lines of [`FilePatch::header`].
    pub header: Vec<&'a [u8]>,
    /// Every hunk with its lines, prefix included, without `\n`.
    pub hunks: Vec<(Hunk, Vec<&'a [u8]>)>,
}

/// Splits the first file patch of `patch` into raw lines.
pub(crate) fn split_raw(patch: &[u8]) -> Option<RawFile<'_>> {
    let (file, range) = split_patch(patch).into_iter().next()?;
    let mut lines = Lines {
        data: &patch[range],
        pos: 0,
    };
    let header = (0..file.header.len()).map_while(|_| lines.next()).collect();
    let mut hunks = Vec::new();
    let mut raw = Vec::new();
    while let Some(hunk) = parse_hunk(&mut lines, &mut raw) {
        hunks.push((hunk, std::mem::take(&mut raw)));
    }
    Some(RawFile { header, hunks })
}

/// The next hunk, if the next line starts one. The line counts of the header decide where it
/// ends, so content that looks like a header (and trailers of mails) cannot confuse it. The raw
/// bytes of every line are appended to `raw`.
fn parse_hunk<'a>(lines: &mut Lines<'a>, raw: &mut Vec<&'a [u8]>) -> Option<Hunk> {
    let mut hunk = parse_hunk_header(lines.peek()?)?;
    lines.next();
    let mut old = hunk.old_start;
    let mut new = hunk.new_start;
    let mut old_left = hunk.old_len;
    let mut new_left = hunk.new_len;
    while let Some(line) = lines.peek() {
        let (kind, text) = match line.split_first() {
            // Also after the last counted line.
            Some((b'\\', _)) => (LineKind::NoNewlineMarker, line),
            _ if old_left == 0 && new_left == 0 => break,
            Some((b' ', text)) if old_left > 0 && new_left > 0 => (LineKind::Context, text),
            // `diff.suppressBlankEmpty` drops the space of empty context lines.
            None if old_left > 0 && new_left > 0 => (LineKind::Context, line),
            Some((b'-', text)) if old_left > 0 => (LineKind::Removed, text),
            Some((b'+', text)) if new_left > 0 => (LineKind::Added, text),
            _ => break,
        };
        lines.next();
        raw.push(line);
        let mut entry = Line {
            kind,
            text: lossy(text),
            old_lineno: None,
            new_lineno: None,
        };
        if matches!(kind, LineKind::Context | LineKind::Removed) {
            entry.old_lineno = Some(old);
            old = old.saturating_add(1);
            old_left -= 1;
        }
        if matches!(kind, LineKind::Context | LineKind::Added) {
            entry.new_lineno = Some(new);
            new = new.saturating_add(1);
            new_left -= 1;
        }
        hunk.lines.push(entry);
    }
    Some(hunk)
}

#[cfg(test)]
mod tests;
