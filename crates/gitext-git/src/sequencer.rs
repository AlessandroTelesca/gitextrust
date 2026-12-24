//! The operation in progress (merge, rebase, cherry-pick, revert): what it is, where it stopped,
//! and how to continue, skip or abort it. How operations are run: [`OperationResult`].
//!
//! Port of `Commands.ContinueMerge/AbortMerge/ContinueRebase/SkipRebase/AbortRebase`,
//! `GitModule.InTheMiddleOf*`, `MergeConflictHandler` and the buttons of `FormRebase`.
//!
//! git's abort and skip throw away more than a user expects. Two things git does not record are
//! kept in files of the git directory, each tied to the cherry-pick or revert it was made for and
//! ignored for any other: that changes were staged before it started
//! ([`OperationState::staged_before`]), and that git refused to start the current step
//! ([`OperationState::not_applied`]). The second one is only kept while nothing shows that git
//! got to apply that step: in doubt the step counts as started, as plain git takes it.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::branch::resolve_commit;
use crate::conflicts::list_conflicts;
use crate::error::{GitError, Result};
use crate::head_log;
use crate::interrupted;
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
    /// `git am` is applying patches, see [`apply_mail_patches`](crate::apply_mail_patches) and
    /// [`am_patches`](crate::am_patches).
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
///
/// # What a UI offers
///
/// | State | Continue | Skip | Abort | Quit |
/// | --- | --- | --- | --- | --- |
/// | [`conflicts`](Self::conflicts) | after they are resolved | not for a merge | yes | not for a rebase |
/// | [`empty`](Self::empty) | with [`ContinueOptions::allow_empty`], to record it | yes | yes | not for a rebase |
/// | [`not_applied`](Self::not_applied) | runs the step, once the files are out of the way | gives the step up | yes | yes |
/// | [`editing`](Self::editing), or stopped without any of these | yes | rebase, pick, revert | yes | not for a rebase |
/// | [`unstarted`](Self::unstarted) | no | no | yes: only forgets it | no |
/// | [`interrupted`](Self::interrupted) | runs the step, or refuses with the reason | gives its commit up; refused for a step without one | yes | not for a rebase |
///
/// [`staged_before`](Self::staged_before): skip and abort ask first ([`StagedWork`]).
/// [`partly_changed`](Self::partly_changed): warn that the work tree may hold half of a checkout.
/// Skip and abort then discard the changes to tracked files.
/// [`Operation::Am`]: [`continue_operation`] commits what is staged as the current patch (it
/// takes no [message](ContinueOptions::message), and ignores
/// [`allow_empty`](ContinueOptions::allow_empty)), [`skip_operation`] drops the patch,
/// [`abort_operation`] goes back to where `am` started, [`quit_operation`] forgets it and
/// leaves everything. [`current`](Self::current) is `None`; the [`subject`](Self::subject) is
/// the patch's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationState {
    /// Which one. A rebase wins over the merge or cherry-pick it may be in the middle of.
    pub operation: Operation,
    /// The commit being applied; for a merge the (first) merged commit. `None` between two
    /// steps (rebase `break`), or once the user committed it by hand. For an
    /// [interrupted](Self::interrupted) rebase the commit of the step that was cut off.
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
    /// A rebase stopped at an `edit` step: the commit is made and may be amended. Not at a
    /// conflict of a `squash` or `fixup`, where git writes the same file. Also for an `edit`
    /// step that was cancelled or killed once its commit was made.
    pub editing: bool,
    /// Uncommitted changes are set aside; finishing or aborting brings them back.
    pub autostash: bool,
    /// Cherry-pick and revert: changes were staged before it started (an earlier
    /// `--no-commit` pick, `git add`), and they still are. git's abort and skip would throw them
    /// away, so [`abort_operation`] and [`skip_operation`] ask for [`StagedWork::Discard`];
    /// [`quit_operation`] keeps them. Only known for an operation this crate started.
    ///
    /// Also an `am` that applied nothing because changes were staged: continuing would commit
    /// them as the patch and is refused, skip would throw them away, abort keeps them.
    pub staged_before: bool,
    /// Cherry-pick and revert: git refused to start the [current](Self::current) step, because
    /// files were in the way. Nothing of it was done. Move them away and continue, which runs
    /// that step. Only known for an operation this crate started or continued.
    pub not_applied: bool,
    /// A rebase that never took a step: it was cancelled or killed while it started, or is what
    /// reading a todo list left behind. Only [`abort_operation`] is of use: it ends it without
    /// touching index or work tree, an autostash goes into the stash list.
    pub unstarted: bool,
    /// An [unstarted](Self::unstarted) rebase whose work tree differs from HEAD, and which is not
    /// what reading a todo list left: git may have been stopped while it checked out the new
    /// base. Or an [interrupted](Self::interrupted) one stopped while it checked out the files
    /// of a step: continuing is refused until they are restored. **The work tree may be partly
    /// changed.** Which files are git's and which are the user's own edits cannot be told apart,
    /// so nothing is discarded.
    pub partly_changed: bool,
    /// A rebase was cancelled, killed or crashed in the middle of a step, which is not done.
    /// git's own `--continue` would leave it out; [`continue_operation`] runs it again (or
    /// commits what it left staged), and refuses with the reason where that is not safe. The
    /// step is not part of [`remaining_todo`](crate::remaining_todo). Told from git's files, so
    /// also for a rebase started elsewhere; a user's `exec` that was cut off counts as failed.
    pub interrupted: bool,
    /// A step of a rebase made its commit, and git has not recorded it: the rebase was cancelled
    /// or killed right then, **or another program is still in that step** (`git rebase` in a
    /// terminal with the editor open for a `reword`). git's files do not tell which. Ask before
    /// [`continue_operation`], [`skip_operation`] or [`abort_operation`] take it over.
    pub unsettled: bool,
}

/// What [`abort_operation`] and [`skip_operation`] may do with changes that were staged before
/// the operation started, see [`OperationState::staged_before`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StagedWork {
    /// Keep them: the call is refused if it would throw them away.
    #[default]
    Protect,
    /// The user was told and wants them gone.
    Discard,
}

/// What became of an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Done, nothing is in progress. For `merge --squash` and a `cherry-pick --no-commit` the
    /// changes are staged and not yet committed.
    Finished,
    /// Files are unmerged. With [`OperationResult::state`] `None` see
    /// [`OperationResult::squash`] and [`OperationResult::pending_autostash`] for where they
    /// come from.
    Conflicts,
    /// Still in progress without conflicts: `merge --no-commit`, `revert --no-commit` (git
    /// keeps `REVERT_HEAD` until the commit), a rebase `edit` or `break`, a conflict that
    /// `rerere.autoupdate` solved.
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
    /// A `merge --squash` waits to be committed (`SQUASH_MSG` of a merge exists). git keeps no
    /// operation for it: [`state`](Self::state) is `None`, even with conflicts.
    pub squash: bool,
    /// As [`pending_autostash`]: uncommitted changes that are neither in the work tree nor in
    /// the stash list.
    pub pending_autostash: Option<ObjectId>,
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

const PARTLY_CHANGED: &str = "The work tree may be partly changed: git was stopped while it \
    checked out the new base. Nothing was discarded, look at the changes before you go on.\n";

/// How `git merge --squash` begins `SQUASH_MSG`; it is not translated. A rebase writes one too,
/// which is only its own working file.
const MERGE_SQUASH: &[u8] = b"Squashed commit of the following:\n";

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

pub(crate) fn head_id(runner: &GitRunner) -> Result<Option<ObjectId>> {
    rev_id(runner, "HEAD")
}

pub(crate) fn rev_id(runner: &GitRunner, name: &str) -> Result<Option<ObjectId>> {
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
pub(crate) fn index_is_clean(runner: &GitRunner) -> Result<bool> {
    let out = runner.run(["diff-index", "--cached", "--quiet", "HEAD", "--"])?;
    Ok(out.success())
}

/// The first line of a state file, without the newline.
pub(crate) fn state_line(path: PathBuf) -> Option<String> {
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

/// Where the files that say what is in progress lie, see [`operation_paths`]. They stay where
/// they are for a work tree, so whoever asks often keeps them.
#[derive(Clone, Debug)]
pub struct OperationPaths {
    rebase_merge: PathBuf,
    rebase_apply: PathBuf,
    merge_head: PathBuf,
    sequencer: PathBuf,
    merge_autostash: PathBuf,
    merge_msg: PathBuf,
    squash_msg: PathBuf,
    cherry_pick_head: PathBuf,
    revert_head: PathBuf,
    /// `refs` of the common git directory, to find the format of the refs.
    refs: PathBuf,
    /// This crate's: changes were staged before the pick or revert.
    staged: PathBuf,
    /// This crate's: the first step of the list was refused.
    not_applied: PathBuf,
}

fn markers(runner: &GitRunner) -> Result<OperationPaths> {
    let mut paths = git_paths(
        runner,
        &[
            "rebase-merge",
            "rebase-apply",
            "MERGE_HEAD",
            "sequencer",
            "MERGE_AUTOSTASH",
            "MERGE_MSG",
            "SQUASH_MSG",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "refs",
            "gitextrust-staged-before",
            "gitextrust-not-applied",
        ],
    )?
    .into_iter();
    let mut next = || paths.next().unwrap_or_default();
    Ok(OperationPaths {
        rebase_merge: next(),
        rebase_apply: next(),
        merge_head: next(),
        sequencer: next(),
        merge_autostash: next(),
        merge_msg: next(),
        squash_msg: next(),
        cherry_pick_head: next(),
        revert_head: next(),
        refs: next(),
        staged: next(),
        not_applied: next(),
    })
}

/// `CHERRY_PICK_HEAD`, `REVERT_HEAD` or `MERGE_AUTOSTASH`, whose file is `file`. Without it
/// there is none, and git need not be asked, unless the refs are in a reftable, which keeps
/// these as well.
fn pseudo_ref(
    runner: &GitRunner,
    files: &OperationPaths,
    file: &Path,
    name: &str,
) -> Result<Option<ObjectId>> {
    if !file.exists() && !files.refs.with_file_name("reftable").is_dir() {
        return Ok(None);
    }
    rev_id(runner, name)
}

/// Which cherry-pick or revert is in progress, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Position {
    /// Of a file git writes once when the operation starts: another operation, also one with
    /// the same commits, has another.
    identity: String,
    /// The first entry of the todo list.
    first: Option<String>,
}

fn position(files: &OperationPaths, sequence: Option<&Sequence>) -> Option<Position> {
    let written_once = match sequence {
        Some(_) => [files.sequencer.join("head"), files.sequencer.join("todo")],
        None => [files.revert_head.clone(), files.cherry_pick_head.clone()],
    };
    let identity = written_once.iter().find_map(|path| {
        let file = path.symlink_metadata().ok()?;
        Some(format!(
            "{}-{}-{}",
            file.ino(),
            file.mtime(),
            file.mtime_nsec()
        ))
    })?;
    Some(Position {
        identity,
        first: sequence.and_then(|s| s.commits.first().cloned()),
    })
}

/// The two lines of one of this crate's marker files.
fn marker_lines(path: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    Some((lines.next()?.to_owned(), lines.next()?.to_owned()))
}

fn head_line(head: Option<ObjectId>) -> String {
    head.map_or_else(|| "-".into(), |id| id.to_hex().to_string())
}

/// The staged-before mark is for this operation: HEAD is where it was (the user has not
/// committed), and it is the operation the mark was made for. `*` stands for one that was about
/// to start, should this program have died right then.
fn marked_staged(files: &OperationPaths, head: Option<ObjectId>, position: &Position) -> bool {
    marker_lines(&files.staged).is_some_and(|(at, identity)| {
        at == head_line(head) && (identity == "*" || identity == position.identity)
    })
}

fn marked_not_applied(files: &OperationPaths, position: &Position) -> bool {
    marker_lines(&files.not_applied).is_some_and(|(identity, first)| {
        identity == position.identity && position.first.as_deref() == Some(first.as_str())
    })
}

/// `CHERRY_PICK_HEAD` or `REVERT_HEAD` names the first step of the list: git got to apply it.
fn head_names_first(runner: &GitRunner, operation: Operation, position: &Position) -> Result<bool> {
    let name = match operation {
        Operation::Revert => "REVERT_HEAD",
        _ => "CHERRY_PICK_HEAD",
    };
    Ok(match (rev_id(runner, name)?, &position.first) {
        (Some(id), Some(first)) => id.to_hex().starts_with(first.as_str()),
        _ => false,
    })
}

/// HEAD says that it reverts the commit the list begins with (`git revert`'s own message).
fn head_reverts_first(runner: &GitRunner, position: &Position) -> Result<bool> {
    let Some(first) = &position.first else {
        return Ok(false);
    };
    let Some(first) = rev_id(runner, &format!("{first}^{{commit}}"))? else {
        return Ok(false);
    };
    let out = runner.run([
        "log",
        "-1",
        "--no-show-signature",
        "--format=%B",
        "HEAD",
        "--",
    ])?;
    let message = out.stdout_lossy();
    // Abbreviated with `revert.reference`.
    Ok(message.split("This reverts commit ").skip(1).any(|rest| {
        let id: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
        id.len() >= 7 && first.to_hex().starts_with(&id)
    }))
}

/// A cherry-pick that was cancelled or killed after it made its commit (in a `post-commit` hook)
/// leaves `CHERRY_PICK_HEAD`: the step would look empty, and be recorded twice on request.
/// `true` if that was so.
fn forget_committed_pick(runner: &GitRunner, files: &OperationPaths) -> Result<bool> {
    let head = &files.cherry_pick_head;
    if files.rebase_merge.exists() || pseudo_ref(runner, files, head, "CHERRY_PICK_HEAD")?.is_none()
    {
        return Ok(false);
    }
    let who = |rev| {
        runner.run([
            "log",
            "-1",
            "--no-show-signature",
            "--format=%an%x00%ae%x00%at%x00%s",
            rev,
            "--",
        ])
    };
    let (picked, head) = (who("CHERRY_PICK_HEAD")?, who("HEAD")?);
    // The commit before may be its twin (same author, date and subject): a step that was not
    // committed has its changes staged.
    let committed = picked.success() && picked.stdout == head.stdout && index_is_clean(runner)?;
    if committed {
        runner.clone().with_read_only(false).run_ok([
            "update-ref",
            "--no-deref",
            "-d",
            "CHERRY_PICK_HEAD",
        ])?;
        remove_file(&files.merge_msg)?;
    }
    Ok(committed)
}

/// `SQUASH_MSG` of a `merge --squash` that waits to be committed.
fn merge_squash(files: &OperationPaths) -> bool {
    std::fs::read(&files.squash_msg).is_ok_and(|text| text.starts_with(MERGE_SQUASH))
}

/// A rebase is in the middle of a `squash` or `fixup`.
fn squashing(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("done"))
        .ok()
        .and_then(|done| {
            let last = done.lines().rfind(|l| !l.trim().is_empty())?;
            let command = last.split_ascii_whitespace().next()?;
            Some(matches!(command, "squash" | "s" | "fixup" | "f"))
        })
        .unwrap_or(false)
}

/// The work tree or the index differ from HEAD, untracked files included.
fn work_tree_changed(runner: &GitRunner) -> Result<bool> {
    let args = ["status", "--porcelain", "-z", "--untracked-files=normal"];
    Ok(!runner.run_ok(args)?.stdout.is_empty())
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// A `rebase-merge` directory without any step taken.
fn never_started(runner: &GitRunner, dir: &Path) -> Result<bool> {
    // git writes it early: without it, only an autostash may be there.
    if !dir.join("head-name").exists() {
        return Ok(true);
    }
    let attached = runner.run(["symbolic-ref", "--quiet", "HEAD"])?.success();
    let original = state_line(dir.join("orig-head"));
    let unmoved = head_id(runner)?.map(|id| id.to_hex().to_string()) == original;
    if dir.join("done").exists() {
        // git notes the picks it need not do before it checks out the new base: HEAD is still
        // on the branch, and no step has a number.
        return Ok(attached && unmoved && !dir.join("msgnum").exists());
    }
    // A rebase detaches HEAD before it takes its first step.
    Ok(dir.join(rebase::PREVIEW_MARK).exists() || attached || unmoved)
}

/// The paths [`operation_state_in`] reads, asked of git.
pub fn operation_paths(runner: &GitRunner) -> Result<OperationPaths> {
    markers(runner)
}

/// The operation in progress, or `None`. Works in linked work trees. Blocks for a few git
/// commands (one if there is nothing in progress); call it off the UI thread.
///
/// A `cherry-pick --no-commit` or `revert --no-commit` that stopped in a conflict is reported
/// like the others, with [`OperationState::no_commit`].
pub fn operation_state(runner: &GitRunner) -> Result<Option<OperationState>> {
    operation_state_in(runner, &markers(runner)?)
}

/// [`operation_state`] with the [`operation_paths`] of the runner's work tree known: no git
/// command if there is nothing in progress (one with the reftable format).
pub fn operation_state_in(
    runner: &GitRunner,
    files: &OperationPaths,
) -> Result<Option<OperationState>> {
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
        staged_before: false,
        not_applied: false,
        unstarted: false,
        partly_changed: false,
        interrupted: false,
        unsettled: false,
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
        let squashing = squashing(dir);
        // git writes `amend` at a conflict of a `squash` or `fixup` too.
        state.editing = dir.join("amend").exists() && !squashing;
        // The prepared message goes with the commit: once the user made it, nothing is applied.
        let picked = &files.cherry_pick_head;
        let waiting = files.merge_msg.exists()
            || pseudo_ref(runner, files, picked, "CHERRY_PICK_HEAD")?.is_some();
        applying = waiting && dir.join("stopped-sha").exists() && !state.editing && !squashing;
        state.autostash = dir.join("autostash").exists();
        state.rebase = Some(rebase::progress(runner, dir)?);
        state.unstarted = never_started(runner, dir)?;
        if state.unstarted {
            state.current = None;
            state.partly_changed =
                !dir.join(rebase::PREVIEW_MARK).exists() && work_tree_changed(runner)?;
        } else if let Some(cut) = interrupted::find(runner, dir)? {
            if cut.kind != interrupted::Kind::Committed {
                state.interrupted = true;
                state.current = cut.current();
                state.partly_changed = matches!(
                    cut.kind,
                    interrupted::Kind::Blocked {
                        partly_changed: true,
                        ..
                    }
                );
            } else {
                state.unsettled = true;
                if cut.edit_made() {
                    state.editing = true;
                    state.current = cut.current();
                }
            }
        }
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
        if state.operation == Operation::Am {
            state.subject = am_subject(dir);
            state.staged_before = dir.join("dirtyindex").exists() && !index_is_clean(runner)?;
        }
        state.autostash = dir.join("autostash").exists();
        state.unstarted = state.operation == Operation::Rebase && !dir.join("head-name").exists();
        state.partly_changed = state.unstarted && work_tree_changed(runner)?;
    } else if files.merge_head.exists() {
        let text = std::fs::read_to_string(&files.merge_head)?;
        state.merge_heads = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
        state.current = state.merge_heads.first().copied();
        let stash = &files.merge_autostash;
        state.autostash = pseudo_ref(runner, files, stash, "MERGE_AUTOSTASH")?.is_some();
    } else {
        let picking = pseudo_ref(runner, files, &files.cherry_pick_head, "CHERRY_PICK_HEAD")?;
        let reverting = pseudo_ref(runner, files, &files.revert_head, "REVERT_HEAD")?;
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
        let position = position(files, sequence.as_ref());
        if let Some(position) = &position {
            state.staged_before =
                marked_staged(files, head_id(runner)?, position) && !index_is_clean(runner)?;
            state.not_applied = marked_not_applied(files, position)
                && !head_names_first(runner, state.operation, position)?
                && list_conflicts(runner)?.is_empty();
        }
        applying = state.current.is_some() && !state.not_applied;
        if let Some(sequence) = sequence {
            state.no_commit = sequence.options.no_commit;
            state.remaining = sequence.commits.len().saturating_sub(1);
            // Without a commit to mark the step (`--no-commit`) the list still names it.
            if (state.not_applied || state.no_commit && state.current.is_none())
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

/// The subject of the patch `git am` is at, from what it took out of the mail.
fn am_subject(dir: &Path) -> Option<String> {
    let info = std::fs::read(dir.join("info")).ok()?;
    let text = String::from_utf8_lossy(&info);
    let line = text.lines().find_map(|l| l.strip_prefix("Subject: "))?;
    Some(line.to_owned())
}

/// `refs/heads/topic` is `topic`; `detached HEAD` is `None`.
fn short_branch(name: String) -> Option<String> {
    name.trim().strip_prefix("refs/heads/").map(str::to_owned)
}

pub(crate) fn rebase_head_name(line: Option<String>) -> Option<String> {
    line.and_then(short_branch)
}

/// What begins a comment in the messages git prepares (`core.commentString`).
pub(crate) fn comment_string(runner: &GitRunner) -> Result<String> {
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

/// A line git added as a comment: the comment string, alone or before a blank.
fn is_note(line: &str, comment: &str) -> bool {
    line.strip_prefix(comment)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
}

/// `lines` without the blank lines git's notes leave behind.
fn join_tidy<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut text = String::new();
    let mut blank = false;
    for line in lines {
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !text.is_empty() {
            text.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        text.push_str(line);
    }
    text
}

/// git's combination of the messages at a stop of a `squash` or `fixup`: it begins with a
/// heading, and the headings and the messages that are left out are comments. Lines like
/// `#123` stay.
fn without_combination(message: String, comment: &str) -> String {
    if !message.lines().next().is_some_and(|l| is_note(l, comment)) {
        return message;
    }
    join_tidy(message.lines().filter(|line| !is_note(line, comment)))
}

/// A merge of a signed tag has the signature, and what checking it said, as comments.
fn without_signature(message: String, comment: &str) -> String {
    let first = message.lines().next().unwrap_or_default();
    if !(first.starts_with("Merge ") && first.contains("tag")) {
        return message;
    }
    let lines: Vec<&str> = message.lines().collect();
    let kept = lines
        .chunk_by(|a, b| is_note(a, comment) == is_note(b, comment))
        .filter(|block| {
            !block.iter().any(|line| {
                is_note(line, comment) && {
                    let note = line[comment.len()..].trim_start();
                    note.starts_with("-----BEGIN ") || note == "gpg verification failed."
                }
            })
        })
        .flatten()
        .copied();
    join_tidy(kept)
}

/// The message git prepared for the next commit (`MERGE_MSG`; after a squash merge `SQUASH_MSG`
/// where that says nothing) without git's notes: what the commit dialog starts with. `None` if
/// there is none.
pub fn prepared_message(runner: &GitRunner) -> Result<Option<String>> {
    let files = markers(runner)?;
    let read = |path: &Path| match std::fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(GitError::from(e)),
    };
    let rebasing = files.rebase_merge.is_dir() || files.rebase_apply.is_dir();
    let mut message = None;
    if let Some(text) = read(&files.merge_msg)? {
        let comment = comment_string(runner)?;
        let mut text = without_notes(&text, &comment);
        if squashing(&files.rebase_merge) {
            text = without_combination(text, &comment);
        } else if files.merge_head.exists() {
            text = without_signature(text, &comment);
        }
        message = Some(text);
    }
    if message.as_ref().is_none_or(String::is_empty) && !rebasing && merge_squash(&files) {
        let text = read(&files.squash_msg)?.unwrap_or_default();
        message = Some(without_notes(&text, &comment_string(runner)?));
    }
    Ok(message)
}

/// The changes stashed by `merge --autostash` (or `pull`) that are still waiting although no
/// merge is in progress: after a squash merge that stopped, where committing it applies them, or
/// left behind by a cancelled merge. `None` otherwise. [`save_pending_autostash`] puts them into
/// the stash list.
pub fn pending_autostash(runner: &GitRunner) -> Result<Option<ObjectId>> {
    if markers(runner)?.merge_head.exists() {
        return Ok(None);
    }
    rev_id(runner, "MERGE_AUTOSTASH")
}

/// Adds an autostash commit to the stash list. To be done before the file that names it is
/// removed: git's `--quit` removes it even where it could not store it.
fn store_autostash(runner: &GitRunner, id: ObjectId) -> Result<()> {
    runner.clone().with_read_only(false).run_ok([
        "stash",
        "store",
        "--quiet",
        "--message=autostash",
        &id.to_hex(),
    ])?;
    Ok(())
}

/// Moves `MERGE_AUTOSTASH`, if there is one, into the stash list.
fn save_merge_autostash(runner: &GitRunner) -> Result<Option<ObjectId>> {
    let Some(id) = rev_id(runner, "MERGE_AUTOSTASH")? else {
        return Ok(None);
    };
    store_autostash(runner, id)?;
    runner.clone().with_read_only(false).run_ok([
        "update-ref",
        "--no-deref",
        "-d",
        "MERGE_AUTOSTASH",
        &id.to_hex(),
    ])?;
    Ok(Some(id))
}

/// The same for the autostash of the rebase in `dir`.
fn save_rebase_autostash(runner: &GitRunner, dir: &Path) -> Result<()> {
    let file = dir.join("autostash");
    let Some(rev) = state_line(file.clone()) else {
        return Ok(());
    };
    store_autostash(runner, commit_id(runner, rev.trim())?)?;
    remove_file(&file)
}

/// Moves the [pending autostash](pending_autostash) into the stash list, changing neither index
/// nor work tree (a later commit no longer applies it). Returns the id of the stash entry. On
/// failure the autostash stays where it was.
pub fn save_pending_autostash(runner: &GitRunner) -> Result<ObjectId> {
    let none = || invalid("no autostash is waiting");
    pending_autostash(runner)?.ok_or_else(none)?;
    save_merge_autostash(runner)?.ok_or_else(none)
}

/// The conflicts the index remembers as solved, a record each.
fn resolved(runner: &GitRunner) -> Result<Vec<u8>> {
    Ok(runner.run_ok(["ls-files", "--resolve-undo", "-z"])?.stdout)
}

/// What was there before a command, to tell what it did.
pub(crate) struct Before {
    head: Option<ObjectId>,
    /// An operation or conflicts that are not the command's doing.
    busy: bool,
    /// The index recorded what HEAD has.
    clean: bool,
    resolved: Vec<u8>,
    position: Option<Position>,
    /// Changes staged before the pick or revert are to be remembered after the command.
    staged: bool,
    /// The staged-before mark as it was, where [`pick`](Self::pick) put its own.
    replaced: Option<Option<Vec<u8>>>,
}

impl Before {
    fn look(runner: &GitRunner, busy: bool) -> Result<Self> {
        let files = markers(runner)?;
        let sequence = read_sequence(runner, &files.sequencer)?;
        Ok(Before {
            head: head_id(runner)?,
            busy,
            clean: index_is_clean(runner)?,
            resolved: resolved(runner)?,
            position: position(&files, sequence.as_ref()),
            staged: false,
            replaced: None,
        })
    }

    /// Before a command that starts an operation.
    pub(crate) fn start(runner: &GitRunner) -> Result<Self> {
        let busy = operation_state(runner)?.is_some() || !list_conflicts(runner)?.is_empty();
        Before::look(runner, busy)
    }

    /// Before a `cherry-pick` or `revert`: marks changes that are staged already.
    pub(crate) fn pick(runner: &GitRunner) -> Result<Self> {
        let mut before = Before::start(runner)?;
        let dirty = match before.head {
            Some(_) => !index_is_clean(runner)?,
            None => !runner.run_ok(["ls-files", "-z"])?.stdout.is_empty(),
        };
        if dirty {
            let mark = markers(runner)?.staged;
            before.staged = true;
            before.replaced = Some(std::fs::read(&mark).ok());
            std::fs::write(mark, format!("{}\n*\n", head_line(before.head)))?;
        }
        Ok(before)
    }

    /// Before a command that works on the operation in progress.
    fn resume(runner: &GitRunner) -> Result<Self> {
        let mut before = Before::look(runner, false)?;
        if let Some(position) = &before.position {
            before.staged = marked_staged(&markers(runner)?, before.head, position);
        }
        Ok(before)
    }

    /// Brings the marks up to date; `result` is `None` if the command was cancelled.
    fn remember(&self, runner: &GitRunner, result: Option<&RemoteResult>) -> Result<()> {
        let files = markers(runner)?;
        let exit = result.and_then(|r| r.exit);
        // Cancelled or killed: the step it was at may have been committed.
        let interrupted = exit.is_none();
        let head = head_id(runner)?;
        // An `edit` step that is cancelled after its commit is where git would have stopped.
        if interrupted
            && files.rebase_merge.is_dir()
            && !never_started(runner, &files.rebase_merge)?
        {
            interrupted::keep_edit_stop(runner, &files.rebase_merge)?;
        }
        let moved_on = interrupted && head != self.head;
        let committed = moved_on && forget_committed_pick(runner, &files)?;
        let sequence = read_sequence(runner, &files.sequencer)?;
        let Some(now) = position(&files, sequence.as_ref()) else {
            remove_file(&files.staged)?;
            return remove_file(&files.not_applied);
        };
        let succeeded = result.is_some_and(RemoteResult::success);
        let named = match &sequence {
            Some(sequence) => head_names_first(runner, sequence.operation, &now)?,
            None => false,
        };
        // The list begins where it did: git refused the command, or stopped in the same step. A
        // pick that succeeded next to an operation that was waiting added staged changes, which
        // are not that operation's.
        if self.position.as_ref() == Some(&now) && !(self.replaced.is_some() && succeeded) {
            if let Some(old) = &self.replaced {
                match old {
                    Some(old) => std::fs::write(&files.staged, old)?,
                    None => remove_file(&files.staged)?,
                }
            }
            // A step that was refused before and now got somewhere is not to be run again.
            let started = !self.busy
                && (named
                    || head != self.head
                    || self.clean && (exit == Some(1) || !index_is_clean(runner)?));
            if started {
                remove_file(&files.not_applied)?;
            }
            return Ok(());
        }
        if self.staged {
            let head = head_line(head);
            std::fs::write(&files.staged, format!("{head}\n{}\n", now.identity))?;
        } else {
            remove_file(&files.staged)?;
        }
        let (Some(sequence), Some(first)) = (&sequence, &now.first) else {
            return remove_file(&files.not_applied);
        };
        // git exits with 1 for a step that conflicts or turns out empty. A step it got to apply
        // may also have left its changes staged (signing failed) or committed (a revert that
        // was cancelled, which has no `REVERT_HEAD`).
        let refused = !succeeded
            && exit != Some(1)
            && !named
            && list_conflicts(runner)?.is_empty()
            && (sequence.options.no_commit || self.staged || index_is_clean(runner)?)
            && !committed
            && !(moved_on && head_reverts_first(runner, &now)?);
        if refused {
            std::fs::write(&files.not_applied, format!("{}\n{first}\n", now.identity))?;
        } else {
            remove_file(&files.not_applied)?;
        }
        Ok(())
    }

    /// What the command did, or its failure after the marks were seen to.
    pub(crate) fn finish(
        &self,
        runner: &GitRunner,
        result: Result<RemoteResult>,
    ) -> Result<OperationResult> {
        match result {
            Ok(result) => self.after(runner, result),
            Err(e) => {
                // The error of the command is the one to report.
                let _ = self.remember(runner, None);
                Err(e)
            }
        }
    }

    /// What `result` of a command means.
    fn after(&self, runner: &GitRunner, result: RemoteResult) -> Result<OperationResult> {
        self.remember(runner, Some(&result))?;
        let state = operation_state(runner)?;
        let conflicts = !list_conflicts(runner)?.is_empty();
        // git stops with an error where `rerere.autoupdate` solved every conflict.
        let solved_for_us =
            !result.success() && state.as_ref().is_some_and(|s| !s.not_applied) && {
                let before: Vec<&[u8]> = self.resolved.split(|&b| b == 0).collect();
                resolved(runner)?
                    .split(|&b| b == 0)
                    .any(|record| !before.contains(&record))
            };
        let outcome = if !result.success() && self.busy {
            Outcome::Failed
        } else if conflicts {
            Outcome::Conflicts
        } else if state.as_ref().is_some_and(|s| s.empty) {
            Outcome::Empty
        } else if !result.success() && !solved_for_us {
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
        let files = markers(runner)?;
        // What a finished rebase left would be taken for the message of the next commit.
        if state.is_none() && !merge_squash(&files) {
            remove_file(&files.squash_msg)?;
        }
        let rebasing = files.rebase_merge.is_dir() || files.rebase_apply.is_dir();
        Ok(OperationResult {
            result,
            outcome,
            state,
            head_changed: head_id(runner)? != self.head,
            squash: !rebasing && merge_squash(&files),
            pending_autostash: pending_autostash(runner)?,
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
    not_applied: bool,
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
    // The first entry was dealt with, unless git refused to start it.
    for short in sequence.commits.iter().skip(usize::from(!not_applied)) {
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

/// `--continue` takes it that the first step of the list was dealt with and leaves it out. For a
/// step git refused to start, the line is put there twice: one is left out, the other one runs.
fn continue_not_applied(
    runner: &GitRunner,
    operation: Operation,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let args = [operation.name(), "--continue"];
    // With staged changes git refuses before it gets to the list.
    if !index_is_clean(runner)? {
        return run_shown(runner, &args, context, on_event);
    }
    let todo = markers(runner)?.sequencer.join("todo");
    let original = std::fs::read(&todo)?;
    let first = original
        .split_inclusive(|&b| b == b'\n')
        .next()
        .unwrap_or_default();
    let doubled = [first, &original].concat();
    std::fs::write(&todo, &doubled)?;
    let result = run_shown(runner, &args, context, on_event);
    // git did not touch the list.
    if std::fs::read(&todo).is_ok_and(|now| now == doubled) {
        std::fs::write(&todo, &original)?;
    }
    result
}

/// Continues the operation in progress after its conflicts were resolved (or after an `edit`,
/// `break` or failed step of a rebase). `operation` must be what [`operation_state`] reports.
///
/// Stops at the next conflict with [`Outcome::Conflicts`], and right away if files are still
/// unmerged. A step that was [not applied](OperationState::not_applied) is run again, and so is
/// the step of an [interrupted](OperationState::interrupted) rebase; one that left its whole
/// result staged is committed here, with its author and message, and an `edit` then stops
/// ([`Outcome::Stopped`], [`OperationState::editing`]). Where that step must not run by itself
/// (half a checkout, staged changes that are not its result, or that this git cannot tell to be
/// its result), the call is refused with the reason, which names the commit; nothing is changed
/// then.
///
/// Refused too, as [`skip_operation`] is, where HEAD is no longer the operation's: git itself would
/// go on there and change what is checked out. A rebase works on a detached HEAD, so not on a
/// branch, nor where HEAD was checked out elsewhere since (as its reflog tells; commits, amends
/// and resets made at a stop are kept). A cut off `squash` or `fixup` needs HEAD to be the commit
/// it melds into. A series of picks or reverts not after another branch was checked out. A
/// [message](ContinueOptions::message) is refused for a commit that more `squash` or `fixup`
/// steps go into, as git would drop it.
pub fn continue_operation(
    runner: &GitRunner,
    operation: Operation,
    options: &ContinueOptions,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    let state = expect(runner, operation)?;
    if state.unstarted {
        return Err(invalid("the rebase never started, abort it"));
    }
    if operation == Operation::Am {
        if options.message.is_some() {
            return Err(invalid("git am takes the message of the patch"));
        }
        if state.staged_before {
            return Err(invalid(
                "no patch was applied, because changes were staged: continuing would commit \
                 them as the first patch. Abort, which keeps them",
            ));
        }
        return resume_am(runner, "--continue", context, &mut on_event);
    }
    let cut = find_cut(runner, operation)?;
    in_place(runner, operation, cut.as_ref())?;
    if options.message.is_some()
        && operation == Operation::Rebase
        && interrupted::melding_on(&markers(runner)?.rebase_merge)
    {
        return Err(invalid(
            "a message given now would be lost: more `squash` or `fixup` steps go into this \
             commit and make its message anew. Continue without one",
        ));
    }
    if let Some((_, cut)) = &cut
        && let Some(why) = cut.refusal()
    {
        return Err(invalid(why.to_owned()));
    }
    let before = Before::resume(runner)?;
    let mut quiet = no_editor(runner);
    let name = operation.name();

    if state.no_commit {
        if options.message.is_some() {
            return Err(invalid("nothing is committed with --no-commit"));
        }
        let skipped = state.not_applied;
        let result = continue_without_commit(&quiet, operation, skipped, context, &mut on_event);
        return before.finish(runner, result);
    }
    if state.not_applied {
        if options.message.is_some() {
            return Err(invalid(NOTHING_TO_COMMIT));
        }
        let result = continue_not_applied(&quiet, operation, context, &mut on_event);
        return before.finish(runner, result);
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
        let committer = match operation {
            Operation::Rebase => quiet
                .clone()
                .with_env("GIT_REFLOG_ACTION", interrupted::CONTINUE_ACTION),
            _ => quiet.clone(),
        };
        let committed = run_shown(&committer, &args, context, &mut on_event);
        let _ = std::fs::remove_file(&message_file);
        let committed = match committed {
            Ok(committed) if committed.success() => committed,
            failed => return before.finish(runner, failed),
        };
        // A single pick or revert is over with the commit.
        return match operation_state(runner)? {
            Some(s) if s.operation == operation => {
                let args = [name, "--continue"];
                let result = run_shown(&quiet, &args, context, &mut on_event).map(|mut result| {
                    result.output_log.insert_str(0, &committed.output_log);
                    result
                });
                before.finish(runner, result)
            }
            _ => before.finish(runner, Ok(committed)),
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
    // A step that runs again looks at HEAD itself.
    let rerun = cut
        .as_ref()
        .is_some_and(|(_, c)| c.kind == interrupted::Kind::Rerun);
    let settled = if rerun {
        None
    } else {
        Some(rebase::settle_message(runner, false)?)
    };
    let mut output = String::new();
    if let Some((dir, cut)) = &cut {
        let message = options.message.as_ref().map(|_| message_file.as_path());
        if let interrupted::Next::Commit(commit) =
            interrupted::before_continue(runner, dir, cut, message)?
        {
            let mut committer = quiet.clone();
            for (name, value) in commit.env {
                committer = committer.with_env(name, value);
            }
            let result = run_shown(&committer, &commit.args, context, &mut on_event);
            // The message went into this commit.
            let _ = std::fs::remove_file(&message_file);
            args = vec![name, "--continue"];
            let stops = match &result {
                Ok(done) if done.success() => interrupted::committed(runner, dir, cut)?,
                _ => true,
            };
            if stops {
                if let Some(settled) = settled {
                    settled.undo_unless_done()?;
                }
                return before.finish(runner, result);
            }
            output = result?.output_log;
        }
    }
    let result = run_shown(&quiet, &args, context, &mut on_event).map(|mut result| {
        result.output_log.insert_str(0, &output);
        result
    });
    let _ = std::fs::remove_file(&message_file);
    if let Some(settled) = settled {
        settled.undo_unless_done()?;
    }
    before.finish(runner, result)
}

/// `rebase-merge` and its step that was cut off, see [`interrupted`].
fn find_cut(
    runner: &GitRunner,
    operation: Operation,
) -> Result<Option<(PathBuf, interrupted::Cut)>> {
    if operation != Operation::Rebase {
        return Ok(None);
    }
    let dir = markers(runner)?.rebase_merge;
    if !dir.is_dir() {
        return Ok(None);
    }
    Ok(interrupted::find(runner, &dir)?.map(|cut| (dir, cut)))
}

/// The branch HEAD is on.
fn attached_to(runner: &GitRunner) -> Result<Option<String>> {
    let out = runner.run(["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    Ok(out
        .success()
        .then(|| out.stdout_lossy().trim_end().to_owned()))
}

/// Refuses to go on where HEAD is no longer where the operation works. git does not look, and
/// would change whatever is checked out.
fn in_place(
    runner: &GitRunner,
    operation: Operation,
    cut: Option<&(PathBuf, interrupted::Cut)>,
) -> Result<()> {
    let files = markers(runner)?;
    if matches!(operation, Operation::CherryPick | Operation::Revert) {
        // A single pick or revert is over once another branch is checked out.
        let file = files.sequencer.join("head");
        let (Ok(start), Some(first)) = (file.metadata(), state_line(file)) else {
            return Ok(());
        };
        let now = match attached_to(runner)? {
            Some(branch) => branch,
            None => head_line(head_id(runner)?),
        };
        let Some(from) = head_log::switched_from(runner, start.mtime(), &first, &now)? else {
            return Ok(());
        };
        let name = operation.name();
        return Err(invalid(format!(
            "HEAD was switched from '{from}' to '{now}' since the {name} stopped: what is left \
             of it would go there. Check out '{from}' again (`git checkout {from}`), or quit \
             the {name}"
        )));
    }
    if operation == Operation::Am {
        return am_in_place(runner, &files);
    }
    if operation != Operation::Rebase {
        return Ok(());
    }
    let onto = [&files.rebase_merge, &files.rebase_apply]
        .iter()
        .find_map(|dir| state_line(dir.join("onto")))
        .unwrap_or_default();
    let place = head_log::rebase_place(runner, &onto)?;
    let branch = attached_to(runner)?;
    if branch.is_some() || place.as_ref().is_some_and(|p| p.away) {
        let what = match &branch {
            Some(branch) => format!(
                "HEAD is on the branch '{branch}', but a rebase works on a detached HEAD: going \
                 on would change '{branch}'"
            ),
            None => "HEAD was checked out elsewhere since the rebase stopped: going on would \
                     leave behind what the rebase made so far"
                .to_owned(),
        };
        let way = match &place {
            Some(place) => format!(
                "Go back with `git checkout --detach {}`, or abort the rebase",
                place.line
            ),
            None => "Abort the rebase".to_owned(),
        };
        return Err(invalid(format!("{what}. {way}")));
    }
    let Some((dir, cut)) = cut else {
        return Ok(());
    };
    if let Some(why) = interrupted::foreign_target(runner, dir, cut, place.as_ref())? {
        return Err(invalid(why));
    }
    // Without a reflog, at least not on a line the rebase has nothing to do with.
    if place.is_none()
        && cut.builds_on_head()
        && let Some(onto) = state_line(dir.join("onto"))
        && !runner
            .run(["merge-base", "--is-ancestor", &onto, "HEAD"])?
            .success()
    {
        return Err(invalid(
            "HEAD keeps no reflog, so it cannot be told that it is where the rebase left it, \
             and it does not build on the new base: abort the rebase",
        ));
    }
    Ok(())
}

/// [`in_place`] for `git am`: the patches that are left, or the reset of an abort, would go to
/// whatever branch was checked out since.
fn am_in_place(runner: &GitRunner, files: &OperationPaths) -> Result<()> {
    // Written once, when `am` starts.
    let Ok(start) = files.rebase_apply.join("applying").metadata() else {
        return Ok(());
    };
    let first = head_line(rev_id(runner, "ORIG_HEAD")?);
    let now = match attached_to(runner)? {
        Some(branch) => branch,
        None => head_line(head_id(runner)?),
    };
    let Some(from) = head_log::switched_from(runner, start.mtime(), &first, &now)? else {
        return Ok(());
    };
    Err(invalid(format!(
        "HEAD was switched from '{from}' to '{now}' since git am stopped: the patches would go \
         there. Check out '{from}' again (`git checkout {from}`), or quit am"
    )))
}

/// The `git am` side of [`continue_operation`], [`skip_operation`] and [`abort_operation`], as
/// `FormApplyPatch` runs them (`am --3way --continue|--skip|--abort`).
fn resume_am(
    runner: &GitRunner,
    how: &str,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<OperationResult> {
    let files = markers(runner)?;
    am_in_place(runner, &files)?;
    let before = Before::resume(runner)?;
    if how == "--skip" {
        crate::patches::note_skipped(&files.rebase_apply)?;
    }
    let args = ["am", "--3way", how];
    let result = run_shown(&no_editor(runner), &args, context, on_event);
    before.finish(runner, result)
}

/// `git rebase --abort` of a detached HEAD resets whatever is checked out to where the rebase
/// started.
fn abort_keeps_branches(runner: &GitRunner) -> Result<()> {
    let files = markers(runner)?;
    let detached = [&files.rebase_merge, &files.rebase_apply]
        .iter()
        .any(|dir| state_line(dir.join("head-name")).as_deref() == Some("detached HEAD"));
    if detached && let Some(branch) = attached_to(runner)? {
        return Err(invalid(format!(
            "aborting would reset the branch '{branch}' to where the rebase started, which was \
             not on it. Detach HEAD first (`git checkout --detach`), then abort"
        )));
    }
    Ok(())
}

/// Refuses a command that would throw away changes staged before the operation started.
fn protect(state: &OperationState, staged: StagedWork) -> Result<()> {
    if state.staged_before && staged == StagedWork::Protect {
        return Err(invalid(format!(
            "changes were staged before the {} started and would be lost; quit it instead to \
             keep them",
            state.operation.name()
        )));
    }
    Ok(())
}

/// Drops the current commit and goes on (`rebase --skip`, `cherry-pick --skip`,
/// `revert --skip`). A merge has nothing to skip.
///
/// **git throws away the uncommitted changes of the current step**: a rebase resets every
/// tracked file to HEAD; cherry-pick and revert reset the conflicted and staged files. With
/// `--no-commit` that includes what the earlier commits of the sequence staged. Changes
/// [staged before](OperationState::staged_before) the operation need [`StagedWork::Discard`].
///
/// An [interrupted](OperationState::interrupted) rebase skips the commit of the step that was
/// cut off; a step without a commit (`label`, `reset`, ...) cannot be skipped.
///
/// Refused where HEAD is no longer the operation's, as [`continue_operation`] is.
pub fn skip_operation(
    runner: &GitRunner,
    operation: Operation,
    staged: StagedWork,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    if operation == Operation::Merge {
        return Err(invalid("a merge has nothing to skip"));
    }
    let state = expect(runner, operation)?;
    if state.unstarted {
        return Err(invalid("the rebase never started, abort it"));
    }
    protect(&state, staged)?;
    if operation == Operation::Am {
        return resume_am(runner, "--skip", context, &mut on_event);
    }
    let mut before = Before::resume(runner)?;
    before.staged &= staged == StagedWork::Protect;
    let args = [operation.name(), "--skip"];
    let cut = find_cut(runner, operation)?;
    in_place(runner, operation, cut.as_ref())?;
    if let Some((_, cut)) = &cut
        && let Some(why) = cut.skip_refusal()
    {
        return Err(invalid(why));
    }
    // A step that made its commit is not skipped: its message is still to be set.
    let made = cut
        .as_ref()
        .is_some_and(|(_, c)| c.kind == interrupted::Kind::Committed);
    let settled = if made {
        None
    } else {
        Some(rebase::settle_message(runner, true)?)
    };
    let skip = match &cut {
        Some((dir, cut)) => interrupted::before_skip(runner, dir, cut)?,
        None => None,
    };
    let result = run_shown(&no_editor(runner), &args, context, &mut on_event);
    if let Some(skip) = skip {
        skip.undo_unless_done(runner)?;
    }
    if let Some(settled) = settled {
        settled.undo_unless_done()?;
    }
    before.finish(runner, result)
}

/// Gives the operation up and goes back to where it started (`git <operation> --abort`); an
/// autostash is applied again.
///
/// **git discards the changes made while it was stopped** (conflict resolutions; a rebase resets
/// all tracked files). Changes [staged before](OperationState::staged_before) the operation need
/// [`StagedWork::Discard`]. A rebase that [never started](OperationState::unstarted) is only
/// forgotten (`rebase --quit`): index and work tree stay, an autostash goes into the stash list.
/// The log says if the work tree [may be partly changed](OperationState::partly_changed). If
/// HEAD is left detached at a partly rebased commit (git's `apply` backend, started elsewhere),
/// the outcome is [`Outcome::Failed`] and the log says where the branch was. Refused for a
/// rebase of a detached HEAD while a branch is checked out, which git would reset.
pub fn abort_operation(
    runner: &GitRunner,
    operation: Operation,
    staged: StagedWork,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    let state = expect(runner, operation)?;
    // With changes that were staged from the start, `am --abort` only forgets itself.
    if operation == Operation::Am {
        return resume_am(runner, "--abort", context, &mut on_event);
    }
    if !state.unstarted {
        protect(&state, staged)?;
        if operation == Operation::Rebase {
            abort_keeps_branches(runner)?;
        }
    }
    let before = Before::resume(runner)?;
    let mut applied = false;
    if state.unstarted {
        let files = markers(runner)?;
        applied = files.rebase_apply.is_dir();
        for dir in [&files.rebase_merge, &files.rebase_apply] {
            save_rebase_autostash(runner, dir)?;
        }
    }
    let how = if state.unstarted { "--quit" } else { "--abort" };
    let args = [operation.name(), how];
    let result = run_shown(&no_editor(runner), &args, context, &mut on_event);
    let mut done = before.finish(runner, result)?;
    if state.partly_changed {
        done.result.output_log.push_str(PARTLY_CHANGED);
    }
    if applied && let Some(note) = left_detached(runner)? {
        done.result.output_log.push_str(&note);
        done.outcome = Outcome::Failed;
    }
    Ok(done)
}

/// HEAD is detached somewhere else than where the rebase that is gone started (`ORIG_HEAD`).
fn left_detached(runner: &GitRunner) -> Result<Option<String>> {
    if runner.run(["symbolic-ref", "--quiet", "HEAD"])?.success() {
        return Ok(None);
    }
    let (head, original) = (head_id(runner)?, rev_id(runner, "ORIG_HEAD")?);
    Ok(match (head, original) {
        (Some(head), Some(original)) if head != original => Some(format!(
            "The rebase was forgotten, but HEAD is detached at {head}, a partly rebased commit. \
             The branch was not moved: check it out again (HEAD was {original} before).\n"
        )),
        _ => None,
    })
}

/// Ends a merge, cherry-pick, revert or `am` and leaves index, work tree and HEAD as they are
/// (`git <operation> --quit`): what was applied or staged stays, conflicts included, and the
/// commits still to come are forgotten. The prepared message stays for the commit dialog, the
/// autostash of a merge goes into the stash list.
pub fn quit_operation(
    runner: &GitRunner,
    operation: Operation,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<OperationResult> {
    if operation == Operation::Rebase {
        return Err(invalid("a rebase cannot be left as it is"));
    }
    expect(runner, operation)?;
    let mut before = Before::resume(runner)?;
    before.staged = false;
    if operation == Operation::Merge {
        save_merge_autostash(runner)?;
    }
    let result = quit_sequence(&no_editor(runner), operation, context, &mut on_event);
    before.finish(runner, result)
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
