//! Cherry-picking commits.
//!
//! Port of `Commands.CherryPick` and `FormCherryPick`. Continue, skip and abort are in
//! [`sequencer`](crate::continue_operation).

use crate::error::Result;
use crate::object_id::ObjectId;
use crate::progress::ProgressEvent;
use crate::remote::RemoteContext;
use crate::runner::GitRunner;
use crate::sequencer::{
    Before, Operation, OperationResult, commit_id, invalid, no_editor, run_shown,
};

/// Options of [`cherry_pick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CherryPickOptions {
    /// The commits, applied in this order (oldest first for a series).
    pub commits: Vec<String>,
    /// Commit each one (the default); else `--no-commit`: the changes are only staged.
    pub commit: bool,
    /// `-x`: add "(cherry picked from commit ...)" to the message.
    pub add_reference: bool,
    /// `-m <n>`: for merge commits, the parent (counted from 1) the changes are relative to.
    pub mainline: Option<u32>,
}

impl Default for CherryPickOptions {
    fn default() -> Self {
        CherryPickOptions {
            commits: Vec::new(),
            commit: true,
            add_reference: false,
            mainline: None,
        }
    }
}

/// The arguments of `cherry-pick` or `revert` for resolved commits.
pub(crate) fn sequence_args(
    runner: &GitRunner,
    operation: Operation,
    commits: &[ObjectId],
    commit: bool,
    add_reference: bool,
    mainline: Option<u32>,
) -> Result<Vec<String>> {
    let mut args = vec![operation.name().to_owned()];
    if operation == Operation::Revert {
        args.push("--no-edit".into());
    }
    if !commit {
        args.push("--no-commit".into());
    }
    if add_reference {
        args.push("-x".into());
    }
    if let Some(parent) = mainline {
        args.extend(["-m".into(), parent.to_string()]);
    }
    // git keeps no record of a single `--no-commit` pick: a conflict could be neither told
    // apart nor aborted. As a range (`<id>^!`, the same commit) it gets one.
    if let (false, [only]) = (commit, commits) {
        let parent = format!("{only}^");
        if runner
            .run(["rev-parse", "--verify", "--quiet", &parent])?
            .success()
        {
            args.push(format!("{only}^!"));
            return Ok(args);
        }
    }
    args.extend(
        commits
            .iter()
            .map(ObjectId::to_hex)
            .map(|id| id.to_string()),
    );
    Ok(args)
}

/// Resolves the commits and runs the command (also used by [`revert`](crate::revert)).
pub(crate) fn pick(
    runner: &GitRunner,
    operation: Operation,
    options: &CherryPickOptions,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<OperationResult> {
    if options.commits.is_empty() {
        return Err(invalid("no commit given"));
    }
    if options.mainline == Some(0) {
        return Err(invalid("parents are counted from 1"));
    }
    let ids = options
        .commits
        .iter()
        .map(|c| commit_id(runner, c))
        .collect::<Result<Vec<_>>>()?;
    let args = sequence_args(
        runner,
        operation,
        &ids,
        options.commit,
        options.add_reference,
        options.mainline,
    )?;
    let before = Before::pick(runner)?;
    let result = run_shown(&no_editor(runner), &args, context, on_event);
    before.finish(runner, result)
}

/// Applies the changes of [`CherryPickOptions::commits`] to HEAD, blocking like
/// [`pull`](crate::pull), see [`OperationResult`](crate::OperationResult) for the result.
///
/// Changes staged before are remembered, see
/// [`OperationState::staged_before`](crate::OperationState::staged_before).
///
/// A commit that is empty, or whose changes are already there, stops with
/// [`Outcome::Empty`](crate::Outcome::Empty) (not with `--no-commit`).
pub fn cherry_pick(
    runner: &GitRunner,
    options: &CherryPickOptions,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    pick(
        runner,
        Operation::CherryPick,
        options,
        context,
        &mut on_event,
    )
}
