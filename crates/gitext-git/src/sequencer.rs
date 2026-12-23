//! The operation in progress (merge, rebase, cherry-pick, revert): what it is, where it stopped,
//! and how to continue, skip or abort it. How operations are run: [`OperationResult`].
//!
//! Port of `Commands.ContinueMerge/AbortMerge/ContinueRebase/SkipRebase/AbortRebase`,
//! `GitModule.InTheMiddleOf*`, `MergeConflictHandler` and the buttons of `FormRebase`.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::branch::resolve_commit;
use crate::conflicts::list_conflicts;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::progress::ProgressEvent;
use crate::rebase::{self, MESSAGE_DIR};
use crate::remote::{self, RemoteContext, RemoteResult, Secrets, git_paths};
use crate::runner::GitRunner;

/// An operation git can be in the middle of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// `MERGE_HEAD` exists.
    Merge,
    /// `rebase-merge` or `rebase-apply` exists.
    Rebase,
    /// `CHERRY_PICK_HEAD` or a cherry-pick sequence exists.
    CherryPick,
    /// `REVERT_HEAD` or a revert sequence exists.
    Revert,
    /// `git am` is applying patches. **Detected only**: continuing, skipping and aborting it are
    /// not ported.
    Am,
}

impl Operation {
    /// git's name of the command: `merge`, `cherry-pick`, ...
    pub fn name(self) -> &'static str {
        match self {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
            Operation::Am => "am",
        }
    }
}

/// How far a rebase (or `am`) got.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RebaseProgress {
    /// Steps done, the current one included. The `exec` lines this crate adds to set messages
    /// are not counted.
    pub done: usize,
    /// All steps.
    pub total: usize,
    /// The branch being rebased (`topic`); `None` for a detached HEAD.
    pub head_name: Option<String>,
    /// The new base.
    pub onto: Option<ObjectId>,
}

/// The operation in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationState {
    /// Which one. A rebase wins over the merge or cherry-pick it may be in the middle of.
    pub operation: Operation,
    /// The commit being applied; for a merge the (first) merged commit. `None` between two
    /// steps (rebase `break`), or once the user committed it by hand.
    pub current: Option<ObjectId>,
    /// Subject of [`current`](Self::current).
    pub subject: Option<String>,
    /// Set for [`Operation::Rebase`] and [`Operation::Am`].
    pub rebase: Option<RebaseProgress>,
    /// The merged commits of [`Operation::Merge`].
    pub merge_heads: Vec<ObjectId>,
    /// Cherry-pick and revert: commits still to come after the current one.
    pub remaining: usize,
    /// Cherry-pick and revert with `--no-commit`: the result is left staged.
    pub no_commit: bool,
    /// Files are unmerged: they must be resolved before the operation can continue.
    pub conflicts: bool,
    /// The current commit would be empty: nothing is staged against HEAD and nothing is in
    /// conflict. Skip it, or continue with [`ContinueOptions::allow_empty`] to record it.
    pub empty: bool,
    /// A rebase stopped at an `edit` step: the commit is made and may be amended.
    pub editing: bool,
    /// Uncommitted changes are set aside; finishing or aborting brings them back.
    pub autostash: bool,
}

/// What became of an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Done, nothing is in progress. For `merge --squash` and a `cherry-pick --no-commit` the
    /// changes are staged and not yet committed.
    Finished,
    /// Files are unmerged. With [`OperationResult::state`] `None` they come from applying the
    /// autostash (git keeps the stash entry then).
    Conflicts,
    /// Still in progress without conflicts: `merge --no-commit`, `revert --no-commit` (git
    /// keeps `REVERT_HEAD` until the commit), a rebase `edit` or `break`.
    Stopped,
    /// Still in progress, the current commit would be empty, see [`OperationState::empty`].
    Empty,
    /// git reported an error, see the output. [`OperationResult::state`] says whether an
    /// operation is still in progress (a failed `exec` step, a hook).
    Failed,
}

/// A finished merge, rebase, cherry-pick or revert command.
///
/// # Running operations
///
/// [`merge`](crate::merge), [`rebase`](crate::rebase), [`cherry_pick`](crate::cherry_pick),
/// [`revert`](crate::revert), [`continue_operation`], [`skip_operation`] and [`abort_operation`]
/// work like [`pull`](crate::pull): they block until git is done (run them on a thread of their
/// own), report [`ProgressEvent`]s on the calling thread and are cancelled through
/// [`RemoteContext::cancel`], which kills git and everything it started and returns
/// [`GitError::Cancelled`]. A cancelled operation may be left half done: read
/// [`operation_state`] afterwards.
///
/// A git that ran and failed is **not** an `Err`: see [`OperationResult::outcome`] and show
/// [`RemoteResult::output_log`]. `Err` is for requests this crate refuses
/// ([`GitError::Io`] with [`InvalidInput`](io::ErrorKind::InvalidInput)), cancelling and
/// failures to run git.
///
/// git never opens an editor: `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR` and `GIT_MERGE_AUTOEDIT` are
/// set for every command, so git takes the message it prepared. To replace it at a stop use
/// [`ContinueOptions::message`]; for the messages of an interactive rebase see
/// [`TodoItem::message`](crate::TodoItem::message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationResult {
    /// git's exit code and output, as from [`pull`](crate::pull).
    pub result: RemoteResult,
    /// What it means.
    pub outcome: Outcome,
    /// The operation that is in progress now.
    pub state: Option<OperationState>,
    /// HEAD is at another commit than before (`false` for "Already up to date").
    pub head_changed: bool,
}

impl OperationResult {
    /// `outcome` is [`Outcome::Finished`].
    pub fn finished(&self) -> bool {
        self.outcome == Outcome::Finished
    }
}

/// Options of [`continue_operation`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContinueOptions {
    /// The message of the commit that is made now, instead of the one git prepared. Only when
    /// there is something to commit (staged changes or a merge), otherwise it is refused.
    /// Without it [`prepared_message`] is used.
    pub message: Option<String>,
    /// If the current commit [is empty](OperationState::empty), record it as an empty commit
    /// instead of dropping it.
    pub allow_empty: bool,
}

const NOTHING_TO_COMMIT: &str =
    "there is nothing to commit, the message would go to a later commit";

pub(crate) fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

/// The commit a user supplied revision names; refuses what git would read as an option.
pub(crate) fn commit_id(runner: &GitRunner, rev: &str) -> Result<ObjectId> {
    if rev.is_empty() || rev.starts_with('-') {
        return Err(invalid(format!("'{rev}' is not a valid revision")));
    }
    resolve_commit(runner, rev)
}

/// `bytes` as one word of a `sh` command line.
pub(crate) fn sh_quote(bytes: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for &b in bytes {
        if b == b'\'' {
            quoted.extend_from_slice(br"'\''");
        } else {
            quoted.push(b);
        }
    }
    quoted.push(b'\'');
    quoted
}

/// A shell function as git's editor: git runs `sh -c '<value> "$@"'` with the file to edit.
pub(crate) fn editor_command(body: &[&[u8]]) -> OsString {
    let mut command = b"f() { ".to_vec();
    for part in body {
        command.extend_from_slice(part);
    }
    command.extend_from_slice(b"; }; f");
    OsString::from_vec(command)
}

/// `runner` for a command that may want an editor: none is ever opened.
pub(crate) fn no_editor(runner: &GitRunner) -> GitRunner {
    runner
        .clone()
        .with_env("GIT_EDITOR", ":")
        .with_env("GIT_SEQUENCE_EDITOR", ":")
        .with_env("GIT_MERGE_AUTOEDIT", "no")
}

fn head_id(runner: &GitRunner) -> Result<Option<ObjectId>> {
    rev_id(runner, "HEAD")
}

fn rev_id(runner: &GitRunner, name: &str) -> Result<Option<ObjectId>> {
    let out = runner.run(["rev-parse", "--verify", "--quiet", name])?;
    Ok(ObjectId::from_hex(out.stdout.trim_ascii()))
}

fn subject_of(runner: &GitRunner, id: &ObjectId) -> Result<Option<String>> {
    let out = runner.run([
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%s",
        &id.to_hex(),
        "--",
    ])?;
    Ok(out
        .success()
        .then(|| out.stdout_lossy().trim_end().to_owned()))
}

/// The index records exactly what HEAD has.
fn index_is_clean(runner: &GitRunner) -> Result<bool> {
    let out = runner.run(["diff-index", "--cached", "--quiet", "HEAD", "--"])?;
    Ok(out.success())
}

/// The first line of a state file, without the newline.
fn state_line(path: PathBuf) -> Option<String> {
    let text = std::fs::read(path).ok()?;
    let line = text.split(|&b| b == b'\n').next()?;
    Some(String::from_utf8_lossy(line).into_owned())
}

/// The options git saved for a cherry-pick or revert sequence.
#[derive(Debug, Default)]
struct SequencerOptions {
    no_commit: bool,
    record_origin: bool,
    mainline: Option<u32>,
}

/// The remaining steps of a cherry-pick or revert sequence; the first is the current one.
struct Sequence {
    operation: Operation,
    commits: Vec<String>,
    options: SequencerOptions,
}

fn read_sequence(runner: &GitRunner, directory: &Path) -> Result<Option<Sequence>> {
    let Ok(todo) = std::fs::read(directory.join("todo")) else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&todo);
    let mut operation = None;
    let mut commits = Vec::new();
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        let step = match words.next() {
            Some("pick" | "p") => Operation::CherryPick,
            Some("revert") => Operation::Revert,
            _ => continue,
        };
        if let Some(id) = words.next() {
            operation.get_or_insert(step);
            commits.push(id.to_owned());
        }
    }
    let Some(operation) = operation else {
        return Ok(None);
    };
    let mut options = SequencerOptions::default();
    let file = directory.join("opts");
    if file.exists() {
        let args: [&OsStr; 5] = [
            "config".as_ref(),
            "--file".as_ref(),
            file.as_os_str(),
            "--null".as_ref(),
            "--list".as_ref(),
        ];
        let out = runner.run_ok(args)?;
        for record in out.stdout.split(|&b| b == 0) {
            let record = String::from_utf8_lossy(record);
            let (key, value) = record.split_once('\n').unwrap_or((&record, "true"));
            match key {
                "options.no-commit" => options.no_commit = value == "true",
                "options.record-origin" => options.record_origin = value == "true",
                "options.mainline" => options.mainline = value.parse().ok(),
                _ => {}
            }
        }
    }
    Ok(Some(Sequence {
        operation,
        commits,
        options,
    }))
}

/// What the files of the git directory say.
struct Markers {
    rebase_merge: PathBuf,
    rebase_apply: PathBuf,
    merge_head: PathBuf,
    sequencer: PathBuf,
    merge_autostash: PathBuf,
}

fn markers(runner: &GitRunner) -> Result<Markers> {
    let mut paths = git_paths(
        runner,
        &[
            "rebase-merge",
            "rebase-apply",
            "MERGE_HEAD",
            "sequencer",
            "MERGE_AUTOSTASH",
        ],
    )?
    .into_iter();
    let mut next = || paths.next().unwrap_or_default();
    Ok(Markers {
        rebase_merge: next(),
        rebase_apply: next(),
        merge_head: next(),
        sequencer: next(),
        merge_autostash: next(),
    })
}

/// The operation in progress, or `None`. Works in linked work trees. Blocks for a few git
/// commands; call it off the UI thread.
///
/// A `cherry-pick --no-commit` or `revert --no-commit` that stopped in a conflict is reported
/// like the others, with [`OperationState::no_commit`].
pub fn operation_state(runner: &GitRunner) -> Result<Option<OperationState>> {
    let files = markers(runner)?;
    let mut state = OperationState {
        operation: Operation::Merge,
        current: None,
        subject: None,
        rebase: None,
        merge_heads: Vec::new(),
        remaining: 0,
        no_commit: false,
        conflicts: false,
        empty: false,
        editing: false,
        autostash: false,
    };
    // Whether the current step commits something that could turn out to be empty.
    let mut applying = false;
    if files.rebase_merge.is_dir() {
        let dir = &files.rebase_merge;
        state.operation = Operation::Rebase;
        state.current = match rev_id(runner, "REBASE_HEAD")? {
            Some(id) => Some(id),
            None => match state_line(dir.join("stopped-sha")) {
                Some(rev) => rev_id(runner, &format!("{rev}^{{commit}}"))?,
                None => None,
            },
        };
        state.editing = dir.join("amend").exists();
        let squashing = std::fs::read_to_string(dir.join("done"))
            .ok()
            .and_then(|done| {
                let last = done.lines().rfind(|l| !l.trim().is_empty())?;
                Some(last.starts_with("squash ") || last.starts_with("fixup "))
            })
            .unwrap_or(false);
        applying = dir.join("stopped-sha").exists() && !state.editing && !squashing;
        state.autostash = dir.join("autostash").exists();
        state.rebase = Some(rebase::progress(runner, dir)?);
    } else if files.rebase_apply.is_dir() {
        let dir = &files.rebase_apply;
        state.operation = if dir.join("applying").exists() {
            Operation::Am
        } else {
            Operation::Rebase
        };
        let number = |name| state_line(dir.join(name)).and_then(|s| s.trim().parse().ok());
        state.rebase = Some(RebaseProgress {
            done: number("next").unwrap_or(0),
            total: number("last").unwrap_or(0),
            head_name: state_line(dir.join("head-name")).and_then(short_branch),
            onto: state_line(dir.join("onto")).and_then(|s| s.trim().parse().ok()),
        });
        state.current = state_line(dir.join("original-commit")).and_then(|s| s.trim().parse().ok());
        state.autostash = dir.join("autostash").exists();
    } else if files.merge_head.exists() {
        let text = std::fs::read_to_string(&files.merge_head)?;
        state.merge_heads = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
        state.current = state.merge_heads.first().copied();
        state.autostash = files.merge_autostash.exists();
    } else {
        let picking = rev_id(runner, "CHERRY_PICK_HEAD")?;
        let reverting = rev_id(runner, "REVERT_HEAD")?;
        let sequence = read_sequence(runner, &files.sequencer)?;
        state.operation = match (&sequence, picking, reverting) {
            (Some(sequence), _, _) => sequence.operation,
            (None, Some(_), _) => Operation::CherryPick,
            (None, None, Some(_)) => Operation::Revert,
            (None, None, None) => return Ok(None),
        };
        state.current = if state.operation == Operation::Revert {
            reverting
        } else {
            picking
        };
        applying = state.current.is_some();
        if let Some(sequence) = sequence {
            state.no_commit = sequence.options.no_commit;
            state.remaining = sequence.commits.len().saturating_sub(1);
            // Without a commit to mark the step (`--no-commit`) the list still names it.
            if state.no_commit
                && state.current.is_none()
                && let Some(first) = sequence.commits.first()
            {
                state.current = rev_id(runner, &format!("{first}^{{commit}}"))?;
            }
        }
    }
    state.conflicts = !list_conflicts(runner)?.is_empty();
    state.empty = applying && !state.no_commit && !state.conflicts && index_is_clean(runner)?;
    if let Some(id) = state.current {
        state.subject = subject_of(runner, &id)?;
    }
    Ok(Some(state))
}

/// `refs/heads/topic` is `topic`; `detached HEAD` is `None`.
fn short_branch(name: String) -> Option<String> {
    name.trim().strip_prefix("refs/heads/").map(str::to_owned)
}

pub(crate) fn rebase_head_name(line: Option<String>) -> Option<String> {
    line.and_then(short_branch)
}

/// What begins a comment in the messages git prepares (`core.commentString`).
fn comment_string(runner: &GitRunner) -> Result<String> {
    let out = runner.run([
        "config",
        "--null",
        "--get-regexp",
        r"^core\.comment(char|string)$",
    ])?;
    // Both names are one setting: the last one wins. `auto` leaves git's own notes on `#`.
    let set = out.stdout_lossy();
    let last = set.split('\0').rfind(|record| !record.is_empty());
    Ok(match last.and_then(|record| record.split_once('\n')) {
        Some((_, value)) if !value.is_empty() && value != "auto" => value.to_owned(),
        _ => "#".into(),
    })
}

/// Cuts off what git appends to a prepared message: the list of conflicted files, and all below
/// a scissors line. Other lines starting like a comment are the author's.
fn without_notes(message: &str, comment: &str) -> String {
    let scissors = format!("{comment} ------------------------ >8 ------------------------");
    let mut lines: Vec<&str> = message
        .lines()
        .take_while(|line| *line != scissors)
        .collect();
    let conflicts = format!("{comment} Conflicts:");
    if let Some(at) = lines.iter().rposition(|line| *line == conflicts)
        && lines[at..]
            .iter()
            .all(|line| line.is_empty() || line.starts_with(comment))
    {
        lines.truncate(at);
    }
    lines.join("\n").trim_end().to_owned()
}

/// The message git prepared for the next commit (`MERGE_MSG`, or `SQUASH_MSG` after a squash
/// merge) without git's notes: what the commit dialog starts with. `None` if there is none.
pub fn prepared_message(runner: &GitRunner) -> Result<Option<String>> {
    for path in git_paths(runner, &["MERGE_MSG", "SQUASH_MSG"])? {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                return Ok(Some(without_notes(&text, &comment_string(runner)?)));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

/// What was there before a command, to tell what it did.
pub(crate) struct Before {
    head: Option<ObjectId>,
    /// An operation or conflicts that are not the command's doing.
    busy: bool,
}

impl Before {
    /// Before a command that starts an operation.
    pub(crate) fn start(runner: &GitRunner) -> Result<Self> {
        Ok(Before {
            head: head_id(runner)?,
            busy: operation_state(runner)?.is_some() || !list_conflicts(runner)?.is_empty(),
        })
    }

    /// Before a command that works on the operation in progress.
    fn resume(runner: &GitRunner) -> Result<Self> {
        Ok(Before {
            head: head_id(runner)?,
            busy: false,
        })
    }

    /// What `result` of a command means.
    pub(crate) fn after(
        &self,
        runner: &GitRunner,
        result: RemoteResult,
    ) -> Result<OperationResult> {
        let state = operation_state(runner)?;
        let conflicts = !list_conflicts(runner)?.is_empty();
        let outcome = if !result.success() && self.busy {
            Outcome::Failed
        } else if conflicts {
            Outcome::Conflicts
        } else if state.as_ref().is_some_and(|s| s.empty) {
            Outcome::Empty
        } else if !result.success() {
            Outcome::Failed
        } else if state.is_some() {
            Outcome::Stopped
        } else {
            Outcome::Finished
        };
        if state
            .as_ref()
            .is_none_or(|s| s.operation != Operation::Rebase)
        {
            rebase::remove_messages(runner)?;
        }
        Ok(OperationResult {
            result,
            outcome,
            state,
            head_changed: head_id(runner)? != self.head,
        })
    }
}

/// Runs a command of an operation, showing its output.
pub(crate) fn run_shown<S: AsRef<OsStr>>(
    runner: &GitRunner,
    args: &[S],
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    // None of these contacts a remote: there are no passwords to hide.
    Ok(remote::run(runner, args, context, &Secrets::default(), on_event)?.0)
}

/// The state, which must be of `operation`.
fn expect(runner: &GitRunner, operation: Operation) -> Result<OperationState> {
    if operation == Operation::Am {
        return Err(invalid(
            "git am is only detected, use git on the command line",
        ));
    }
    operation_state(runner)?
        .filter(|s| s.operation == operation)
        .ok_or_else(|| invalid(format!("no {} is in progress", operation.name())))
}

/// Writes `message` for git, ending in a newline.
fn write_message(path: &Path, message: &str) -> Result<()> {
    if message.trim().is_empty() {
        return Err(invalid("the message is empty"));
    }
    std::fs::write(path, format!("{}\n", message.trim_end()))?;
    Ok(())
}

/// Ends a `--no-commit` sequence, leaving index and work tree as they are.
fn quit_sequence(
    runner: &GitRunner,
    operation: Operation,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    // `--quit` also removes the prepared message.
    let message = git_paths(runner, &["MERGE_MSG"])?.pop().unwrap_or_default();
    let kept = std::fs::read(&message).ok();
    let result = run_shown(runner, &[operation.name(), "--quit"], context, on_event)?;
    if let Some(kept) = kept
        && !message.exists()
    {
        std::fs::write(&message, kept)?;
    }
    Ok(result)
}

/// `git <command> --continue` refuses to go on with a `--no-commit` sequence (the index differs
/// from HEAD), so the rest of the list is started again.
fn continue_without_commit(
    runner: &GitRunner,
    operation: Operation,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    if !list_conflicts(runner)?.is_empty() {
        return Ok(RemoteResult {
            exit: Some(1),
            output_log: "Resolve the conflicts first.\n".into(),
        });
    }
    let directory = markers(runner)?.sequencer;
    let Some(sequence) = read_sequence(runner, &directory)? else {
        return quit_sequence(runner, operation, context, on_event);
    };
    let mut rest = Vec::new();
    for short in sequence.commits.iter().skip(1) {
        rest.push(commit_id(runner, short)?);
    }
    let quit = quit_sequence(runner, operation, context, on_event)?;
    if rest.is_empty() || !quit.success() {
        return Ok(quit);
    }
    let options = &sequence.options;
    let args = crate::cherry_pick::sequence_args(
        runner,
        operation,
        &rest,
        false,
        options.record_origin,
        options.mainline,
    )?;
    run_shown(runner, &args, context, on_event)
}

/// Continues the operation in progress after its conflicts were resolved (or after an `edit`,
/// `break` or failed step of a rebase). `operation` must be what [`operation_state`] reports.
///
/// Stops at the next conflict with [`Outcome::Conflicts`], and right away if files are still
/// unmerged.
pub fn continue_operation(
    runner: &GitRunner,
    operation: Operation,
    options: &ContinueOptions,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    let state = expect(runner, operation)?;
    let before = Before::resume(runner)?;
    let mut quiet = no_editor(runner);
    let name = operation.name();

    if state.no_commit {
        if options.message.is_some() {
            return Err(invalid("nothing is committed with --no-commit"));
        }
        let result = continue_without_commit(&quiet, operation, context, &mut on_event)?;
        return before.after(runner, result);
    }

    let message_file = git_paths(runner, &["GITEXTRUST_MESSAGE"])?
        .pop()
        .unwrap_or_default();
    // A left over message must never be picked up.
    let _ = std::fs::remove_file(&message_file);

    // cherry-pick and revert take no editor when continued without a terminal, so for another
    // message the commit is made here.
    let reworded =
        options.message.is_some() && matches!(operation, Operation::CherryPick | Operation::Revert);
    if (state.empty && options.allow_empty) || reworded {
        if !state.empty && !state.conflicts && index_is_clean(runner)? {
            return Err(invalid(NOTHING_TO_COMMIT));
        }
        let mut args: Vec<OsString> = vec!["commit".into()];
        if state.empty {
            args.push("--allow-empty".into());
        }
        // Author and date of the commit that turned out empty in a rebase; git has no record
        // of it for `commit` then.
        let reuse = operation == Operation::Rebase && rev_id(runner, "CHERRY_PICK_HEAD")?.is_none();
        let current = match state.current {
            Some(current) if reuse => Some(current.to_hex()),
            _ => None,
        };
        if let Some(message) = &options.message {
            write_message(&message_file, message)?;
            args.push("--cleanup=whitespace".into());
            args.push("-F".into());
            args.push(message_file.clone().into());
            if let Some(current) = &current {
                let out = runner.run_ok([
                    "log",
                    "-1",
                    "--no-show-signature",
                    "--format=%an <%ae>%n%ad",
                    "--date=raw",
                    current,
                    "--",
                ])?;
                let text = out.stdout_lossy();
                if let Some((author, date)) = text.trim_end().split_once('\n') {
                    args.push(format!("--author={author}").into());
                    args.push(format!("--date={date}").into());
                }
            }
        } else if let Some(current) = &current {
            args.push("-C".into());
            args.push(current.as_str().into());
        } else {
            args.push("--cleanup=strip".into());
            args.push("--no-edit".into());
        }
        let committed = run_shown(&quiet, &args, context, &mut on_event)?;
        let _ = std::fs::remove_file(&message_file);
        if !committed.success() {
            return before.after(runner, committed);
        }
        // A single pick or revert is over with the commit.
        return match operation_state(runner)? {
            Some(s) if s.operation == operation => {
                let args = [name, "--continue"];
                let mut result = run_shown(&quiet, &args, context, &mut on_event)?;
                result.output_log.insert_str(0, &committed.output_log);
                before.after(runner, result)
            }
            _ => before.after(runner, committed),
        };
    }

    if let Some(message) = &options.message {
        if operation == Operation::Rebase && !state.conflicts && index_is_clean(runner)? {
            return Err(invalid(NOTHING_TO_COMMIT));
        }
        write_message(&message_file, message)?;
        // Taken once: a later commit of the same run keeps its own message.
        let file = sh_quote(message_file.as_os_str().as_bytes());
        let editor = editor_command(&[
            b"test ! -e ",
            &file,
            b" || { cat -- ",
            &file,
            b" >\"$1\" && rm -f -- ",
            &file,
            b"; }",
        ]);
        quiet = quiet.with_env("GIT_EDITOR", editor);
    }
    let mut args = vec![name, "--continue"];
    if options.message.is_some() {
        // Keep lines of the message that start with `#`.
        args.splice(0..0, ["-c", "commit.cleanup=whitespace"]);
    }
    let result = run_shown(&quiet, &args, context, &mut on_event);
    let _ = std::fs::remove_file(&message_file);
    before.after(runner, result?)
}

/// Drops the current commit and goes on (`rebase --skip`, `cherry-pick --skip`,
/// `revert --skip`). A merge has nothing to skip.
///
/// **git throws away the uncommitted changes of the current step**: a rebase resets every
/// tracked file to HEAD; cherry-pick and revert reset the conflicted and staged files. With
/// `--no-commit` that includes what the earlier commits of the sequence staged.
pub fn skip_operation(
    runner: &GitRunner,
    operation: Operation,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    if operation == Operation::Merge {
        return Err(invalid("a merge has nothing to skip"));
    }
    expect(runner, operation)?;
    let before = Before::resume(runner)?;
    let args = [operation.name(), "--skip"];
    let result = run_shown(&no_editor(runner), &args, context, &mut on_event)?;
    before.after(runner, result)
}

/// Gives the operation up and goes back to where it started (`git <operation> --abort`); an
/// autostash is applied again.
///
/// **git discards the changes made while it was stopped** (conflict resolutions; a rebase resets
/// all tracked files).
pub fn abort_operation(
    runner: &GitRunner,
    operation: Operation,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    expect(runner, operation)?;
    let before = Before::resume(runner)?;
    let args = [operation.name(), "--abort"];
    let result = run_shown(&no_editor(runner), &args, context, &mut on_event)?;
    before.after(runner, result)
}

/// The directory this crate keeps the messages of an interactive rebase in.
pub(crate) fn message_dir(runner: &GitRunner) -> Result<PathBuf> {
    Ok(git_paths(runner, &[MESSAGE_DIR])?.pop().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(sh_quote(b"a b"), b"'a b'");
        assert_eq!(sh_quote(b"it's"), br"'it'\''s'");
        assert_eq!(sh_quote(b"$(x)\n"), b"'$(x)\n'");
    }
}
