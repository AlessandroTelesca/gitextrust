//! Merging a branch into the current one.
//!
//! Port of `Commands.MergeBranch` and `FormMergeBranch`. Continue and abort are in
//! [`sequencer`](crate::continue_operation).

use std::ffi::OsString;

use crate::error::Result;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{Before, OperationResult, commit_id, invalid, no_editor, run_shown};

/// Options of [`merge`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOptions {
    /// The branch, tag or commit to merge; git names it in the message as written here.
    pub branch: String,
    /// `--ff` (the default), or else `--no-ff`: always make a merge commit. Always passed, so
    /// that `merge.ff` does not overrule the dialog.
    pub fast_forward: bool,
    /// `--squash`: stage the changes of the branch without committing and without recording a
    /// merge. git refuses it without [`fast_forward`](Self::fast_forward).
    pub squash: bool,
    /// `--no-commit`: stop before committing.
    pub no_commit: bool,
    /// `--strategy`: `ort`, `recursive`, `resolve`, `octopus`, `ours`, `subtree`.
    pub strategy: Option<String>,
    /// `--allow-unrelated-histories`.
    pub allow_unrelated_histories: bool,
    /// `--autostash` (git 2.27); `false` leaves it to `merge.autoStash`.
    pub autostash: bool,
    /// The message of the merge commit instead of git's; lines starting with `#` are kept. It
    /// is also what [`prepared_message`](crate::prepared_message) returns after a stop. git
    /// ignores it for a squash (give it to the commit dialog) and a fast-forward.
    pub message: Option<String>,
    /// `--log=<n>`: add the subjects of up to `n` merged commits to the message.
    pub log: Option<u32>,
}

impl Default for MergeOptions {
    fn default() -> Self {
        MergeOptions {
            branch: String::new(),
            fast_forward: true,
            squash: false,
            no_commit: false,
            strategy: None,
            allow_unrelated_histories: false,
            autostash: false,
            message: None,
            log: None,
        }
    }
}

/// `Commands.MergeBranch`; `message` is the file with the message.
fn merge_args(options: &MergeOptions, message: Option<&OsString>) -> Result<Vec<OsString>> {
    let mut args: Vec<OsString> = vec!["merge".into(), "--progress".into()];
    args.push(if options.fast_forward {
        "--ff".into()
    } else {
        "--no-ff".into()
    });
    if let Some(strategy) = options.strategy.as_deref().filter(|s| !s.is_empty()) {
        if !strategy
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(invalid(format!("'{strategy}' is not a merge strategy")));
        }
        args.push(format!("--strategy={strategy}").into());
    }
    let flags = [
        (options.squash, "--squash"),
        (options.no_commit, "--no-commit"),
        (
            options.allow_unrelated_histories,
            "--allow-unrelated-histories",
        ),
        (options.autostash, "--autostash"),
    ];
    args.extend(flags.iter().filter(|f| f.0).map(|f| f.1.into()));
    if let Some(message) = message {
        args.push("-F".into());
        args.push(message.clone());
    }
    if let Some(log) = options.log.filter(|&n| n > 0) {
        args.push(format!("--log={log}").into());
    }
    args.push("--no-edit".into());
    args.push(options.branch.clone().into());
    Ok(args)
}

/// Merges [`MergeOptions::branch`] into HEAD, blocking like [`pull`](crate::pull), see
/// [`OperationResult`](crate::OperationResult) for the result.
pub fn merge(
    runner: &GitRunner,
    options: &MergeOptions,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    commit_id(runner, &options.branch)?;
    let message = options.message.as_deref().filter(|m| !m.trim().is_empty());
    let file = match message {
        Some(_) => git_paths(runner, &["GITEXTRUST_MERGE_MSG"])?.pop(),
        None => None,
    };
    let path = file.as_ref().map(|f| f.clone().into_os_string());
    let args = merge_args(options, path.as_ref())?;
    let before = Before::start(runner)?;
    if let (Some(file), Some(message)) = (&file, message) {
        std::fs::write(file, format!("{}\n", message.trim_end()))?;
    }
    let result = run_shown(&no_editor(runner), &args, context, &mut on_event);
    if let Some(file) = &file {
        let _ = std::fs::remove_file(file);
    }
    before.finish(runner, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `CommandsTests.MergeBranchCmd`; `--progress` is added for the process dialog.
    #[test]
    fn ge_merge_cmd() {
        let line = |options: MergeOptions, message: Option<&str>| {
            let message = message.map(OsString::from);
            let args = merge_args(&options, message.as_ref()).unwrap();
            args.join(std::ffi::OsStr::new(" "))
        };
        let branch = |fast_forward, squash, no_commit| MergeOptions {
            branch: "branch".into(),
            fast_forward,
            squash,
            no_commit,
            ..MergeOptions::default()
        };
        assert_eq!(
            line(branch(true, false, false), None),
            "merge --progress --ff --no-edit branch"
        );
        assert_eq!(
            line(branch(false, true, true), None),
            "merge --progress --no-ff --squash --no-commit --no-edit branch"
        );
        let all = MergeOptions {
            strategy: Some("ours".into()),
            allow_unrelated_histories: true,
            log: Some(20),
            ..branch(true, false, false)
        };
        assert_eq!(
            line(all, Some("/m")),
            "merge --progress --ff --strategy=ours --allow-unrelated-histories -F /m --log=20 \
             --no-edit branch"
        );
    }
}
