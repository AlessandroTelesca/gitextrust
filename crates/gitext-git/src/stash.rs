//! Stashes: list, save, apply, pop, drop, clear and what a stash holds.
//!
//! Port of `FormStash`, `Commands.StashSave`, `GitModule.GetStashes/GetStashDiffFiles` and the
//! stash commands of `GitUICommands`.
//!
//! Every function here blocks until git is done. None of them talks to a remote. Mistakes this
//! module finds itself are [`GitError::Io`] with
//! [`InvalidInput`](io::ErrorKind::InvalidInput) (or
//! [`Unsupported`](io::ErrorKind::Unsupported) for a git that is too old); what git refuses is
//! [`GitError::Failed`] with git's message.
//!
//! The selectors (`stash@{1}`) shift whenever a stash is saved or dropped, by the application or
//! anything else. So [`apply_stash`], [`pop_stash`] and [`drop_stash`] take the [`Stash`] the
//! user saw and do nothing if its selector no longer names the same commit.
//!
//! The stashes are shared by all work trees of a repository.
//!
//! What differs from GE: a drop, pop or apply of a stash that moved is refused (GE applies it by
//! commit id), and "stash selected files" with an empty selection is refused instead of stashing
//! everything.
//!
//! A git quirk to know about when saving selected files ([`SaveStash::paths`]): changes already
//! **staged** in other files are recorded in the stash too (they also stay staged), so applying
//! it later brings them back.

use std::collections::{BTreeSet, HashSet};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use crate::cache::CommandCache;
use crate::commit::printed;
use crate::diff::{ChangedFile, DiffSpec, changed_files};
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::{GitRunner, Output};

/// One entry of the stash list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// Position in the list; 0 is the newest.
    pub index: usize,
    /// `stash@{index}`, valid until the list changes.
    pub selector: String,
    /// The stash commit: what identifies the entry.
    pub id: ObjectId,
    /// The branch it was made on; `None` with a detached HEAD or if git's subject names none
    /// (an autostash, `stash store`).
    pub branch: Option<String>,
    /// The message: the user's, or `abc1234 subject of HEAD` if none was given.
    pub message: String,
    /// git's whole line, which GE shows: `On main: message`, `WIP on main: abc1234 subject`.
    pub subject: String,
    /// When it was made, seconds since the epoch.
    pub time: i64,
}

/// What [`save_stash`] puts away. The default is everything tracked, with git's own message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaveStash {
    /// Empty for git's `WIP on ...`.
    pub message: String,
    /// `-u`: untracked (not ignored) files too.
    pub include_untracked: bool,
    /// `--keep-index`: what is staged stays in the work tree and the index.
    pub keep_index: bool,
    /// `--staged`: only what is staged. Needs git 2.35, and goes with none of the other
    /// choices.
    pub staged: bool,
    /// Only these files, relative to the work tree root (GE's "stash selected files"); `None`
    /// is everything. An untracked file needs `include_untracked`. For a rename name both the
    /// old and the new path.
    pub paths: Option<Vec<PathBuf>>,
}

/// A successful [`save_stash`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedStash {
    /// The new stash commit; `None` if there was nothing to stash.
    pub id: Option<ObjectId>,
    /// What git printed.
    pub output: String,
}

/// A stash that was applied or popped, possibly with conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedStash {
    /// Files left in conflict, relative to the work tree root. If there are any, the stash
    /// entry was kept.
    pub conflicts: Vec<PathBuf>,
    /// The entry was removed from the list: only by a [`pop_stash`] without conflicts.
    pub dropped: bool,
    /// What git printed.
    pub output: String,
}

impl AppliedStash {
    /// The work tree has conflicts to resolve.
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }
}

/// A file a stash holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashFile {
    /// The change.
    pub file: ChangedFile,
    /// What to give [`file_diff`](crate::file_diff) for its patch, with `file.path` and
    /// `file.old_path`.
    pub spec: DiffSpec,
    /// It was untracked when stashed.
    pub untracked: bool,
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

fn writer(runner: &GitRunner) -> GitRunner {
    runner.clone().with_read_only(false)
}

fn failed(args: &str, out: &Output, note: &str) -> GitError {
    let mut stderr = printed(out);
    if !note.is_empty() {
        stderr.push('\n');
        stderr.push_str(note);
    }
    GitError::Failed {
        args: args.into(),
        code: out.code,
        stderr,
    }
}

/// The version of the runner's git.
pub(crate) fn git_version(runner: &GitRunner) -> Result<(u32, u32)> {
    let text = runner.run_ok(["version"])?.stdout_lossy();
    let parsed = text.split_whitespace().nth(2).and_then(|version| {
        let mut parts = version.split('.').map(str::parse::<u32>);
        match (parts.next(), parts.next()) {
            (Some(Ok(major)), Some(Ok(minor))) => Some((major, minor)),
            _ => None,
        }
    });
    parsed.ok_or_else(|| GitError::Parse(format!("git version: {}", text.trim())))
}

/// The stash list, newest first.
pub fn list_stashes(runner: &GitRunner) -> Result<Vec<Stash>> {
    let out = runner.run_ok(["stash", "list", "-z", "--format=%H%x00%ct%x00%gs"])?;
    parse_stashes(&out.stdout)
}

fn parse_stashes(output: &[u8]) -> Result<Vec<Stash>> {
    let bad = || GitError::Parse("unexpected stash list output".into());
    let output = output.strip_suffix(b"\0").unwrap_or(output);
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<&[u8]> = output.split(|&b| b == 0).collect();
    let (entries, rest) = fields.as_chunks::<3>();
    if !rest.is_empty() {
        return Err(bad());
    }
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let subject = String::from_utf8_lossy(entry[2]).into_owned();
            let (branch, message) = split_subject(&subject);
            Ok(Stash {
                index,
                selector: format!("stash@{{{index}}}"),
                id: ObjectId::from_hex(entry[0]).ok_or_else(bad)?,
                branch,
                message,
                time: std::str::from_utf8(entry[1])
                    .ok()
                    .and_then(|t| t.parse().ok())
                    .ok_or_else(bad)?,
                subject,
            })
        })
        .collect()
}

/// `WIP on <branch>: <commit>` and `On <branch>: <message>`; a ref name cannot hold `: `.
fn split_subject(subject: &str) -> (Option<String>, String) {
    let rest = subject
        .strip_prefix("WIP on ")
        .or_else(|| subject.strip_prefix("On "));
    match rest.and_then(|r| r.split_once(": ")) {
        Some((branch, message)) => (
            (branch != "(no branch)").then(|| branch.to_owned()),
            message.to_owned(),
        ),
        None => (None, subject.to_owned()),
    }
}

fn stash_tip(runner: &GitRunner) -> Result<Option<ObjectId>> {
    let out = runner.run(["rev-parse", "--verify", "--quiet", "refs/stash"])?;
    Ok(out.stdout_lossy().trim().parse().ok())
}

/// `Commands.StashSave`, always as `stash push`. The paths go through stdin.
fn save_args(options: &SaveStash) -> Vec<String> {
    let mut args = vec!["stash".to_owned(), "push".to_owned()];
    if options.include_untracked {
        args.push("--include-untracked".into());
    }
    if options.keep_index {
        args.push("--keep-index".into());
    }
    if options.staged {
        args.push("--staged".into());
    }
    let message = options.message.trim();
    if !message.is_empty() {
        args.push(format!("--message={message}"));
    }
    if options.paths.is_some() {
        args.push("--pathspec-from-file=-".into());
        args.push("--pathspec-file-nul".into());
    }
    args
}

/// The paths `git -z` printed.
fn listed(runner: &GitRunner, args: &[&str]) -> Result<Vec<Vec<u8>>> {
    let out = runner.run_ok(args)?;
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// The pathspecs for `paths`, NUL separated, and whether `--include-untracked` goes with them.
///
/// git refuses a path that is gone from the index (a staged deletion, the old name of a staged
/// rename), and with `--include-untracked` fails only after it made the stash entry. Such a
/// selection is named the other way round: everything, except the other changed files.
fn pathspecs(
    runner: &GitRunner,
    paths: &[PathBuf],
    include_untracked: bool,
) -> Result<(Vec<u8>, bool)> {
    let mut input = Vec::new();
    let mut add = |magic: &str, path: &[u8]| {
        input.extend_from_slice(magic.as_bytes());
        input.extend_from_slice(path);
        input.push(0);
    };
    let selected: HashSet<&[u8]> = paths.iter().map(|p| p.as_os_str().as_bytes()).collect();
    let diff = ["diff", "--name-only", "--no-renames", "-z"];
    let cached = [&diff[..], &["--cached"]].concat();
    let deleted = listed(runner, &[&cached[..], &["--diff-filter=D"]].concat())?;
    if !deleted.iter().any(|p| selected.contains(p.as_slice())) {
        for path in paths {
            add(":(literal)", path.as_os_str().as_bytes());
        }
        return Ok((input, include_untracked));
    }
    let untracked = listed(
        runner,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    if untracked.iter().any(|p| selected.contains(p.as_slice())) {
        return Err(invalid(
            "git cannot stash new untracked files together with deleted or renamed ones: \
             stash them one after the other",
        ));
    }
    let mut others: BTreeSet<Vec<u8>> = listed(runner, &cached)?.into_iter().collect();
    others.extend(listed(runner, &diff)?);
    add(":(top)", b"");
    for path in others {
        if !selected.contains(path.as_slice()) {
            add(":(top,exclude,literal)", &path);
        }
    }
    Ok((input, false))
}

/// Saves a stash and takes the changes out of the work tree.
///
/// If git fails after it made the stash entry (with [`SaveStash::staged`], when a staged file
/// also has unstaged changes to the same lines), the error says that the entry exists and the
/// work tree was left as it was.
pub fn save_stash(runner: &GitRunner, options: &SaveStash) -> Result<SavedStash> {
    if let Some(paths) = &options.paths
        && (paths.is_empty() || paths.iter().any(|p| p.as_os_str().is_empty()))
    {
        return Err(invalid("no files selected to stash"));
    }
    if options.staged {
        if options.include_untracked || options.keep_index || options.paths.is_some() {
            return Err(invalid(
                "stashing only the staged changes cannot be combined with other choices",
            ));
        }
        if git_version(runner)? < (2, 35) {
            return Err(GitError::Io(io::Error::new(
                io::ErrorKind::Unsupported,
                "stashing only the staged changes needs git 2.35 or newer",
            )));
        }
    }
    let mut options = options.clone();
    let mut input = Vec::new();
    if let Some(paths) = &options.paths {
        (input, options.include_untracked) = pathspecs(runner, paths, options.include_untracked)?;
    }
    let args = save_args(&options);
    let before = stash_tip(runner)?;
    let writer = writer(runner);
    let out = match &options.paths {
        Some(_) => writer.run_with_input(&args, &input)?,
        None => writer.run(&args)?,
    };
    let tip = stash_tip(runner)?;
    let id = if tip == before { None } else { tip };
    if !out.success() {
        let note = match id {
            Some(_) => {
                "The changes were saved as a stash entry, but could not be removed from the \
                 work tree."
            }
            None => "",
        };
        return Err(failed("stash push", &out, note));
    }
    Ok(SavedStash {
        id,
        output: printed(&out),
    })
}

/// Fails unless `stash.selector` still names `stash.id`.
fn check_current(runner: &GitRunner, stash: &Stash) -> Result<String> {
    let selector = format!("stash@{{{}}}", stash.index);
    let out = runner.run(["rev-parse", "--verify", "--quiet", &selector])?;
    if out.stdout_lossy().trim() == stash.id.to_hex() {
        Ok(selector)
    } else {
        Err(invalid(format!(
            "the stash list changed: {selector} is no longer the selected stash; reload it"
        )))
    }
}

/// The paths with unresolved conflicts.
fn unmerged(runner: &GitRunner) -> Result<Vec<PathBuf>> {
    let out = runner.run_ok(["ls-files", "-z", "--unmerged"])?;
    let mut paths: Vec<PathBuf> = out
        .stdout
        .split(|&b| b == 0)
        .filter_map(|entry| {
            let tab = entry.iter().position(|&b| b == b'\t')?;
            Some(path::from_bytes(&entry[tab + 1..]))
        })
        .collect();
    paths.dedup();
    Ok(paths)
}

/// Applies a stash and keeps it. Conflicts are a success with
/// [`AppliedStash::conflicts`]. git refuses (an error) if uncommitted changes are in the way.
pub fn apply_stash(runner: &GitRunner, stash: &Stash) -> Result<AppliedStash> {
    check_current(runner, stash)?;
    let before = unmerged(runner)?;
    // By id: the list may change while git runs.
    let id = stash.id.to_hex();
    let out = writer(runner).run(["stash", "apply", &id])?;
    let mut conflicts = Vec::new();
    if !out.success() {
        if before.is_empty() {
            conflicts = unmerged(runner)?;
        }
        if conflicts.is_empty() {
            return Err(failed(
                "stash apply",
                &out,
                "The stash entry was kept. Check the work tree: part of it may have been applied.",
            ));
        }
    }
    Ok(AppliedStash {
        conflicts,
        dropped: false,
        output: printed(&out),
    })
}

/// Applies a stash and, if that went without conflicts, drops it, like `git stash pop`.
///
/// If the list changed while git applied, the changes are applied but the entry stays:
/// [`AppliedStash::dropped`] is `false` and [`AppliedStash::output`] says why.
pub fn pop_stash(runner: &GitRunner, stash: &Stash) -> Result<AppliedStash> {
    let mut applied = apply_stash(runner, stash)?;
    if !applied.has_conflicts() {
        match drop_stash(runner, stash) {
            Ok(()) => applied.dropped = true,
            Err(e) => {
                applied
                    .output
                    .push_str(&format!("\nThe stash was applied but not dropped: {e}"));
            }
        }
    }
    Ok(applied)
}

/// Removes a stash from the list. This cannot be undone from the application.
pub fn drop_stash(runner: &GitRunner, stash: &Stash) -> Result<()> {
    let selector = check_current(runner, stash)?;
    writer(runner).run_ok(["stash", "drop", "--quiet", &selector])?;
    Ok(())
}

/// Removes **all** stashes. This cannot be undone from the application.
pub fn clear_stashes(runner: &GitRunner) -> Result<()> {
    writer(runner).run_ok(["stash", "clear"])?;
    Ok(())
}

/// The files of the stash commit `id`: the tracked changes against the commit it was made on,
/// then the untracked files (the third parent). Cached.
pub fn stash_files(
    runner: &GitRunner,
    cache: &CommandCache,
    id: ObjectId,
) -> Result<Vec<StashFile>> {
    let hex = id.to_hex();
    let out = runner.run_cached(
        cache,
        ["rev-list", "--parents", "--max-count=1", &hex, "--"],
    )?;
    let line = out.stdout.split(|&b| b == b'\n').next().unwrap_or(&[]);
    let parents: Vec<&[u8]> = line.split(|&b| b == b' ').skip(1).collect();
    if !(2..=3).contains(&parents.len()) {
        return Err(invalid(format!("{hex} is not a stash")));
    }
    let tracked = DiffSpec::new(id);
    let mut files: Vec<StashFile> = changed_files(runner, cache, &tracked)?
        .into_iter()
        .map(|file| StashFile {
            file,
            spec: tracked,
            untracked: false,
        })
        .collect();
    if let Some(third) = parents.get(2) {
        let third = ObjectId::from_hex(third)
            .ok_or_else(|| GitError::Parse("unexpected rev-list output".into()))?;
        let spec = DiffSpec::new(third);
        files.extend(
            changed_files(runner, cache, &spec)?
                .into_iter()
                .map(|file| StashFile {
                    file,
                    spec,
                    untracked: true,
                }),
        );
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    // `CommandsTests.StashSaveCmd`, as `stash push` with the paths on stdin.
    #[test]
    fn save_arguments() {
        let line = |options: SaveStash| save_args(&options).join(" ");
        assert_eq!(line(SaveStash::default()), "stash push");
        assert_eq!(
            line(SaveStash {
                message: " hi there ".into(),
                include_untracked: true,
                keep_index: true,
                ..SaveStash::default()
            }),
            "stash push --include-untracked --keep-index --message=hi there"
        );
        assert_eq!(
            line(SaveStash {
                staged: true,
                ..SaveStash::default()
            }),
            "stash push --staged"
        );
        assert_eq!(
            line(SaveStash {
                paths: Some(vec!["a".into()]),
                ..SaveStash::default()
            }),
            "stash push --pathspec-from-file=- --pathspec-file-nul"
        );
    }

    #[test]
    fn subjects() {
        let split = |s| {
            let (branch, message) = split_subject(s);
            (branch.unwrap_or_default(), message)
        };
        assert_eq!(
            split("On feature/x: a: b"),
            ("feature/x".into(), "a: b".into())
        );
        assert_eq!(
            split("WIP on main: 1234567 subject"),
            ("main".into(), "1234567 subject".into())
        );
        assert_eq!(
            split("WIP on (no branch): 1234567 s"),
            (String::new(), "1234567 s".into())
        );
        assert_eq!(split("autostash"), (String::new(), "autostash".into()));
    }
}
