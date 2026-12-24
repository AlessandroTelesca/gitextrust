//! "Reset all changes" and "Reset unstaged changes", with a preview of what they destroy.
//!
//! Port of `FormResetChanges`, `GitUICommands.StartResetChangesDialog` and
//! `GitModule.ResetAllChanges`: all changes are `git reset --hard`, the unstaged ones
//! `git checkout`; "also delete new files" is `git clean -d`.
//!
//! [`preview_reset_changes`] lists every path that would lose work. [`reset_changes`] is given
//! that list and refuses if more would be lost by now, or if one of those files was written
//! since (its `stat` or its entry in the index is another one).
//!
//! # What differs from GE
//!
//! * New files are deleted as the preview listed them. GE runs `git clean` after the reset,
//!   which also deletes files that a restored (older) `.gitignore` no longer ignores.
//! * Unstaged: `git checkout -- .` also empties files added with `--intent-to-add` and
//!   overwrites `assume-unchanged` ones; here the former count as new files and the latter stay.
//!   Unmerged files are left alone instead of refusing everything.
//! * Submodules are not entered (`--no-recurse-submodules`), whatever `submodule.recurse` says.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::clean::{CleanOptions, CleanPlan, FileStamp, clean, clean_preview};
use crate::diff::ChangeStatus;
use crate::error::Result;
use crate::object_id::ObjectId;
use crate::path;
use crate::reset::overlooked;
use crate::runner::{GitRunner, os_bytes};
use crate::sequencer::{Operation, head_id, operation_state};
use crate::status::{StatusEntry, StatusOptions, status};

/// What to discard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetScope {
    /// Staged and unstaged changes (`git reset --hard`).
    All,
    /// The work tree's changes against the index; what is staged stays.
    Unstaged,
}

/// What a reset would destroy. All paths are relative to the work tree root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetChangesPreview {
    /// The scope asked for.
    pub scope: ResetScope,
    /// HEAD; `None` on an unborn branch.
    pub head: Option<ObjectId>,
    /// The operation in progress. [`ResetScope::All`] aborts a merge without asking; the others
    /// stay in progress. Warn.
    pub operation: Option<Operation>,
    /// Tracked files whose changes are lost.
    pub changed: Vec<PathBuf>,
    /// New files git knows of: with [`ResetScope::All`] they are deleted from disk in any case;
    /// with [`ResetScope::Unstaged`] (added with `--intent-to-add`) only with
    /// `delete_untracked`.
    pub added: Vec<PathBuf>,
    /// Untracked or ignored files (a trailing `/`: a repository) standing where a tracked file
    /// is restored: lost in any case.
    pub overwritten: Vec<PathBuf>,
    /// Unmerged files that [`ResetScope::Unstaged`] leaves as they are.
    pub conflicted: Vec<PathBuf>,
    /// The untracked files and directories, deleted only with `delete_untracked`.
    pub untracked: CleanPlan,
    /// What each of those paths held when it was listed.
    seen: BTreeMap<PathBuf, Held>,
}

/// The content of a path: in the work tree, and in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    file: Option<FileStamp>,
    /// `<mode> <object> <stage>` of each of its index entries.
    index: Vec<u8>,
}

impl ResetChangesPreview {
    /// GE's `hasExistingFiles`: something is lost whether new files are deleted or not.
    pub fn has_changes(&self) -> bool {
        !self.changed.is_empty()
            || !self.overwritten.is_empty()
            || (self.scope == ResetScope::All && !self.added.is_empty())
    }

    /// GE's `hasNewFiles`: the choice to delete new files means something.
    pub fn has_new_files(&self) -> bool {
        !self.untracked.is_empty() || (self.scope == ResetScope::Unstaged && !self.added.is_empty())
    }

    /// Every path that loses work, sorted: what to show in the confirmation.
    pub fn lost(&self, delete_untracked: bool) -> Vec<&Path> {
        let mut lost: BTreeSet<&Path> = self.changed.iter().map(PathBuf::as_path).collect();
        lost.extend(self.overwritten.iter().map(PathBuf::as_path));
        if self.scope == ResetScope::All || delete_untracked {
            lost.extend(self.added.iter().map(PathBuf::as_path));
        }
        if delete_untracked {
            let files = self.untracked.items().iter().filter(|i| !i.directory);
            lost.extend(files.map(|i| i.path.as_path()));
        }
        lost.into_iter().collect()
    }
}

/// A reset that was carried out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResetChangesReport {
    /// New files deleted, untracked ones included.
    pub deleted: Vec<PathBuf>,
    /// Untracked files or directories that could not be deleted, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// [`reset_changes`] did nothing: since the preview, HEAD moved or more would be lost. Show the
/// new preview and ask again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetOutdated(pub Box<ResetChangesPreview>);

/// The paths the index holds, each with its entries (`<mode> <object> <stage>`).
fn index_entries(runner: &GitRunner) -> Result<HashMap<PathBuf, Vec<u8>>> {
    let out = runner.run_ok(["ls-files", "-z", "--stage"])?;
    let mut entries: HashMap<PathBuf, Vec<u8>> = HashMap::new();
    for line in out.stdout.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        let Some(tab) = line.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let entry = entries
            .entry(path::from_bytes(&line[tab + 1..]))
            .or_default();
        entry.extend_from_slice(&line[..tab]);
        entry.push(b'\n');
    }
    Ok(entries)
}

/// The untracked files git removes when it writes the file `wanted`.
fn in_the_way(
    runner: &GitRunner,
    wanted: &Path,
    tracked: &HashMap<PathBuf, Vec<u8>>,
    found: &mut BTreeSet<PathBuf>,
) -> Result<()> {
    let root = runner.cwd();
    let mut parts: Vec<&Path> = wanted.ancestors().collect();
    parts.reverse();
    for part in parts.into_iter().filter(|p| !p.as_os_str().is_empty()) {
        let Ok(metadata) = root.join(part).symlink_metadata() else {
            break;
        };
        if metadata.is_dir() {
            if part == wanted {
                let args: [&OsStr; 6] = [
                    "--literal-pathspecs".as_ref(),
                    "ls-files".as_ref(),
                    "-z".as_ref(),
                    "--others".as_ref(),
                    "--".as_ref(),
                    part.as_os_str(),
                ];
                let out = runner.run_ok(args)?;
                let names = out.stdout.split(|&b| b == 0).filter(|p| !p.is_empty());
                found.extend(names.map(path::from_bytes));
            }
        } else {
            // A file where a directory has to be, or an untracked file in the file's place.
            if !tracked.contains_key(part) {
                found.insert(part.to_owned());
            }
            break;
        }
    }
    Ok(())
}

fn renamed(status: Option<ChangeStatus>) -> bool {
    matches!(status, Some(ChangeStatus::Renamed { .. }))
}

fn new_file(status: Option<ChangeStatus>) -> bool {
    matches!(
        status,
        Some(ChangeStatus::Added | ChangeStatus::Renamed { .. } | ChangeStatus::Copied { .. })
    )
}

#[derive(Default)]
struct Lists {
    changed: BTreeSet<PathBuf>,
    added: BTreeSet<PathBuf>,
    conflicted: BTreeSet<PathBuf>,
    /// Tracked files the reset writes although something else may be there.
    written: BTreeSet<PathBuf>,
}

impl Lists {
    /// What `reset --hard` does to an entry.
    fn all(&mut self, entry: StatusEntry, root: &Path) {
        let path = entry.path;
        if entry.conflict.is_some() {
            self.written.insert(path.clone());
            self.changed.insert(path);
        } else if entry.submodule.is_some()
            && entry.staged.is_none()
            && !root
                .join(&path)
                .symlink_metadata()
                .is_ok_and(|m| !m.is_dir())
        {
            // The submodule's work tree is not touched; a file in its place is replaced.
        } else if new_file(entry.staged) || new_file(entry.unstaged) {
            if let Some(source) = entry
                .orig_path
                .filter(|_| renamed(entry.staged) || renamed(entry.unstaged))
            {
                self.written.insert(source.clone());
                self.changed.insert(source);
            }
            self.added.insert(path);
        } else {
            self.written.insert(path.clone());
            self.changed.insert(path);
        }
    }

    /// What `checkout` of the index does to an entry.
    fn unstaged(&mut self, entry: StatusEntry) {
        let path = entry.path;
        if entry.conflict.is_some() {
            self.conflicted.insert(path);
        } else if entry.unstaged.is_none() || entry.submodule.is_some() {
            // Nothing to restore.
        } else if new_file(entry.unstaged) {
            if let Some(source) = entry.orig_path.filter(|_| renamed(entry.unstaged)) {
                self.written.insert(source.clone());
                self.changed.insert(source);
            }
            self.added.insert(path);
        } else {
            self.written.insert(path.clone());
            self.changed.insert(path);
        }
    }
}

/// What [`reset_changes`] would destroy. Changes nothing. `runner` must be rooted at the work
/// tree.
pub fn preview_reset_changes(runner: &GitRunner, scope: ResetScope) -> Result<ResetChangesPreview> {
    let head = head_id(runner)?;
    let options = StatusOptions {
        untracked: false,
        ignored: false,
    };
    let mut lists = Lists::default();
    for entry in status(runner, &options)?.entries {
        match scope {
            ResetScope::All => lists.all(entry, runner.cwd()),
            ResetScope::Unstaged => lists.unstaged(entry),
        }
    }
    if scope == ResetScope::All {
        for path in overlooked(runner, head)? {
            lists.written.insert(path.clone());
            lists.changed.insert(path);
        }
        if let Some(head) = head {
            // In HEAD but not in the index: written again, over whatever is there now.
            let out = runner.run_ok([
                "diff-index",
                "--cached",
                "--name-only",
                "--no-renames",
                "--diff-filter=D",
                "-z",
                &head.to_hex(),
                "--",
            ])?;
            let names = out.stdout.split(|&b| b == 0).filter(|p| !p.is_empty());
            lists.written.extend(names.map(path::from_bytes));
        }
    }
    let tracked = index_entries(runner)?;
    let mut overwritten = BTreeSet::new();
    for wanted in &lists.written {
        in_the_way(runner, wanted, &tracked, &mut overwritten)?;
    }
    let cleaned = CleanOptions {
        directories: true,
        ..CleanOptions::default()
    };
    let mut untracked = clean_preview(runner, &cleaned)?;
    untracked.retain(|item| !overwritten.contains(&item.path));
    let mut preview = ResetChangesPreview {
        scope,
        head,
        operation: operation_state(runner)?.map(|s| s.operation),
        changed: lists.changed.into_iter().collect(),
        added: lists.added.into_iter().collect(),
        overwritten: overwritten.into_iter().collect(),
        conflicted: lists.conflicted.into_iter().collect(),
        untracked,
        seen: BTreeMap::new(),
    };
    let root = runner.cwd();
    preview.seen = preview
        .lost(true)
        .into_iter()
        .map(|path| {
            let held = Held {
                file: FileStamp::of(&root.join(path)),
                index: tracked.get(path).cloned().unwrap_or_default(),
            };
            (path.to_owned(), held)
        })
        .collect();
    Ok(preview)
}

/// Whether everything `now` destroys in any case was in `shown`.
fn covered(shown: &ResetChangesPreview, now: &ResetChangesPreview) -> bool {
    let within = |now: &[PathBuf], shown: &[PathBuf]| {
        let shown: HashSet<&PathBuf> = shown.iter().collect();
        now.iter().all(|p| shown.contains(p))
    };
    now.head == shown.head
        && now.operation == shown.operation
        && within(&now.changed, &shown.changed)
        && within(&now.added, &shown.added)
        && within(&now.overwritten, &shown.overwritten)
}

/// Whether what `shown` said is lost still holds what it held then. A file written since would
/// be discarded with content that was never shown.
fn unchanged(
    runner: &GitRunner,
    shown: &ResetChangesPreview,
    delete_untracked: bool,
) -> Result<bool> {
    let index = index_entries(runner)?;
    Ok(shown.lost(delete_untracked).into_iter().all(|path| {
        let now = Held {
            file: FileStamp::of(&runner.cwd().join(path)),
            index: index.get(path).cloned().unwrap_or_default(),
        };
        shown.seen.get(path) == Some(&now)
    }))
}

fn nul_list(paths: &[PathBuf]) -> Vec<u8> {
    let mut list = Vec::new();
    for path in paths {
        list.extend_from_slice(os_bytes(path.as_os_str()));
        list.push(0);
    }
    list
}

/// Runs a writing command that reads `paths` from stdin; nothing without paths, which for git
/// would mean everything.
fn with_paths(runner: &GitRunner, args: &[&str], paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut all: Vec<OsString> = vec!["--literal-pathspecs".into()];
    all.extend(args.iter().map(OsString::from));
    all.extend(["--pathspec-from-file=-", "--pathspec-file-nul"].map(OsString::from));
    runner.run_ok_with_input(all, &nul_list(paths))?;
    Ok(())
}

/// Discards the changes `preview` showed. **This cannot be undone**: ask before, with
/// [`ResetChangesPreview::lost`]. With `delete_untracked` (GE's "Also delete new files and
/// directories") the untracked files of the preview are deleted too; files created since stay.
///
/// Does nothing and returns [`ResetOutdated`] if more than shown would be lost, or one of the
/// files shown was written since.
pub fn reset_changes(
    runner: &GitRunner,
    preview: &ResetChangesPreview,
    delete_untracked: bool,
) -> Result<std::result::Result<ResetChangesReport, ResetOutdated>> {
    let now = preview_reset_changes(runner, preview.scope)?;
    if !covered(preview, &now) || !unchanged(runner, preview, delete_untracked)? {
        return Ok(Err(ResetOutdated(Box::new(now))));
    }
    let writer = runner.clone().with_read_only(false).with_user_locale();
    let mut report = ResetChangesReport::default();
    match preview.scope {
        ResetScope::All => {
            // On an unborn branch without a commit to name.
            let mut args = vec!["reset", "--hard", "--quiet", "--no-recurse-submodules"];
            let head = now.head.map(|h| h.to_hex());
            args.extend(head.as_deref());
            args.push("--");
            writer.run_ok(args)?;
        }
        ResetScope::Unstaged => {
            if delete_untracked {
                // New files git knows of; what took their place since is left alone.
                for path in &now.added {
                    let full = writer.cwd().join(path);
                    match full.symlink_metadata() {
                        Ok(m) if !m.is_dir() => std::fs::remove_file(full)?,
                        _ => continue,
                    }
                    report.deleted.push(path.clone());
                }
                with_paths(
                    &writer,
                    &["rm", "--cached", "--quiet", "--force"],
                    &report.deleted,
                )?;
            }
            with_paths(
                &writer,
                &["checkout", "--quiet", "--no-recurse-submodules"],
                &now.changed,
            )?;
        }
    }
    if preview.scope == ResetScope::All {
        report.deleted.extend(
            now.added
                .iter()
                .filter(|p| writer.cwd().join(p).symlink_metadata().is_err())
                .cloned(),
        );
    }
    if delete_untracked {
        if preview.untracked.is_empty() {
            return Ok(Ok(report));
        }
        let cleaned = clean(&writer, &preview.untracked)?;
        report.deleted.extend(cleaned.removed);
        report.failed = cleaned.failed;
    }
    Ok(Ok(report))
}
