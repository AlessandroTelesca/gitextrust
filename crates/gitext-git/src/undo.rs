//! Undo the last commit: `git reset --soft HEAD~1`, its changes stay staged.
//!
//! Port of "Undo last commit" of the Commands menu (`FormBrowse`). [`check_undo_last_commit`]
//! says what would be undone, for the confirmation (GE asks by default,
//! `DontConfirmUndoLastCommit`).
//!
//! GE leaves whatever git refuses to git's message. Here the cases are told apart
//! ([`UndoRefusal`]), and nothing is undone while an operation is in progress: the commit at
//! HEAD may then be one the operation made.

use crate::error::Result;
use crate::object_id::ObjectId;
use crate::runner::GitRunner;
use crate::sequencer::{Operation, head_id, operation_state};

/// The commit [`undo_last_commit`] takes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoableCommit {
    /// HEAD now; the reflog keeps it.
    pub commit: ObjectId,
    /// Where HEAD goes: the first parent.
    pub parent: ObjectId,
    /// Subject of the commit.
    pub subject: String,
    /// It is a merge. What the merged branches brought stays staged, but no longer as a merge:
    /// committing again makes an ordinary commit. Say so before.
    pub merge: bool,
    /// The branch that moves; `None` for a detached HEAD.
    pub branch: Option<String>,
}

/// Why the last commit cannot be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoRefusal {
    /// The branch has no commit.
    NoCommit,
    /// The first commit of the branch: there is nothing to go back to.
    FirstCommit,
    /// The parent is not in this shallow clone.
    ParentMissing,
    /// A merge, rebase, cherry-pick, revert or `am` is in progress.
    InProgress(Operation),
    /// Files are unmerged.
    Conflicts,
    /// HEAD is not the commit that was to be undone any more: ask again.
    HeadMoved,
}

/// A commit to undo, or why there is none.
pub type Undo = std::result::Result<UndoableCommit, UndoRefusal>;

/// What [`undo_last_commit`] would do.
pub fn check_undo_last_commit(runner: &GitRunner) -> Result<Undo> {
    if let Some(state) = operation_state(runner)? {
        return Ok(Err(UndoRefusal::InProgress(state.operation)));
    }
    let Some(commit) = head_id(runner)? else {
        return Ok(Err(UndoRefusal::NoCommit));
    };
    if !runner.run_ok(["ls-files", "-u", "-z"])?.stdout.is_empty() {
        return Ok(Err(UndoRefusal::Conflicts));
    }
    let raw = runner.run_ok(["cat-file", "commit", &commit.to_hex()])?;
    let has_parent = raw
        .stdout
        .split(|&b| b == b'\n')
        .take_while(|line| !line.is_empty())
        .any(|line| line.starts_with(b"parent "));
    let out = runner.run_ok([
        "-c",
        "log.showSignature=false",
        "log",
        "-1",
        "--encoding=UTF-8",
        "--format=%P%x00%s",
        &commit.to_hex(),
        "--",
    ])?;
    let text = out.stdout_lossy();
    let (parents, subject) = text.split_once('\0').unwrap_or((&text, ""));
    let mut parents = parents.split_whitespace();
    let Some(parent) = parents.next().and_then(|p| p.parse().ok()) else {
        return Ok(Err(if has_parent {
            UndoRefusal::ParentMissing
        } else {
            UndoRefusal::FirstCommit
        }));
    };
    let branch = runner.run(["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    Ok(Ok(UndoableCommit {
        commit,
        parent,
        subject: subject.trim_end_matches('\n').to_owned(),
        merge: parents.next().is_some(),
        branch: branch
            .success()
            .then(|| branch.stdout_lossy().trim().to_owned()),
    }))
}

/// `git reset --soft` to the parent of `commit`, which must still be HEAD (from
/// [`check_undo_last_commit`]). Index and work tree are not touched.
pub fn undo_last_commit(runner: &GitRunner, commit: ObjectId) -> Result<Undo> {
    let checked = check_undo_last_commit(runner)?;
    let Ok(undo) = checked else {
        return Ok(checked);
    };
    if undo.commit != commit {
        return Ok(Err(UndoRefusal::HeadMoved));
    }
    let parent = undo.parent.to_hex();
    runner
        .clone()
        .with_read_only(false)
        .with_user_locale()
        .run_ok(["reset", "--soft", "--quiet", &parent, "--"])?;
    Ok(Ok(undo))
}
