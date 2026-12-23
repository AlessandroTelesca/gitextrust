//! Reverting commits.
//!
//! Port of `Commands.Revert` and `FormRevertCommit`. Continue, skip and abort are in
//! [`sequencer`](crate::continue_operation).

use std::path::PathBuf;

use crate::cherry_pick::{CherryPickOptions, pick};
use crate::error::Result;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{Operation, OperationResult, Outcome};

/// Options of [`revert`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertOptions {
    /// The commits, reverted in this order (newest first for a series).
    pub commits: Vec<String>,
    /// Commit each revert (the default); else `--no-commit`: the changes are only staged.
    ///
    /// git calls a `--no-commit` revert unfinished until the result is committed: the outcome is
    /// [`Outcome::Stopped`](crate::Outcome::Stopped), the commit (or
    /// [`continue_operation`](crate::continue_operation)) ends it, and it can be aborted until
    /// then. Aborting a second one would also undo the first, which
    /// [`OperationState::staged_before`](crate::OperationState::staged_before) says.
    ///
    /// As GE, a revert with `--no-commit` keeps a message that was already prepared (by an earlier
    /// revert or merge) in front of its own.
    pub commit: bool,
    /// `-m <n>`: for merge commits, the parent (counted from 1) to go back to.
    pub mainline: Option<u32>,
}

impl Default for RevertOptions {
    fn default() -> Self {
        RevertOptions {
            commits: Vec::new(),
            commit: true,
            mainline: None,
        }
    }
}

/// The message waiting for the next commit: `MERGE_MSG`, else `COMMITMESSAGE`.
fn waiting_message(files: &[PathBuf]) -> Option<String> {
    let text = files.iter().find_map(|f| std::fs::read(f).ok())?;
    let text = String::from_utf8_lossy(&text).trim_end().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Commits the opposite of [`RevertOptions::commits`], blocking like [`pull`](crate::pull), see
/// [`OperationResult`](crate::OperationResult) for the result. git's message is used.
///
/// A revert that changes nothing fails.
pub fn revert(
    runner: &GitRunner,
    options: &RevertOptions,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    let files = git_paths(runner, &["MERGE_MSG", "COMMITMESSAGE"])?;
    let earlier = if options.commit {
        None
    } else {
        waiting_message(&files)
    };
    let picks = CherryPickOptions {
        commits: options.commits.clone(),
        commit: options.commit,
        add_reference: false,
        mainline: options.mainline,
    };
    let result = pick(runner, Operation::Revert, &picks, context, &mut on_event)?;
    if let Some(earlier) = earlier
        && result.outcome != Outcome::Failed
        && let Some(merge_message) = files.first()
        && let Some(new) = waiting_message(std::slice::from_ref(merge_message))
        && new != earlier
    {
        std::fs::write(merge_message, format!("{earlier}\n\n{new}\n"))?;
    }
    Ok(result)
}
