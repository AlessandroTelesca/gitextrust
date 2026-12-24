//! Staging, unstaging and discarding single lines and hunks.
//!
//! Port of `GitCommands/Patches/PatchManager.cs` (`GetSelectedLinesAsPatch`,
//! `GetSelectedLinesAsNewPatch`, `SubChunk.ToIndexPatch`, `Chunk.ParseChunk`,
//! `CorrectHeaderForNewFile`, `CorrectHeaderForRenamedFile`) and the `git apply` call of
//! `FileViewer.StageSelectedLines`. The C# works on the text selection of the viewer; here the
//! selection is a set of lines, which need not be contiguous.
//!
//! # Selection
//!
//! A selected line is `(hunk, line)`: indices into `diff.files[0].hunks[hunk].lines[line]` of the
//! [`FileDiff`] the user is looking at. Only [`Added`](LineKind::Added) and
//! [`Removed`](LineKind::Removed) lines mean something; context lines and
//! `\ No newline at end of file` markers may be part of the selection and are ignored. The marker
//! occupies an index of its own, like any line. Indices past the end are an error.
//!
//! The diff comes from [`unstaged_diff`](crate::unstaged_diff) (to stage) or
//! [`staged_diff`](crate::staged_diff) (to unstage), made with [`IgnoreWhitespace::None`]; it
//! must still describe the files. After applying, read the status and the diffs again.
//!
//! # Differences from the C#
//!
//! * The end-of-file newline is tracked per line, so that staging lines appended after a last
//!   line without newline cannot glue two lines together (the C# produces `bB` from `b` + `B`
//!   when only the added line is selected).
//! * A selection with gaps keeps the order of the file.
//! * Hunk positions account for the hunks that are left out, so a patch cannot land on an equal
//!   block elsewhere.
//! * Staging some lines of a deleted file keeps the file with the other lines (the C# leaves the
//!   deletion header, and git rejects the patch).
//! * Unstaging lines of a renamed or copied file keeps the rename or copy staged (the C#
//!   corrects the header only for "reset", so unstaging one line also undoes the rename).
//! * Resetting lines restores content only: a change of the file mode (`chmod +x`) stays.
//! * A symbolic link is a whole file: a partial patch of its target breaks the link.
//!
//! [`IgnoreWhitespace::None`]: crate::IgnoreWhitespace::None

use std::collections::HashSet;
use std::io;

use crate::discover::require_work_tree;
use crate::error::{GitError, Result};
use crate::patch::{FileDiff, FilePatch, Hunk, LineKind, parse_patch, split_raw};
use crate::runner::GitRunner;

/// Which way a partial patch goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialMode {
    /// Built from the unstaged diff, applied forwards.
    Stage,
    /// Built from the staged diff, applied with `--reverse`.
    Unstage,
}

/// A changed line of one side.
#[derive(Clone, Copy)]
struct Change<'a> {
    text: &'a [u8],
    selected: bool,
    no_eol: bool,
}

/// The emitted body of one hunk.
#[derive(Default)]
struct Body {
    bytes: Vec<u8>,
    old: u32,
    new: u32,
}

impl Body {
    fn push(&mut self, prefix: u8, text: &[u8], no_eol: bool) {
        self.old += u32::from(prefix != b'+');
        self.new += u32::from(prefix != b'-');
        self.bytes.push(prefix);
        self.bytes.extend_from_slice(text);
        self.bytes.push(b'\n');
        if no_eol {
            self.bytes
                .extend_from_slice(b"\\ No newline at end of file\n");
        }
    }

    /// One run of removed and added lines (`SubChunk.ToIndexPatch`). Unselected lines that
    /// exist on the side the patch is matched against become context, the others are dropped.
    fn change(&mut self, removed: &[Change<'_>], added: &[Change<'_>], mode: PartialMode) {
        let stage = mode == PartialMode::Stage;
        let any_selected_add = added.iter().any(|a| a.selected);
        let any_kept_add = added.iter().any(|a| !a.selected);
        for r in removed {
            if r.selected {
                // Unstaging: kept added lines follow it in the result, so it needs a newline.
                self.push(b'-', r.text, r.no_eol && (stage || !any_kept_add));
            } else if stage {
                if r.no_eol && any_selected_add {
                    // Lines are appended after it: it gets a newline.
                    self.push(b'-', r.text, true);
                    self.push(b'+', r.text, false);
                } else {
                    self.push(b' ', r.text, r.no_eol);
                }
            }
        }
        for a in added {
            if a.selected {
                self.push(b'+', a.text, a.no_eol);
            } else if !stage {
                self.push(b' ', a.text, a.no_eol);
            }
        }
    }
}

/// git leaves out the `index` line (and with it the mode) if a submodule is only dirty.
fn is_submodule(file: &FilePatch) -> bool {
    file.is_submodule()
        || (!file.header.iter().any(|l| l.starts_with("index "))
            && file
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .any(|l| l.kind == LineKind::Removed && l.text.starts_with("Subproject commit ")))
}

/// The body of `hunk` for the selected lines, or `None` if none of its changes is selected.
fn hunk_body(
    hunk: &Hunk,
    raw: &[&[u8]],
    selected: &dyn Fn(usize) -> bool,
    mode: PartialMode,
) -> Option<Body> {
    let mut body = Body::default();
    let mut removed: Vec<Change<'_>> = Vec::new();
    let mut added: Vec<Change<'_>> = Vec::new();
    let mut any = false;
    let flush = |body: &mut Body, removed: &mut Vec<_>, added: &mut Vec<_>| {
        body.change(removed, added, mode);
        removed.clear();
        added.clear();
    };
    for (i, (line, raw_line)) in hunk.lines.iter().zip(raw).enumerate() {
        let text = raw_line.get(1..).unwrap_or(&[]);
        let no_eol = hunk
            .lines
            .get(i + 1)
            .is_some_and(|next| next.kind == LineKind::NoNewlineMarker);
        let change = || Change {
            text,
            selected: selected(i),
            no_eol,
        };
        match line.kind {
            LineKind::Context => {
                flush(&mut body, &mut removed, &mut added);
                body.push(b' ', text, no_eol);
            }
            LineKind::Removed => {
                if !added.is_empty() {
                    flush(&mut body, &mut removed, &mut added);
                }
                any |= selected(i);
                removed.push(change());
            }
            LineKind::Added => {
                any |= selected(i);
                added.push(change());
            }
            LineKind::NoNewlineMarker => {}
        }
    }
    flush(&mut body, &mut removed, &mut added);
    any.then_some(body)
}

/// `--- /dev/null` has to name the file when lines of a new file are unstaged: the file stays
/// in the index (`CorrectHeaderForNewFile`).
fn correct_header_for_new_file(header: &[&[u8]]) -> Vec<Vec<u8>> {
    let name = header.iter().find_map(|l| l.strip_prefix(b"+++ "));
    header
        .iter()
        .filter(|l| !l.starts_with(b"new file mode "))
        .map(|&l| match name {
            Some(name) if l.starts_with(b"--- ") => [b"--- ", name].concat(),
            _ => l.to_vec(),
        })
        .collect()
}

/// The counterpart for a deleted file of which only some lines are staged.
fn correct_header_for_deleted_file(header: &[&[u8]]) -> Vec<Vec<u8>> {
    let name = header.iter().find_map(|l| l.strip_prefix(b"--- "));
    header
        .iter()
        .filter(|l| !l.starts_with(b"deleted file mode "))
        .map(|&l| match name {
            Some(name) if l.starts_with(b"+++ ") => [b"+++ ", name].concat(),
            _ => l.to_vec(),
        })
        .collect()
}

/// Drops the rename or copy from the header: the patch changes lines of the new name only
/// (`CorrectHeaderForRenamedFile`).
fn correct_header_for_renamed_file(header: &[&[u8]]) -> Vec<Vec<u8>> {
    let Some(new) = header.iter().find_map(|l| l.strip_prefix(b"+++ ")) else {
        return header.iter().map(|l| l.to_vec()).collect();
    };
    // `b/name` or, quoted, `"b/name"`.
    let mut old = new.to_vec();
    if let Some(i) = old.iter().position(|&b| b == b'b') {
        old[i] = b'a';
    }
    let bare = |name: &[u8]| name.strip_suffix(b"\t").unwrap_or(name).to_vec();
    header
        .iter()
        .filter(|l| {
            !l.starts_with(b"similarity index ")
                && !l.starts_with(b"rename from ")
                && !l.starts_with(b"rename to ")
                && !l.starts_with(b"copy from ")
                && !l.starts_with(b"copy to ")
        })
        .map(|&l| {
            if l.starts_with(b"diff --git ") {
                [&b"diff --git "[..], &bare(&old), b" ", &bare(new)].concat()
            } else if l.starts_with(b"--- ") {
                [&b"--- "[..], &old].concat()
            } else {
                l.to_vec()
            }
        })
        .collect()
}

/// Without the `old mode` and `new mode` lines, which only a header can start with: every line
/// of a hunk starts with ` `, `+`, `-`, `\` or `@`.
fn without_mode_change(patch: &[u8]) -> Vec<u8> {
    patch
        .split_inclusive(|&b| b == b'\n')
        .filter(|l| !l.starts_with(b"old mode ") && !l.starts_with(b"new mode "))
        .flatten()
        .copied()
        .collect()
}

fn unsupported(message: &str) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message))
}

/// Builds the patch that stages or unstages the `selected` lines of one file.
///
/// `raw` is git's patch of **one** file ([`FileDiff::raw`]); `selected` holds `(hunk, line)`
/// pairs, see the [module documentation](self). Returns `Ok(None)` if no changed line is
/// selected. Binary files, symbolic links, submodules, combined diffs, patches without hunks and
/// type changes (two patches) can only be staged as a whole and give an `InvalidInput` error.
pub fn build_partial_patch(
    raw: &[u8],
    selected: &[(usize, usize)],
    mode: PartialMode,
) -> Result<Option<Vec<u8>>> {
    let files = parse_patch(raw);
    let [file] = &files[..] else {
        return Err(unsupported("partial staging needs the patch of one file"));
    };
    if file.is_binary
        || file.is_combined
        || file.is_symlink()
        || is_submodule(file)
        || file.hunks.is_empty()
    {
        return Err(unsupported("this file can only be staged as a whole"));
    }
    let raw_file = split_raw(raw).ok_or_else(|| unsupported("not a patch"))?;
    if selected.iter().any(|&(h, l)| {
        raw_file
            .hunks
            .get(h)
            .is_none_or(|(hunk, _)| l >= hunk.lines.len())
    }) {
        return Err(unsupported("the selection does not match the diff"));
    }
    let selected: HashSet<(usize, usize)> = selected.iter().copied().collect();

    let mut hunks = Vec::new();
    // New minus old lines of the hunks already emitted.
    let mut delta = 0i64;
    let mut new_lines = 0;
    for (h, (hunk, lines)) in raw_file.hunks.iter().enumerate() {
        let Some(body) = hunk_body(hunk, lines, &|l| selected.contains(&(h, l)), mode) else {
            continue;
        };
        // Number of lines in front of the hunk; an empty side is numbered by that line.
        let before = |start: u32, len: u32| i64::from(start) - i64::from(len > 0);
        let (old_before, new_before) = match mode {
            PartialMode::Stage => {
                let old = before(hunk.old_start, hunk.old_len);
                (old, old + delta)
            }
            PartialMode::Unstage => {
                let new = before(hunk.new_start, hunk.new_len);
                (new - delta, new)
            }
        };
        let start = |before: i64, len: u32| (before + i64::from(len > 0)).max(0);
        let at = format!(
            "@@ -{},{} +{},{} @@\n",
            start(old_before, body.old),
            body.old,
            start(new_before, body.new),
            body.new
        );
        hunks.extend_from_slice(at.as_bytes());
        hunks.extend_from_slice(&body.bytes);
        delta += i64::from(body.new) - i64::from(body.old);
        new_lines += body.new;
    }
    if hunks.is_empty() {
        return Ok(None);
    }

    let header = &raw_file.header[..];
    let has = |prefix: &[u8]| header.iter().any(|l| l.starts_with(prefix));
    let header: Vec<Vec<u8>> = match mode {
        PartialMode::Unstage if has(b"new file mode ") => correct_header_for_new_file(header),
        PartialMode::Unstage if has(b"rename from ") || has(b"copy from ") => {
            correct_header_for_renamed_file(header)
        }
        PartialMode::Stage if new_lines > 0 && has(b"deleted file mode ") => {
            correct_header_for_deleted_file(header)
        }
        _ => header.iter().map(|l| l.to_vec()).collect(),
    };
    let mut patch = Vec::new();
    for line in header {
        patch.extend_from_slice(&line);
        patch.push(b'\n');
    }
    patch.append(&mut hunks);
    Ok(Some(patch))
}

/// `git apply --cached [--reverse] --whitespace=nowarn -`: applies a patch to the index only.
///
/// A patch without any context line (`context_lines: 0`) needs `--unidiff-zero`, which is added
/// then.
pub fn apply_cached(runner: &GitRunner, patch: &[u8], reverse: bool) -> Result<()> {
    let zero = !has_context(&parse_patch(patch));
    apply(runner, patch, ApplyTo::Index, reverse, zero)
}

/// What `git apply` changes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ApplyTo {
    Index,
    WorkTree,
}

fn has_context(files: &[FilePatch]) -> bool {
    files
        .iter()
        .flat_map(|f| &f.hunks)
        .any(|h| h.lines.iter().any(|l| l.kind == LineKind::Context))
}

fn apply(
    runner: &GitRunner,
    patch: &[u8],
    to: ApplyTo,
    reverse: bool,
    unidiff_zero: bool,
) -> Result<()> {
    // Outside a work tree `git apply` patches the files of the directory it is run in.
    if to == ApplyTo::WorkTree {
        require_work_tree(runner)?;
    }
    let mut args = vec![
        "-c",
        "apply.ignoreWhitespace=no",
        "apply",
        "--whitespace=nowarn",
    ];
    if to == ApplyTo::Index {
        args.push("--cached");
    }
    if reverse {
        args.push("--reverse");
    }
    if unidiff_zero {
        args.push("--unidiff-zero");
    }
    args.push("-");
    runner
        .clone()
        .with_read_only(false)
        .run_ok_with_input(args, patch)?;
    Ok(())
}

fn apply_lines(
    runner: &GitRunner,
    diff: &FileDiff,
    selected: &[(usize, usize)],
    mode: PartialMode,
) -> Result<bool> {
    let Some(patch) = build_partial_patch(&diff.raw, selected, mode)? else {
        return Ok(false);
    };
    // Decided by the source: unselected lines turned into context do not make a diff without
    // context one with it.
    let zero = !has_context(&diff.files);
    apply(
        runner,
        &patch,
        ApplyTo::Index,
        mode == PartialMode::Unstage,
        zero,
    )?;
    Ok(true)
}

/// Every line of hunk `hunk`.
fn whole_hunk(diff: &FileDiff, hunk: usize) -> Result<Vec<(usize, usize)>> {
    let lines = diff
        .files
        .first()
        .and_then(|f| f.hunks.get(hunk))
        .ok_or_else(|| unsupported("no such hunk"))?;
    Ok((0..lines.lines.len()).map(|l| (hunk, l)).collect())
}

/// Stages the selected lines of an [`unstaged_diff`](crate::unstaged_diff). `Ok(false)` if the
/// selection holds no change.
pub fn stage_lines(
    runner: &GitRunner,
    diff: &FileDiff,
    selected: &[(usize, usize)],
) -> Result<bool> {
    apply_lines(runner, diff, selected, PartialMode::Stage)
}

/// Unstages the selected lines of a [`staged_diff`](crate::staged_diff). `Ok(false)` if the
/// selection holds no change.
pub fn unstage_lines(
    runner: &GitRunner,
    diff: &FileDiff,
    selected: &[(usize, usize)],
) -> Result<bool> {
    apply_lines(runner, diff, selected, PartialMode::Unstage)
}

/// Discards the selected lines of an [`unstaged_diff`](crate::unstaged_diff) in the work tree
/// (GE's "Reset selected lines", `PatchManager.GetResetWorkTreeLinesAsPatch`); the index is not
/// touched. The patch is the one that would unstage these lines, applied in reverse to the file:
/// selected added lines are removed, selected removed lines come back. The file keeps its mode.
/// **This cannot be undone.**
/// `Ok(false)` if the selection holds no change; an error, and no change, if the file no longer
/// matches the diff.
pub fn reset_lines_worktree(
    runner: &GitRunner,
    diff: &FileDiff,
    selected: &[(usize, usize)],
) -> Result<bool> {
    let Some(patch) = build_partial_patch(&diff.raw, selected, PartialMode::Unstage)? else {
        return Ok(false);
    };
    let zero = !has_context(&diff.files);
    apply(
        runner,
        &without_mode_change(&patch),
        ApplyTo::WorkTree,
        true,
        zero,
    )?;
    Ok(true)
}

/// Stages hunk number `hunk` of an [`unstaged_diff`](crate::unstaged_diff).
pub fn stage_hunk(runner: &GitRunner, diff: &FileDiff, hunk: usize) -> Result<bool> {
    stage_lines(runner, diff, &whole_hunk(diff, hunk)?)
}

/// Unstages hunk number `hunk` of a [`staged_diff`](crate::staged_diff).
pub fn unstage_hunk(runner: &GitRunner, diff: &FileDiff, hunk: usize) -> Result<bool> {
    unstage_lines(runner, diff, &whole_hunk(diff, hunk)?)
}
