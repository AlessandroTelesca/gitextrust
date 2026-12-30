//! Patch files: write them (`format-patch`), apply them (`apply`, `am`), follow a running `am`
//! and read a patch file for viewing.
//!
//! Port of `FormFormatPatch`, `FormApplyPatch`, `FormViewPatch`, `PatchGrid` and
//! `GitModule.FormatPatch/GetRebasePatchFiles`.
//!
//! An `am` that stops is an operation like a rebase: [`operation_state`] reports
//! [`Operation::Am`](crate::Operation::Am), and [`continue_operation`](crate::continue_operation),
//! [`skip_operation`](crate::skip_operation), [`abort_operation`](crate::abort_operation) and
//! [`quit_operation`](crate::quit_operation) work on it ("Resolved", "Skip", "Abort").
//!
//! **What git throws away:** skip and abort of an `am` also delete files that were `git add`ed
//! while it was stopped (unstaged changes to files the patches do not touch are kept).

use std::ffi::OsString;
use std::io::{BufRead, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::discover::require_work_tree;
use crate::error::Result;
use crate::patch::{FilePatch, split_patch};
use crate::path;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{
    Before, OperationResult, commit_id, head_id, index_is_clean, invalid, no_editor,
    operation_state, run_shown, state_line,
};

/// This crate's file in `rebase-apply`: the numbers of the skipped patches.
const SKIPPED: &str = "gitextrust-skipped";

/// What [`format_patch`] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchSelection {
    /// The commits after `since` up to `to` (`since..to`); all of them up to `to` without
    /// `since`.
    Range {
        /// Not included.
        since: Option<String>,
        /// Included.
        to: String,
    },
    /// The commits selected in the revision list, **oldest first**, read as GE does: one is that
    /// commit; two are both ends of a range, everything between included; three or more are
    /// each written by itself.
    Commits(Vec<String>),
}

/// `(since, to)` as full ids.
type Span = (Option<String>, String);

fn parent_of(runner: &GitRunner, id: &str) -> Result<Option<String>> {
    let spec = format!("{id}^");
    let out = runner.run(["rev-parse", "--verify", "--quiet", &spec])?;
    Ok(out
        .success()
        .then(|| out.stdout_lossy().trim_end().to_owned()))
}

fn spans(runner: &GitRunner, selection: &PatchSelection) -> Result<Vec<Span>> {
    let id = |rev: &str| commit_id(runner, rev).map(|id| id.to_hex());
    let own = |rev: &str| -> Result<Span> {
        let to = id(rev)?;
        Ok((parent_of(runner, &to)?, to))
    };
    Ok(match selection {
        PatchSelection::Range { since, to } => {
            vec![(since.as_deref().map(id).transpose()?, id(to)?)]
        }
        PatchSelection::Commits(commits) => match commits.as_slice() {
            [] => return Err(invalid("select the commits to make patches of")),
            [one] => vec![own(one)?],
            [first, last] => vec![(own(first)?.0, id(last)?)],
            all => all.iter().map(|c| own(c)).collect::<Result<_>>()?,
        },
    })
}

/// Writes a patch file per commit into `directory` (made if missing) and returns them. Merge
/// commits have none. **Files of the same name are overwritten.**
pub fn format_patch(
    runner: &GitRunner,
    selection: &PatchSelection,
    directory: &Path,
) -> Result<Vec<PathBuf>> {
    let directory = runner.cwd().join(directory);
    if directory.as_os_str().as_bytes().contains(&b'\n') {
        return Err(invalid("not a directory to write patches to"));
    }
    let spans = spans(runner, selection)?;
    let mut written: Vec<PathBuf> = Vec::new();
    for (since, to) in spans {
        let mut args: Vec<OsString> = [
            "format-patch",
            "--find-renames",
            "--find-copies",
            "--break-rewrites",
            // Whatever `diff.noprefix` says.
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ]
        .map(OsString::from)
        .into();
        if matches!(selection, PatchSelection::Commits(c) if c.len() > 2) {
            args.push(format!("--start-number={}", written.len() + 1).into());
        }
        args.push("-o".into());
        args.push(directory.clone().into_os_string());
        match since {
            Some(since) => args.push(format!("{since}..{to}").into()),
            None => {
                args.push("--root".into());
                args.push(to.into());
            }
        }
        args.push("--".into());
        let out = runner.run_ok(&args)?;
        written.extend(
            out.stdout
                .split(|&b| b == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| runner.cwd().join(path::from_bytes(line))),
        );
    }
    if written.is_empty() {
        return Err(invalid("there is no commit to make a patch of"));
    }
    Ok(written)
}

/// The file is a plain diff, for [`apply_diff`], and not a mail for [`apply_mail_patches`]
/// (`FormApplyPatch.IsDiffFile`: the first line begins `diff ` or `Index: `).
pub fn is_diff_file(path: &Path) -> Result<bool> {
    let file = std::fs::File::open(path)?;
    let mut line = Vec::new();
    std::io::BufReader::new(file.take(4096)).read_until(b'\n', &mut line)?;
    Ok(line.starts_with(b"diff ") || line.starts_with(b"Index: "))
}

/// The files of a directory of patches, sorted by name ("Patch dir").
pub fn patch_files_in(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn patch_file(runner: &GitRunner, file: &Path) -> Result<OsString> {
    let file = runner.cwd().join(file);
    if !file.is_file() {
        return Err(invalid(format!("{} is not a file", file.display())));
    }
    Ok(file.into_os_string())
}

/// Applies a plain diff to the work tree (`git apply`): all of it or nothing. Nothing is
/// staged or committed.
pub fn apply_diff(
    runner: &GitRunner,
    file: &Path,
    ignore_whitespace: bool,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    require_work_tree(runner)?;
    let mut args: Vec<OsString> = vec!["apply".into()];
    if ignore_whitespace {
        args.push("--ignore-whitespace".into());
    }
    args.push("--".into());
    args.push(patch_file(runner, file)?);
    run_shown(runner, &args, context, &mut on_event)
}

/// "Add files" of the apply dialog (`FormAddFiles`): `git add` of the pathspec `filter`, with
/// `force` also of ignored files; with `dry_run` it only lists what would be added.
pub fn add_files(
    runner: &GitRunner,
    filter: &str,
    force: bool,
    dry_run: bool,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    require_work_tree(runner)?;
    if filter.is_empty() {
        return Err(invalid("enter what to add"));
    }
    let mut args: Vec<OsString> = vec!["add".into()];
    if dry_run {
        args.push("--dry-run".into());
    }
    if force {
        args.push("--force".into());
    }
    args.push("--".into());
    args.push(filter.into());
    run_shown(runner, &args, context, &mut on_event)
}

/// Options of [`apply_mail_patches`], the check boxes of the apply dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AmOptions {
    /// `--signoff`.
    pub sign_off: bool,
    /// `--ignore-whitespace`.
    pub ignore_whitespace: bool,
}

/// Commits the patches of mail files in the order given (`git am --3way`).
///
/// Refused while any operation is in progress and while changes are staged. Where it stops, see
/// the [module](self). A file that is no patch at all leaves nothing in progress.
pub fn apply_mail_patches(
    runner: &GitRunner,
    files: &[PathBuf],
    options: AmOptions,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    if files.is_empty() {
        return Err(invalid("no patch file"));
    }
    let apply = git_paths(runner, &["rebase-apply"])?
        .pop()
        .unwrap_or_default();
    if let Some(state) = operation_state(runner)? {
        return Err(invalid(format!(
            "finish the {} in progress first",
            state.operation.name()
        )));
    }
    if apply.exists() {
        return Err(invalid(format!("{} exists already", apply.display())));
    }
    let staged = match head_id(runner)? {
        Some(_) => !index_is_clean(runner)?,
        None => !runner.run_ok(["ls-files", "-z"])?.stdout.is_empty(),
    };
    if staged {
        return Err(invalid("commit or stash the staged changes first"));
    }
    let mut args: Vec<OsString> = vec!["am".into(), "--3way".into()];
    if options.sign_off {
        args.push("--signoff".into());
    }
    if options.ignore_whitespace {
        args.push("--ignore-whitespace".into());
    }
    args.push("--".into());
    for file in files {
        let path = patch_file(runner, file)?;
        if is_diff_file(Path::new(&path))? {
            return Err(invalid(format!(
                "{} is a plain diff, apply it as one",
                file.display()
            )));
        }
        args.push(path);
    }
    let before = Before::start(runner)?;
    let result = run_shown(&no_editor(runner), &args, context, &mut on_event);
    before.finish(runner, result)
}

/// Remembers that the current patch of the `am` in `dir` is skipped.
pub(crate) fn note_skipped(dir: &Path) -> Result<()> {
    if let Some(next) = state_line(dir.join("next")) {
        let file = dir.join(SKIPPED);
        let mut skipped = std::fs::read_to_string(&file).unwrap_or_default();
        skipped.push_str(&next);
        skipped.push('\n');
        std::fs::write(file, skipped)?;
    }
    Ok(())
}

/// How far a patch of a running `am` got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmPatchState {
    /// Committed.
    Applied,
    /// Where `am` stopped.
    Current,
    /// Still to come.
    Pending,
    /// Skipped (known if this crate skipped it, otherwise it reads as applied).
    Skipped,
}

/// A row of the patch grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmPatch {
    /// 1 for the first.
    pub number: usize,
    /// git's copy of the mail, readable with [`read_patch_file`].
    pub file: PathBuf,
    /// Who sent it, its date and subject.
    pub message: PatchMessage,
    /// Applied, current, ...
    pub state: AmPatchState,
}

/// The patches of the `am` in progress (`GetRebasePatchFiles`), empty if there is none.
pub fn am_patches(runner: &GitRunner) -> Result<Vec<AmPatch>> {
    let dir = git_paths(runner, &["rebase-apply"])?
        .pop()
        .unwrap_or_default();
    if !dir.join("applying").exists() {
        return Ok(Vec::new());
    }
    let number = |name| state_line(dir.join(name)).and_then(|s| s.trim().parse::<usize>().ok());
    let (next, last) = (number("next").unwrap_or(1), number("last").unwrap_or(0));
    let skipped = std::fs::read_to_string(dir.join(SKIPPED)).unwrap_or_default();
    let skipped: Vec<usize> = skipped.lines().filter_map(|l| l.parse().ok()).collect();
    Ok((1..=last)
        .map(|n| {
            let file = dir.join(format!("{n:04}"));
            let mail = std::fs::read(&file).unwrap_or_default();
            AmPatch {
                number: n,
                message: headers(&mail).unwrap_or_default(),
                file,
                state: match n {
                    n if skipped.contains(&n) => AmPatchState::Skipped,
                    n if n < next => AmPatchState::Applied,
                    n if n == next => AmPatchState::Current,
                    _ => AmPatchState::Pending,
                },
            }
        })
        .collect())
}

/// The mail headers of a patch; empty where it has none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatchMessage {
    /// `From:`, without the address if there is a name (as GE shows it).
    pub author: String,
    /// `Date:`, as written.
    pub date: String,
    /// `Subject:`, as written (`[PATCH 1/2] ...`).
    pub subject: String,
}

/// One file of a patch file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchedFile {
    /// Parsed, for the diff view.
    pub patch: FilePatch,
    /// Its bytes in the patch file.
    pub text: Vec<u8>,
    /// Index into [`PatchDocument::messages`], `None` for a plain diff.
    pub message: Option<usize>,
}

/// A patch file, for the "View patch file" window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatchDocument {
    /// The mails in it (`format-patch --stdout` puts many into one file).
    pub messages: Vec<PatchMessage>,
    /// The changed files, in order.
    pub files: Vec<PatchedFile>,
}

/// Reads a diff or mail patch. What cannot be understood is left out (only `diff --git` and
/// combined diffs have files, as in GE).
pub fn read_patch_file(path: &Path) -> Result<PatchDocument> {
    Ok(parse_document(&std::fs::read(path)?))
}

/// [`read_patch_file`] of a patch that is in memory, such as one a server sent.
pub fn parse_patch_document(data: &[u8]) -> PatchDocument {
    parse_document(data)
}

fn parse_document(data: &[u8]) -> PatchDocument {
    let mut document = PatchDocument::default();
    // Where each mail begins: at the start, or at an mbox `From ` line.
    let mut starts = Vec::new();
    let mut at = 0;
    let mut lines = data.split_inclusive(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        let mbox = line.starts_with(b"From ")
            && lines.peek().is_some_and(|next| header_name(next).is_some());
        if (mbox || at == 0)
            && let Some(message) = headers(&data[at..])
        {
            starts.push(at);
            document.messages.push(message);
        }
        at += line.len();
    }
    for (patch, range) in split_patch(data) {
        document.files.push(PatchedFile {
            patch,
            message: starts.iter().rposition(|&start| start <= range.start),
            text: data[range].to_vec(),
        });
    }
    document
}

/// `Name` of a `Name: value` line.
fn header_name(line: &[u8]) -> Option<&[u8]> {
    let colon = line.iter().position(|&b| b == b':')?;
    let name = &line[..colon];
    (!name.is_empty() && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-'))
        .then_some(name)
}

/// The headers of the mail `data` begins with; `None` if it is none.
fn headers(data: &[u8]) -> Option<PatchMessage> {
    let mut lines = data
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .peekable();
    lines.next_if(|line| line.starts_with(b"From "));
    let mut fields: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for line in lines {
        if line.first().is_some_and(|&b| b == b' ' || b == b'\t')
            && let Some((_, value)) = fields.last_mut()
        {
            value.extend_from_slice(line);
            continue;
        }
        let Some(name) = header_name(line) else {
            break;
        };
        let value = line[name.len() + 1..].trim_ascii_start();
        fields.push((name.to_ascii_lowercase(), value.to_vec()));
    }
    let field = |name: &[u8]| {
        fields
            .iter()
            .find(|f| f.0 == name)
            .map(|f| decode_words(&f.1))
    };
    let (from, date, subject) = (field(b"from"), field(b"date"), field(b"subject"));
    if from.is_none() && subject.is_none() {
        return None;
    }
    let from = from.unwrap_or_default();
    let author = match from.split_once('<') {
        Some((name, _)) if !name.trim().is_empty() => name.trim().trim_matches('"').to_owned(),
        _ => from,
    };
    Some(PatchMessage {
        author,
        date: date.unwrap_or_default(),
        subject: subject.unwrap_or_default(),
    })
}

/// Decodes the encoded words of a header (RFC 2047, `=?UTF-8?q?...?=`), in UTF-8 and Latin-1.
fn decode_words(value: &[u8]) -> String {
    let text = String::from_utf8_lossy(value);
    let mut result = String::new();
    let mut rest: &str = &text;
    // Bytes of adjacent words of one charset: a character may be split between them.
    let mut pending: Vec<u8> = Vec::new();
    let mut latin1 = false;
    let flush = |pending: &mut Vec<u8>, latin1: bool, result: &mut String| {
        if latin1 {
            result.extend(pending.iter().map(|&b| char::from(b)));
        } else {
            result.push_str(&String::from_utf8_lossy(pending));
        }
        pending.clear();
    };
    while let Some(start) = rest.find("=?") {
        let word = &rest[start + 2..];
        let parsed = word.split_once('?').and_then(|(charset, after)| {
            let (kind, after) = after.split_once('?')?;
            let (encoded, after) = after.split_once("?=")?;
            let bytes = match kind {
                "q" | "Q" => decode_q(encoded.as_bytes()),
                "b" | "B" => decode_base64(encoded.as_bytes()),
                _ => return None,
            };
            let charset = charset.to_ascii_lowercase();
            let latin1 = charset.starts_with("iso-8859-1") || charset == "latin1";
            Some((latin1, bytes, after))
        });
        let before = &rest[..start];
        let Some((is_latin1, bytes, after)) = parsed else {
            flush(&mut pending, latin1, &mut result);
            result.push_str(before);
            result.push_str("=?");
            rest = word;
            continue;
        };
        // Blanks between two encoded words are not part of the text.
        if !before.trim().is_empty() || is_latin1 != latin1 {
            flush(&mut pending, latin1, &mut result);
        }
        if !before.trim().is_empty() || (result.is_empty() && pending.is_empty()) {
            result.push_str(before);
        }
        latin1 = is_latin1;
        pending.extend(bytes);
        rest = after;
    }
    flush(&mut pending, latin1, &mut result);
    result.push_str(rest);
    result
}

fn decode_q(text: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let hex = text
            .get(at + 1..at + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (text[at], hex) {
            (b'=', Some(byte)) => {
                bytes.push(byte);
                at += 2;
            }
            (b'_', _) => bytes.push(b' '),
            (byte, _) => bytes.push(byte),
        }
        at += 1;
    }
    bytes
}

fn decode_base64(text: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for &c in text {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_header_words() {
        for (from, to) in [
            ("plain [PATCH] x", "plain [PATCH] x"),
            ("=?UTF-8?q?J=C3=BCrgen?= <j@x>", "Jürgen <j@x>"),
            ("=?UTF-8?q?a_b?= =?UTF-8?q?c?=", "a bc"),
            ("=?UTF-8?b?w6Q=?=", "ä"),
            ("=?ISO-8859-1?q?=E4?= tail", "ä tail"),
            ("Re: =?UTF-8?q?=C3?= =?UTF-8?q?=A4?=", "Re: ä"),
            ("not =? encoded", "not =? encoded"),
        ] {
            assert_eq!(decode_words(from.as_bytes()), to, "{from}");
        }
    }

    #[test]
    fn mails_and_plain_diffs() {
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n";
        let plain = parse_document(diff.as_bytes());
        assert!(plain.messages.is_empty());
        assert_eq!(plain.files.len(), 1);
        assert_eq!(plain.files[0].message, None);
        let mail = |subject: &str| {
            format!(
                "From 1111 Mon Sep 17 00:00:00 2001\nFrom: A B <a@x>\nDate: today\n\
                 Subject: [PATCH] {subject}\n one more\n\nFrom now on.\n---\n{diff}-- \n2.47.0\n\n"
            )
        };
        let two = parse_document(format!("{}{}", mail("x"), mail("y")).as_bytes());
        assert_eq!(two.messages.len(), 2);
        assert_eq!(two.messages[0].author, "A B");
        assert_eq!(two.messages[1].subject, "[PATCH] y one more");
        let of: Vec<_> = two.files.iter().map(|f| f.message).collect();
        assert_eq!(of, [Some(0), Some(1)]);
        assert_eq!(two.files[0].text, diff.as_bytes());
    }
}
