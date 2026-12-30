//! Remotes: list them, fetch, pull, push, and count how far a branch is ahead of another.
//!
//! Port of `Commands.Push/PushAll/PushMultiple/PushTag/DeleteRemoteBranches`,
//! `GitModule.FetchCmd/PullCmd` and the process handling of `FormRemoteProcess`.
//!
//! [`fetch`], [`pull`] and [`push`] block until git is done; run them on a thread of their own.
//! They report [`ProgressEvent`]s to a callback, **on the calling thread**, and can be stopped
//! through [`RemoteContext::cancel`]. A git that ran and failed is **not** an `Err`: see
//! [`RemoteResult::success`] and show [`RemoteResult::output_log`].
//!
//! git runs in a session of its own, so that cancelling also ends the ssh and helper processes
//! it started, and so that nothing can prompt on a terminal behind the application's back.
//!
//! Passwords in URLs are replaced by `***` in everything that is reported: events, questions,
//! the log and the pushed refs. That also goes for the form ssh shows, `user:password@host`,
//! which is why the URLs of the remotes are read before git runs.
//!
//! What differs from GE:
//!
//! * A merging pull passes `--no-rebase --ff`, and a fast-forward-only pull `--ff-only
//!   --no-rebase`: `pull.rebase` and `pull.ff` must not overrule the choice made in the dialog,
//!   and git refuses to guess for diverged branches.
//! * Pushes pass `--porcelain`, to know which refs were rejected (GE searches the text).
//! * Auto stash is git's `--autostash`, not a separate `git stash`.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::askpass::{Listener, Prompt, UserAskpass};
use crate::clone::url_decode;
use crate::command_log::Logged;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::progress::{ProgressEvent, ProgressParser};
use crate::refs::head_branch;
use crate::runner::{CancelToken, GitRunner};
use crate::sequencer::rev_id;

/// How often a running operation looks at its [`CancelToken`].
const POLL: Duration = Duration::from_millis(20);
/// Time git gets to remove its lock files after `SIGTERM`, before `SIGKILL`.
const KILL_GRACE: Duration = Duration::from_secs(1);
/// git exited but something it started (an ssh connection master) keeps its output open: how
/// long silence, and how long at all, to wait for the rest.
const LINGER_QUIET: Duration = Duration::from_millis(500);
const LINGER_MAX: Duration = Duration::from_secs(2);
/// Output kept in [`RemoteResult::output_log`].
const MAX_LOG: usize = 4 << 20;
/// The name under which [`Secrets`] lets git rewrite a URL that is not a remote's.
const PROBE_REMOTE: &str = "gitextrust-url";
/// The bytes of a user name that OpenSSH shows in some of its password prompts (`%.30s`).
const SSH_PROMPT_USER: usize = 30;
/// A shorter password is only hidden where an `@` follows it: `user:pw` alone may well be
/// ordinary text.
const MIN_BARE_PASSWORD: usize = 3;

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

unsafe extern "C" {
    safe fn kill(pid: i32, signal: i32) -> i32;
    safe fn setsid() -> i32;
}

/// A configured remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// `origin`.
    pub name: String,
    /// Where it fetches from, after `url.*.insteadOf`. Empty if it has no URL.
    pub fetch_url: String,
    /// Where it pushes to (the first, if it has several).
    pub push_url: String,
}

/// How an operation talks to the outside. The default asks no questions: git's credential
/// helpers and ssh-agent still work, anything else fails.
#[derive(Debug, Clone, Default)]
pub struct RemoteContext {
    /// The program git and ssh ask for passwords, usually
    /// [`askpass::current_program`](crate::askpass::current_program). It must call
    /// [`askpass::run_helper`](crate::askpass::run_helper). Questions arrive as
    /// [`ProgressEvent::Prompt`]. It only stands in where the user has no helper of their own
    /// (see [`askpass`](crate::askpass)). `None` changes nothing.
    pub askpass: Option<PathBuf>,
    /// Stops the operation: git and its children are killed and the result is
    /// [`GitError::Cancelled`]. A cancelled token stays cancelled: use a new one per operation.
    pub cancel: CancelToken,
}

/// Which remotes [`fetch`] reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FetchRemote {
    /// `--all`.
    #[default]
    All,
    /// One remote, by name (or URL).
    Named(String),
}

/// Which tags a fetch brings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TagMode {
    /// Those on fetched commits (git's default).
    #[default]
    Default,
    /// `--tags`.
    All,
    /// `--no-tags`.
    None,
}

/// Options of [`fetch`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FetchOptions {
    /// Which remotes.
    pub remote: FetchRemote,
    /// Remove remote-tracking branches that are gone. As GE this is `--prune --force`, which
    /// also lets the fetch overwrite moved tags.
    pub prune: bool,
    /// `--prune-tags` too: remove local tags that are gone from the remote. git ignores it
    /// with a refspec, and GE offers it together with [`TagMode::All`].
    pub prune_tags: bool,
    /// Tags.
    pub tags: TagMode,
    /// A refspec for a single remote, passed as is (GE: `+branch` or
    /// `+branch:refs/heads/local`).
    pub refspec: Option<String>,
}

/// What [`pull`] does with the fetched commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullMode {
    /// Fast-forward, or else a merge commit.
    #[default]
    Merge,
    /// Replay the local commits on top.
    Rebase,
    /// Fail if the branches diverged.
    FastForwardOnly,
    /// Only fetch.
    FetchOnly,
}

/// Options of [`pull`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullOptions {
    /// The remote's name (or URL).
    pub remote: String,
    /// The branch on the remote; `None` leaves it to the upstream configuration.
    pub branch: Option<String>,
    /// Merge, rebase, fast-forward only or just fetch.
    pub mode: PullMode,
    /// Stash uncommitted changes and apply them again (`--autostash`). If applying them
    /// conflicts, git says so, keeps the stash entry and still succeeds: read the status.
    pub autostash: bool,
    /// As [`FetchOptions::prune`].
    pub prune: bool,
    /// As [`FetchOptions::prune_tags`].
    pub prune_tags: bool,
    /// As [`FetchOptions::tags`].
    pub tags: TagMode,
}

/// Whether a push may rewrite the remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForceMode {
    /// Fast-forwards only.
    #[default]
    None,
    /// `--force-with-lease`: overwrite, if the remote is still where the remote-tracking branch
    /// says it is.
    WithLease,
    /// `-f`.
    Force,
}

/// What a push does about submodules, as the push dialog offers it ("Recursive submodules").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecurseSubmodules {
    /// No option is passed, as GE does: git's `push.recurseSubmodules` applies.
    #[default]
    None,
    /// `--recurse-submodules=check`: refuse while a submodule commit that is needed is on no
    /// remote.
    Check,
    /// `--recurse-submodules=on-demand`: push those submodules first.
    OnDemand,
}

/// Options of [`push`]. With no refspecs, deletions, `all` or `tags`, git pushes what
/// `push.default` says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PushOptions {
    /// The remote's name (or URL).
    pub remote: String,
    /// `(local, remote)` pairs. `local` is a branch or any revision, `remote` a branch name or
    /// a full ref (`refs/tags/v1`); an empty `remote` means the same name. A `+` before `local`
    /// forces that one ref.
    pub refspecs: Vec<(String, String)>,
    /// `-u`: make the pushed branches track the remote ones.
    pub set_upstream: bool,
    /// Force mode.
    pub force: ForceMode,
    /// What [`ForceMode::WithLease`] expects the remote branch of the one refspec to be at,
    /// `Some(None)` if it must not exist. `None` leaves it to git, which goes by the
    /// remote-tracking branch as it is then: a fetch meanwhile makes that worthless.
    pub lease: Option<Option<ObjectId>>,
    /// All tags too.
    pub tags: bool,
    /// All branches. git refuses it together with `refspecs`, `tags` or `delete`.
    pub all: bool,
    /// Branches to delete on the remote, by their name there (`topic`, not `origin/topic`).
    pub delete: Vec<String>,
    /// Submodules.
    pub recurse_submodules: RecurseSubmodules,
}

/// A finished fetch, pull or push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteResult {
    /// git's exit code, `None` if a signal ended it.
    pub exit: Option<i32>,
    /// Everything git, ssh, the hooks and the server printed, without transient progress.
    pub output_log: String,
}

impl RemoteResult {
    /// git exited with status 0.
    pub fn success(&self) -> bool {
        self.exit == Some(0)
    }
}

/// A finished [`push`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushResult {
    /// Exit code and output.
    pub result: RemoteResult,
    /// What happened to each ref; empty if the push failed before the remote answered.
    pub refs: Vec<PushedRef>,
}

impl PushResult {
    /// git exited with status 0.
    pub fn success(&self) -> bool {
        self.result.success()
    }

    /// The refs the remote did not take.
    pub fn rejected(&self) -> impl Iterator<Item = &PushedRef> {
        self.refs
            .iter()
            .filter(|r| matches!(r.status, PushStatus::Rejected(_)))
    }

    /// A ref was rejected because the remote has commits the local one lacks. GE then offers
    /// to pull first or to force with lease.
    pub fn is_non_fast_forward(&self) -> bool {
        self.refs.iter().any(|r| {
            matches!(
                r.status,
                PushStatus::Rejected(RejectReason::NonFastForward | RejectReason::FetchFirst)
            )
        })
    }
}

/// One ref line of `git push --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushedRef {
    /// What happened.
    pub status: PushStatus,
    /// The pushed ref or commit; `None` for a deletion.
    pub local: Option<String>,
    /// The ref on the remote, e.g. `refs/heads/main`.
    pub remote: String,
    /// `abc1234..def5678`, `[new branch]`, `[rejected]`, ...
    pub summary: String,
    /// git's explanation in parentheses, e.g. `non-fast-forward`.
    pub reason: Option<String>,
}

/// The flag of a [`PushedRef`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushStatus {
    /// Updated.
    FastForward,
    /// Overwritten.
    Forced,
    /// Created.
    New,
    /// Deleted.
    Deleted,
    /// Nothing to do.
    UpToDate,
    /// Not updated.
    Rejected(RejectReason),
}

/// Why a ref was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// The local ref is behind the remote one.
    NonFastForward,
    /// The remote has commits that were never fetched.
    FetchFirst,
    /// Force with lease: the remote moved since the last fetch.
    StaleInfo,
    /// The tag exists.
    AlreadyExists,
    /// A ref that does not point to a commit needs force.
    NeedsForce,
    /// The server or one of its hooks refused.
    Remote,
    /// Anything else, see [`PushedRef::reason`].
    Other,
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

/// Rejects what git would read as an option.
fn argument<'a>(value: &'a str, what: &str) -> Result<&'a str> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('-') {
        return Err(invalid(format!("'{value}' is not a valid {what}")));
    }
    Ok(value)
}

/// The configured remotes, sorted by name (`git remote -v`).
pub fn list_remotes(runner: &GitRunner) -> Result<Vec<Remote>> {
    let out = runner.run_ok(["remote", "-v"])?;
    Ok(parse_remotes(&out.stdout_lossy()))
}

fn parse_remotes(text: &str) -> Vec<Remote> {
    let mut remotes: Vec<Remote> = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        // `url (fetch)`, with ` [blob:none]` after it for a partial clone.
        let (url, kind) = rest.rsplit_once(" (").unwrap_or((rest, ""));
        if remotes.last().is_none_or(|r| r.name != name) {
            remotes.push(Remote {
                name: name.to_owned(),
                fetch_url: String::new(),
                push_url: String::new(),
            });
        }
        let Some(remote) = remotes.last_mut() else {
            continue;
        };
        if kind.starts_with("fetch)") {
            remote.fetch_url = url.to_owned();
        } else if kind.starts_with("push)") && remote.push_url.is_empty() {
            remote.push_url = url.to_owned();
        }
    }
    remotes
}

/// How many commits `local` has that `upstream` lacks, and the other way round
/// (`rev-list --left-right --count local...upstream`).
pub fn ahead_behind(runner: &GitRunner, local: &str, upstream: &str) -> Result<(u32, u32)> {
    let range = format!("{local}...{upstream}");
    let out = runner.run_ok([
        "rev-list",
        "--left-right",
        "--count",
        "--end-of-options",
        &range,
        "--",
    ])?;
    let text = out.stdout_lossy();
    let mut counts = text.split_whitespace().map(str::parse::<u32>);
    match (counts.next(), counts.next()) {
        (Some(Ok(ahead)), Some(Ok(behind))) => Ok((ahead, behind)),
        _ => Err(GitError::Parse(format!("rev-list --count: {text}"))),
    }
}

/// `GitRefName.GetFullBranchName`: `main` is `refs/heads/main`; full refs and commit ids stay.
fn full_branch_name(branch: &str) -> String {
    let branch = branch.trim();
    let is_id = ObjectId::from_hex(branch.as_bytes()).is_some();
    if branch.is_empty() || branch.starts_with("refs/") || is_id {
        branch.to_owned()
    } else {
        format!("refs/heads/{branch}")
    }
}

/// `GitModule.FormatBranchName`: the full name of a local branch, anything else unchanged.
fn format_branch_name(runner: &GitRunner, name: &str) -> Result<String> {
    let full = full_branch_name(name);
    let spec = format!("{full}^{{commit}}");
    let out = runner.run([
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &spec,
    ])?;
    Ok(if out.success() { full } else { name.to_owned() })
}

/// `branch` of the remote `remote` as a fetch is to name it: in full where a tag has the name
/// too, as git reads a name of the remote as a tag before a branch. The tags fetched here and the
/// tracking branch stand for what the remote has.
fn remote_branch_name(runner: &GitRunner, remote: &str, branch: &str) -> Result<String> {
    let has = |full: String| -> Result<bool> {
        let args = ["show-ref", "--verify", "--quiet", &full];
        Ok(runner.run(args)?.success())
    };
    let shadowed = !branch.starts_with("refs/")
        && has(format!("refs/tags/{branch}"))?
        && has(format!("refs/remotes/{remote}/{branch}"))?;
    Ok(if shadowed {
        format!("refs/heads/{branch}")
    } else {
        branch.to_owned()
    })
}

/// `GitModule.GetFetchOptions`: fetch in parallel unless the user configured how.
fn parallel_args(runner: &GitRunner) -> Result<Vec<String>> {
    let out = runner.run([
        "config",
        "--get-regexp",
        r"^(fetch\.parallel|submodule\.fetchjobs)$",
    ])?;
    let set = out.stdout_lossy();
    let mut args = Vec::new();
    for key in ["fetch.parallel", "submodule.fetchjobs"] {
        let configured = set.lines().any(|line| {
            line.split_once(' ')
                .is_some_and(|(k, v)| k == key && !v.trim().is_empty())
        });
        if !configured {
            args.push("-c".to_owned());
            args.push(format!("{key}=0"));
        }
    }
    Ok(args)
}

fn push_tag_and_prune(args: &mut Vec<String>, tags: TagMode, prune: bool, prune_tags: bool) {
    match tags {
        TagMode::Default => {}
        TagMode::All => args.push("--tags".into()),
        TagMode::None => args.push("--no-tags".into()),
    }
    if prune || prune_tags {
        args.extend(["--prune".into(), "--force".into()]);
    }
    if prune_tags {
        args.push("--prune-tags".into());
    }
}

/// `GitModule.FetchCmd` without its `-c` options. `source` is a remote or `--all`.
fn fetch_args(
    source: &str,
    refspec: Option<&str>,
    tags: TagMode,
    prune: bool,
    prune_tags: bool,
) -> Vec<String> {
    let mut args = vec!["fetch".to_owned(), "--progress".to_owned(), source.into()];
    args.extend(refspec.map(str::to_owned));
    push_tag_and_prune(&mut args, tags, prune, prune_tags);
    args
}

/// `GitModule.PullCmd` without its `-c` options. `branch` is already formatted.
fn pull_args(options: &PullOptions, remote: &str, branch: Option<&str>) -> Vec<String> {
    let flags: &[&str] = match options.mode {
        PullMode::Merge | PullMode::FetchOnly => &["--no-rebase", "--ff"],
        PullMode::Rebase => &["--rebase"],
        PullMode::FastForwardOnly => &["--ff-only", "--no-rebase"],
    };
    let mut args = vec!["pull".to_owned()];
    args.extend(flags.iter().map(|&f| f.to_owned()));
    if options.autostash {
        args.push("--autostash".into());
    }
    args.push("--progress".into());
    args.push(remote.into());
    args.extend(branch.map(|b| format!("+{b}")));
    push_tag_and_prune(&mut args, options.tags, options.prune, options.prune_tags);
    args
}

/// `Commands.Push`, `PushAll`, `PushMultiple` and `DeleteRemoteBranches` in one. The local
/// names are already formatted.
fn push_args(options: &PushOptions, remote: &str) -> Result<Vec<String>> {
    let mut args = vec!["push".to_owned()];
    match options.force {
        ForceMode::None => {}
        ForceMode::WithLease => args.push(match (&options.lease, options.refspecs.as_slice()) {
            (Some(expected), [(_, to)]) if !full_branch_name(to).is_empty() => {
                let expected = expected.map(|id| id.to_hex()).unwrap_or_default();
                format!("--force-with-lease={}:{expected}", full_branch_name(to))
            }
            _ => "--force-with-lease".into(),
        }),
        ForceMode::Force => args.push("-f".into()),
    }
    if options.set_upstream {
        args.push("-u".into());
    }
    match options.recurse_submodules {
        RecurseSubmodules::None => {}
        RecurseSubmodules::Check => args.push("--recurse-submodules=check".into()),
        RecurseSubmodules::OnDemand => args.push("--recurse-submodules=on-demand".into()),
    }
    args.push("--progress".into());
    if options.all {
        args.push("--all".into());
    }
    args.push(remote.into());
    if options.tags {
        args.push("--tags".into());
    }
    // A colon would turn a name into another refspec (`:` alone pushes all matching branches).
    let name = |value: &str| -> Result<()> {
        if value.contains(':') || value.trim_start().starts_with('-') {
            return Err(invalid(format!("'{value}' is not a valid branch name")));
        }
        Ok(())
    };
    for (local, to) in &options.refspecs {
        name(local)?;
        name(to)?;
        let (force, local) = match local.trim().strip_prefix('+') {
            Some(local) => ("+", local),
            None => ("", local.trim()),
        };
        let to = full_branch_name(to);
        args.push(match (local, to.as_str()) {
            ("", "") => return Err(invalid("nothing to push")),
            (local, "") => format!("{force}{local}"),
            ("", to) => format!("{force}HEAD:{to}"),
            (local, to) => format!("{force}{local}:{to}"),
        });
    }
    for branch in &options.delete {
        name(branch)?;
        let full = full_branch_name(branch);
        if full.is_empty() {
            return Err(invalid("no branch to delete"));
        }
        args.push(format!(":{full}"));
    }
    Ok(args)
}

/// Fetches from one remote or all of them.
pub fn fetch(
    runner: &GitRunner,
    options: &FetchOptions,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let source = match &options.remote {
        FetchRemote::All => "--all",
        FetchRemote::Named(name) => argument(name, "remote")?,
    };
    let refspec = match &options.refspec {
        Some(spec) => {
            let spec = argument(spec, "refspec")?;
            let (force, spec) = match spec.strip_prefix('+') {
                Some(spec) => ("+", spec),
                None => ("", spec),
            };
            let (from, to) = spec.split_at(spec.find(':').unwrap_or(spec.len()));
            let from = match &options.remote {
                FetchRemote::Named(remote) => remote_branch_name(runner, remote, from)?,
                FetchRemote::All => from.to_owned(),
            };
            Some(format!("{force}{from}{to}"))
        }
        None => None,
    };
    let mut args = parallel_args(runner)?;
    args.extend(fetch_args(
        source,
        refspec.as_deref(),
        options.tags,
        options.prune,
        options.prune_tags,
    ));
    let target = (options.remote != FetchRemote::All).then_some(source);
    let secrets = Secrets::of_repository(runner, target);
    Ok(run(runner, &args, context, &secrets, on_event)?.0)
}

/// Fetches and then merges, rebases or fast-forwards the current branch. A pull that stops in
/// a conflict fails; read the status.
pub fn pull(
    runner: &GitRunner,
    options: &PullOptions,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let remote = argument(&options.remote, "remote")?;
    let branch = match &options.branch {
        // GE removes spaces and a leading `+` before it adds its own.
        Some(branch) => {
            let branch = branch.replace(' ', "");
            let branch = argument(branch.trim_start_matches('+'), "branch")?;
            let branch = format_branch_name(runner, branch)?;
            Some(remote_branch_name(runner, remote, &branch)?)
        }
        None => None,
    };
    if options.mode == PullMode::FetchOnly {
        let fetch_options = FetchOptions {
            remote: FetchRemote::Named(remote.to_owned()),
            prune: options.prune,
            prune_tags: options.prune_tags,
            tags: options.tags,
            refspec: branch.map(|b| format!("+{b}")),
        };
        return fetch(runner, &fetch_options, context, on_event);
    }
    let mut args = parallel_args(runner)?;
    if options.mode == PullMode::Rebase {
        // As for `rebase`: the `apply` backend cannot be aborted after a cancel.
        args.extend(["-c".to_owned(), "rebase.backend=merge".to_owned()]);
    }
    args.extend(pull_args(options, remote, branch.as_deref()));
    let secrets = Secrets::of_repository(runner, Some(remote));
    Ok(run(runner, &args, context, &secrets, on_event)?.0)
}

/// Whether the [`pull`] from `remote` that ended with `result` found the branch it should merge
/// gone on the remote; GE then offers `git remote prune` (`FormPull.IsRefRemoved`).
///
/// git says so in the user's language, so this goes by what it fetched: other refs arrived from
/// the remote of the checked-out branch, but none of them to be merged.
pub fn upstream_was_removed(runner: &GitRunner, remote: &str, result: &RemoteResult) -> bool {
    let check = || -> Result<bool> {
        let Some(branch) = head_branch(runner)? else {
            return Ok(false);
        };
        let of_branch = |key: &str| -> Result<String> {
            let out = runner.run(["config", "--get", &format!("branch.{branch}.{key}")])?;
            Ok(out.stdout_lossy().trim().to_owned())
        };
        if of_branch("remote")? != remote || of_branch("merge")?.is_empty() {
            return Ok(false);
        }
        let path = git_paths(runner, &["FETCH_HEAD"])?
            .pop()
            .unwrap_or_default();
        let fetched = std::fs::read(path)?;
        let mut lines = fetched.split(|&b| b == b'\n').filter(|l| !l.is_empty());
        let for_merge = |line: &[u8]| {
            let mut fields = line.split(|&b| b == b'\t');
            fields.nth(1) != Some(b"not-for-merge")
        };
        Ok(lines.next().is_some_and(|first| !for_merge(first)) && lines.all(|l| !for_merge(l)))
    };
    result.exit == Some(1) && check().unwrap_or(false)
}

/// Pushes. Rejected refs are in [`PushResult::refs`].
pub fn push(
    runner: &GitRunner,
    options: &PushOptions,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    let remote = argument(&options.remote, "remote")?;
    let mut options = options.clone();
    for (local, _) in &mut options.refspecs {
        let (force, name) = match local.strip_prefix('+') {
            Some(name) => ("+", name),
            None => ("", local.as_str()),
        };
        if !name.is_empty() && !name.starts_with('-') && !name.contains(':') {
            *local = format!("{force}{}", format_branch_name(runner, name)?);
        }
    }
    let mut args = push_args(&options, remote)?;
    args.insert(1, "--porcelain".into());
    run_push(runner, &args, remote, context, on_event)
}

/// Run a `git push --porcelain` to `destination` and read its ref lines.
fn run_push(
    runner: &GitRunner,
    args: &[String],
    destination: &str,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    let mut args = args.to_vec();
    // With `only` git pushes the submodules, leaves out every ref asked for and still exits 0.
    // `check` pushes them, and refuses while a submodule commit they need is on no remote.
    // (git cannot push those on demand here: it hands the refspecs to the submodule.)
    let configured = runner.run(["config", "--get", "push.recurseSubmodules"])?;
    let chosen = args.iter().any(|a| a.starts_with("--recurse-submodules="));
    if !chosen && configured.stdout_lossy().trim() == "only" {
        let at = args.iter().position(|a| a == "push").map_or(0, |at| at + 1);
        args.insert(at, "--recurse-submodules=check".into());
    }
    let secrets = Secrets::of_repository(runner, Some(destination));
    let (result, stdout) = run(runner, &args, context, &secrets, on_event)?;
    let mut refs = parse_push_porcelain(&String::from_utf8_lossy(&stdout));
    for pushed in &mut refs {
        // What the server says.
        secrets.hide(&mut pushed.summary);
        if let Some(reason) = &mut pushed.reason {
            secrets.hide(reason);
        }
    }
    Ok(PushResult { result, refs })
}

/// A branch of a remote, as `git ls-remote` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHead {
    /// Without `refs/heads/`.
    pub name: String,
    /// The commit it points to.
    pub id: ObjectId,
}

/// One branch of [`push_branches`], by names without `refs/heads/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchPush {
    /// The local branch `from` onto `to` there, fast-forward only.
    Update { from: String, to: String },
    /// The same, but overwriting `to` if it still is `expected` (`None`: not there).
    Overwrite {
        from: String,
        to: String,
        expected: Option<ObjectId>,
    },
    /// Delete `branch` there, if it still is `expected`.
    Delete { branch: String, expected: ObjectId },
}

impl BranchPush {
    /// The branch on the remote.
    pub fn destination(&self) -> &str {
        match self {
            Self::Update { to, .. } | Self::Overwrite { to, .. } => to,
            Self::Delete { branch, .. } => branch,
        }
    }
}

/// The branches on `destination`, a remote's name or a URL or path, as the remote says they
/// are now. It is asked where a push would go: a remote with a push URL of its own is asked at
/// that one.
///
/// A git that fails is [`GitError::Failed`] with what it printed.
pub fn push_destination_heads(
    runner: &GitRunner,
    destination: &str,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<Vec<RemoteHead>> {
    let destination = argument(destination, "remote")?;
    // Fails for a URL, which is no remote's name.
    let url = |push: &[&str]| -> Result<Option<String>> {
        let args = ["remote", "get-url"].iter().chain(push);
        let out = runner.run(args.chain([&destination]))?;
        Ok(out
            .success()
            .then(|| out.stdout_lossy().lines().next().map(str::to_owned))
            .flatten())
    };
    // By its name where that is the same, for what the remote has configured beside the URL.
    let source = match (url(&[])?, url(&["--push"])?) {
        (Some(fetch), Some(push)) if fetch != push => push,
        _ => destination.to_owned(),
    };
    let args = ["ls-remote", "--heads", "--", &source];
    let secrets = Secrets::of_repository(runner, Some(destination));
    let (result, stdout) = run(runner, &args, context, &secrets, on_event)?;
    if !result.success() {
        return Err(GitError::Failed {
            args: "ls-remote --heads".into(),
            code: result.exit,
            stderr: result.output_log.trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once("\trefs/heads/")?;
            Some(RemoteHead {
                name: name.to_owned(),
                id: ObjectId::from_hex(id.as_bytes())?,
            })
        })
        .collect())
}

/// Pushes exactly `branches` to `destination`, in one command: the refs are written in full,
/// and neither `push.default`, `push.followTags`, `remote.<name>.push` nor a mirror remote adds
/// others. A branch the remote refuses does not hold back the rest.
pub fn push_branches(
    runner: &GitRunner,
    destination: &str,
    branches: &[BranchPush],
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    let destination = argument(destination, "remote")?;
    // Without refspecs git would push what `push.default` says.
    if branches.is_empty() {
        return Err(invalid("nothing to push"));
    }
    for branch in branches {
        // The name may be typed, and a `:` or `*` would make another refspec of it.
        let full = format!("refs/heads/{}", branch.destination());
        if !runner.run(["check-ref-format", &full])?.success() {
            let name = branch.destination();
            return Err(invalid(format!("'{name}' is not a valid branch name")));
        }
    }
    run_push(
        runner,
        &push_branches_args(destination, branches),
        destination,
        context,
        on_event,
    )
}

fn push_branches_args(destination: &str, branches: &[BranchPush]) -> Vec<String> {
    let mut args = Vec::new();
    // git refuses refspecs for a mirror, which pushes every ref. (`-c` cannot name a URL with
    // a `=`, which is no remote either.)
    if !destination.contains('=') {
        args.extend([
            "-c".to_owned(),
            format!("remote.{destination}.mirror=false"),
        ]);
    }
    args.extend(["push", "--porcelain", "--progress", "--no-follow-tags"].map(str::to_owned));
    let mut refspecs = Vec::new();
    for branch in branches {
        let full = |name: &str| format!("refs/heads/{name}");
        let mut lease = |to: &str, expected: Option<&ObjectId>| {
            let expected = expected.map(ObjectId::to_hex).unwrap_or_default();
            args.push(format!("--force-with-lease={}:{expected}", full(to)));
        };
        // No `+` before a refspec: it would overrule the lease.
        refspecs.push(match branch {
            BranchPush::Update { from, to } => format!("{}:{}", full(from), full(to)),
            BranchPush::Overwrite { from, to, expected } => {
                lease(to, expected.as_ref());
                format!("{}:{}", full(from), full(to))
            }
            BranchPush::Delete { branch, expected } => {
                lease(branch, Some(expected));
                format!(":{}", full(branch))
            }
        });
    }
    args.push(destination.to_owned());
    args.extend(refspecs);
    args
}

/// Where the remote-tracking branches stood before a commit was replaced (amended), for the
/// lease of the push that follows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeaseBase {
    /// The commit that was replaced.
    head: Option<ObjectId>,
    /// Full ref name and commit.
    tracking: Vec<(String, ObjectId)>,
}

impl LeaseBase {
    /// Call before the commit.
    pub fn read(runner: &GitRunner) -> Result<Self> {
        let args = [
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/remotes",
        ];
        let out = runner.run_ok(args)?;
        let tracking = out
            .stdout_lossy()
            .lines()
            .filter_map(|line| {
                let (id, name) = line.split_once(' ')?;
                Some((name.to_owned(), id.parse().ok()?))
            })
            .collect();
        let head = runner.run(["rev-parse", "--verify", "--quiet", "HEAD"])?;
        Ok(Self {
            head: head.stdout_lossy().trim().parse().ok(),
            tracking,
        })
    }

    /// What the remote branch behind the ref `tracking` may be overwritten at: where that ref
    /// stood, if the branch checked out ever had that commit. Else it was fetched and never
    /// seen, and the replaced commit is expected, which makes the push fail. `exists` says
    /// whether the ref is there by now. For [`PushOptions::lease`].
    pub fn lease(
        &self,
        runner: &GitRunner,
        tracking: &str,
        exists: bool,
    ) -> Option<Option<ObjectId>> {
        let Some(&(_, id)) = self.tracking.iter().find(|(name, _)| name == tracking) else {
            return exists.then_some(None);
        };
        let had = had_commit(runner, id).unwrap_or(false);
        Some(if had { Some(id) } else { self.head })
    }
}

/// Whether `commit` is in the history of anything HEAD's branch has pointed to.
fn had_commit(runner: &GitRunner, commit: ObjectId) -> Result<bool> {
    let branch = runner
        .run(["symbolic-ref", "--quiet", "HEAD"])?
        .stdout_lossy();
    let branch = match branch.trim() {
        "" => "HEAD",
        name => name,
    };
    let log = runner.run_ok([
        "log",
        "-g",
        "--no-show-signature",
        "--format=^%H",
        branch,
        "--",
    ])?;
    let mut revisions = format!("{commit}\n").into_bytes();
    revisions.extend_from_slice(&log.stdout);
    let args = ["rev-list", "--max-count=1", "--stdin"];
    let left = runner.run_ok_with_input(args, &revisions)?;
    Ok(left.stdout.is_empty())
}

/// `git remote prune`: drops the remote-tracking branches whose branch is gone on `remote`.
pub fn prune_remote(
    runner: &GitRunner,
    remote: &str,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let remote = argument(remote, "remote")?;
    let args = ["remote", "prune", remote].map(str::to_owned);
    let secrets = Secrets::of_repository(runner, Some(remote));
    Ok(run(runner, &args, context, &secrets, on_event)?.0)
}

/// Deletes `branch` (its name on the remote) from `remote`.
pub fn delete_remote_branch(
    runner: &GitRunner,
    remote: &str,
    branch: &str,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    let options = PushOptions {
        remote: remote.to_owned(),
        delete: vec![branch.to_owned()],
        ..PushOptions::default()
    };
    push(runner, &options, context, on_event)
}

/// Whether the user name of an `http(s)` URL is an access token (`https://TOKEN@host`, also
/// with a password such as `x-oauth-basic`). Ordinary names are not.
fn is_token(user: &str) -> bool {
    const PREFIXES: [&str; 7] = [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
    ];
    if PREFIXES.iter().any(|prefix| user.starts_with(prefix)) {
        return true;
    }
    // Others are long and random: nothing but letters and digits, and many of both.
    let has = |kind: fn(&u8) -> bool| user.bytes().any(|b| kind(&b));
    let digit_runs = user
        .split(|c: char| !c.is_ascii_digit())
        .filter(|run| !run.is_empty())
        .count();
    user.bytes().all(|b| b.is_ascii_alphanumeric())
        && (user.len() >= 32 && digit_runs > 0 && has(u8::is_ascii_alphabetic)
            || user.len() >= 20
                && digit_runs >= 3
                && has(u8::is_ascii_uppercase)
                && has(u8::is_ascii_lowercase))
}

/// `scheme` ends in `http` or `https`.
fn is_http(scheme: &str) -> bool {
    let ends = |suffix: &str| {
        let at = scheme.len().checked_sub(suffix.len());
        at.and_then(|at| scheme.get(at..))
            .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
    };
    ends("http") || ends("https")
}

/// Whether `host` (what stands where `host[:port]` belongs) ends in something that is no port:
/// then a `/` or a space in a password has cut the URL there.
fn is_cut_password(host: &str) -> bool {
    let punctuation = |c: char| "'\")]}>:,.;!?".contains(c);
    !host.starts_with('[')
        && host
            .trim_end_matches(punctuation)
            .rsplit_once(':')
            .is_some_and(|(_, port)| !port.bytes().all(|b| b.is_ascii_digit()))
}

/// How much of `rest` (what follows `scheme://`) is the user info, up to its `@`.
fn user_info(rest: &str) -> Option<&str> {
    // As far as the next URL or the end of the line.
    let line = rest.split(['\n', '\r']).next().unwrap_or_default();
    let line = &line[..line.find("://").unwrap_or(line.len())];
    let authority = line
        .split(|c: char| c == '/' || c.is_whitespace())
        .next()
        .unwrap_or_default();
    let (written, host) = match authority.rsplit_once('@') {
        Some((info, host)) => (Some(info), host),
        None => (None, authority),
    };
    // The last `@`: a password may contain one, and also a `/` or a space.
    if is_cut_password(host) {
        return line.rfind('@').map(|at| &line[..at]);
    }
    let written = written?;
    if !written.contains(':') {
        return Some(written);
    }
    let word = line.split(char::is_whitespace).next().unwrap_or_default();
    word.rfind('@').map(|at| &word[..at])
}

/// `text` with the password of every `scheme://user:password@` in it replaced by `***`, the
/// user name of an `http(s)` URL that is an access token, and the values of query parameters
/// such as `access_token`: for everything that is shown or logged.
pub fn redact_passwords(text: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut copied = 0;
    for (at, separator) in text.match_indices("://") {
        let start = at + separator.len();
        let Some(user_info) = user_info(&text[start..]) else {
            continue;
        };
        let (user, password) = match user_info.split_once(':') {
            Some((user, _)) => (user, Some(start + user.len() + 1)),
            None => (user_info, None),
        };
        let token = is_http(&text[..at]) && is_token(user);
        if password.is_none() && !token || start < copied {
            continue;
        }
        if token {
            out.push_str(&text[copied..start]);
            out.push_str("***");
            copied = start + user.len();
        }
        if let Some(password) = password {
            out.push_str(&text[copied..password]);
            out.push_str("***");
            copied = start + user_info.len();
        }
    }
    if copied == 0 {
        return redact_queries(Cow::Borrowed(text));
    }
    out.push_str(&text[copied..]);
    redact_queries(Cow::Owned(out))
}

/// Whether the value of the query parameter `name` is a secret.
fn is_secret_parameter(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "key" | "sig" | "auth" | "jwt" | "pass" | "passwd" | "pwd" | "apikey"
    ) || [
        "token",
        "secret",
        "password",
        "signature",
        "credential",
        "api_key",
        "api-key",
        "private_key",
    ]
    .iter()
    .any(|end| name.ends_with(end))
}

/// The values of secret query parameters of the URLs in `text` as `***`.
fn redact_queries(text: Cow<'_, str>) -> Cow<'_, str> {
    let mut out = String::new();
    let mut copied = 0;
    for (at, separator) in text.match_indices("://") {
        let start = at + separator.len();
        let url = text[start..]
            .split(|c: char| c.is_whitespace() || "'\"<>".contains(c))
            .next()
            .unwrap_or_default();
        let Some(query) = url.find('?') else {
            continue;
        };
        let mut from = start + query + 1;
        for parameter in url[query + 1..].split(['&', '#']) {
            let end = from + parameter.len();
            if let Some((name, value)) = parameter.split_once('=')
                && !value.is_empty()
                && value != "***"
                && is_secret_parameter(name)
                && from >= copied
            {
                out.push_str(&text[copied..from + name.len() + 1]);
                out.push_str("***");
                copied = end;
            }
            from = end + 1;
        }
    }
    if copied == 0 {
        return text;
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// The passwords of the URLs an operation uses, to find them where [`redact_passwords`] cannot:
/// git hands `user:password@host` to ssh without the `scheme://`, and percent-decoded, so that
/// is how ssh's messages and questions show it.
#[derive(Default)]
pub(crate) struct Secrets(
    /// Texts to look for, each with what to show instead; the longest first.
    Vec<(String, String)>,
);

impl Secrets {
    /// Those of every remote of the repository, with the URLs as git uses them (`insteadOf`,
    /// `pushInsteadOf`, every push URL), and of `target`, a remote or a URL. Never fails: if git
    /// cannot list the remotes, only `target` as written is looked at.
    pub(crate) fn of_repository(runner: &GitRunner, target: Option<&str>) -> Self {
        let mut secrets = Self::default();
        let mut args = Vec::new();
        if let Some(target) = target {
            secrets.add(target);
            // As a remote of its own, `remote -v` shows what git makes of a URL.
            args.push("-c".to_owned());
            args.push(format!("remote.{PROBE_REMOTE}.url={target}"));
        }
        args.extend(["remote", "-v"].map(str::to_owned));
        if let Ok(out) = runner.run(&args)
            && out.success()
        {
            // `name TAB url (fetch)`.
            for line in out.stdout_lossy().lines() {
                if let Some((_, rest)) = line.split_once('\t') {
                    secrets.add(rest.rsplit_once(" (").map_or(rest, |(url, _)| url));
                }
            }
        }
        secrets.sorted()
    }

    /// Those of a URL that need not have a repository around it (clone, `ls-remote`).
    pub(crate) fn of_source(runner: &GitRunner, source: &OsStr) -> Self {
        let mut secrets = Self::default();
        secrets.add(&source.to_string_lossy());
        // The URL after `insteadOf`; nothing is contacted.
        let args: [&OsStr; 4] = [
            "ls-remote".as_ref(),
            "--get-url".as_ref(),
            "--".as_ref(),
            source,
        ];
        if let Ok(out) = runner.run(args)
            && out.success()
        {
            secrets.add(out.stdout_lossy().trim_end_matches('\n'));
        }
        secrets.sorted()
    }

    fn add(&mut self, url: &str) {
        let Some((scheme, rest)) = url.split_once("://") else {
            return;
        };
        let authority = rest.split('/').next().unwrap_or_default();
        let Some((written, host)) = authority.rsplit_once('@') else {
            return;
        };
        let host = host
            .rsplit_once(':')
            .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
            .map_or(host, |(name, _)| name);
        // As git decodes it: `+` stays.
        let decoded = url_decode(written.replace('+', "%2B").as_bytes());
        for info in [written, &String::from_utf8_lossy(&decoded)] {
            let user = info.split_once(':').map_or(info, |(user, _)| user);
            if is_http(scheme) && is_token(user) {
                // A token is a secret wherever it shows.
                self.0.push((user.to_owned(), "***".to_owned()));
            }
            let Some((user, password)) = info.split_once(':') else {
                continue;
            };
            if password.is_empty() {
                continue;
            }
            let hidden = format!("{user}:***");
            let mut add = |text: String, shown: &str| self.0.push((text, shown.to_owned()));
            let with_at = format!("{hidden}@");
            add(format!("{info}@"), &with_at);
            if !user.is_empty() && password.len() >= MIN_BARE_PASSWORD {
                add(info.to_owned(), &hidden);
            }
            let mut cut = info.len().min(SSH_PROMPT_USER);
            while !info.is_char_boundary(cut) {
                cut -= 1;
            }
            if cut < info.len() && cut > user.len() + 1 {
                add(format!("{}@", &info[..cut]), &with_at);
            }
            // git ends the user info at the first `@`: what follows one in a password is
            // shown as if it were the start of the host name.
            if let Some((_, tail)) = password.split_once('@')
                && !tail.is_empty()
            {
                add(format!("{tail}@{host}"), &format!("***@{host}"));
                if tail.len() >= MIN_BARE_PASSWORD {
                    add(format!("{tail}@"), "***@");
                }
            }
            // An encoded `/` ends the host name for git: the rest goes into the path.
            if let Some((head, tail)) = password.split_once('/') {
                if !user.is_empty() && !head.is_empty() {
                    add(format!("{user}:{head}"), &hidden);
                }
                if !tail.is_empty() {
                    add(format!("/{tail}@"), "/***@");
                }
            }
        }
    }

    /// These and those of `urls`, which need not be remotes' (submodules).
    pub(crate) fn with_urls<'a>(mut self, urls: impl IntoIterator<Item = &'a str>) -> Self {
        for url in urls {
            self.add(url);
        }
        self.sorted()
    }

    /// A password that begins with another one must be replaced first.
    fn sorted(mut self) -> Self {
        self.0
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        self.0.dedup();
        self
    }

    /// Replaces every password in `text`, those in whole URLs too ([`redact_passwords`]).
    pub(crate) fn hide(&self, text: &mut String) {
        for (secret, shown) in &self.0 {
            if text.contains(secret.as_str()) {
                *text = text.replace(secret.as_str(), shown);
            }
        }
        if let Cow::Owned(redacted) = redact_passwords(text) {
            *text = redacted;
        }
    }
}

/// What a pull that was stopped or failed can leave behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unfinished {
    /// A rebase (`rebase-merge` or `rebase-apply`).
    pub rebase: bool,
    /// A merge (`MERGE_HEAD`).
    pub merge: bool,
    /// Uncommitted changes are set aside in the autostash of a rebase or merge.
    pub autostash: bool,
}

/// Looks for an unfinished rebase or merge and for a saved autostash.
pub fn unfinished(runner: &GitRunner) -> Result<Unfinished> {
    const PATHS: [&str; 7] = [
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "rebase-merge/autostash",
        "rebase-apply/autostash",
        "MERGE_AUTOSTASH",
        "refs",
    ];
    let paths = git_paths(runner, &PATHS)?;
    let found: Vec<bool> = paths.iter().map(|path| path.exists()).collect();
    let has = |i: usize| found.get(i) == Some(&true);
    Ok(Unfinished {
        rebase: has(0) || has(1),
        merge: has(2),
        autostash: has(3)
            || has(4)
            || has(5)
            // A reftable keeps `MERGE_AUTOSTASH` as a ref, without a file.
            || (paths.get(6).is_some_and(|refs| refs.with_file_name("reftable").is_dir())
                && rev_id(runner, "MERGE_AUTOSTASH")?.is_some()),
    })
}

/// Where `names` are in the git directory (`rev-parse --git-path`, which knows which of them a
/// linked work tree has of its own), in the same order.
pub(crate) fn git_paths(runner: &GitRunner, names: &[&str]) -> Result<Vec<PathBuf>> {
    let mut args = vec!["rev-parse"];
    for name in names {
        args.extend(["--git-path", name]);
    }
    let out = runner.run_ok(args)?;
    let join = |line: &[u8]| runner.cwd().join(OsStr::from_bytes(line));
    // A line break in a path (of a linked work tree's git directory): one call per name.
    if out.stdout.iter().filter(|&&b| b == b'\n').count() > names.len() {
        return names
            .iter()
            .map(|name| {
                let out = runner.run_ok(["rev-parse", "--git-path", name])?;
                Ok(join(out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout)))
            })
            .collect();
    }
    Ok(out
        .stdout
        .split(|&b| b == b'\n')
        .take(names.len())
        .map(join)
        .collect())
}

/// The ref lines of `git push --porcelain`: `flag TAB from:to TAB summary (reason)`.
fn parse_push_porcelain(text: &str) -> Vec<PushedRef> {
    text.lines().filter_map(parse_pushed_ref).collect()
}

fn parse_pushed_ref(line: &str) -> Option<PushedRef> {
    let mut fields = line.splitn(3, '\t');
    let (flag, refs, rest) = (fields.next()?, fields.next()?, fields.next()?);
    let (from, to) = refs.split_once(':')?;
    let (summary, reason) = match rest.strip_suffix(')').and_then(|r| r.split_once(" (")) {
        Some((summary, reason)) => (summary, Some(reason)),
        None => (rest, None),
    };
    let status = match flag {
        " " => PushStatus::FastForward,
        "+" => PushStatus::Forced,
        "*" => PushStatus::New,
        "-" => PushStatus::Deleted,
        "=" => PushStatus::UpToDate,
        "!" => PushStatus::Rejected(if summary.starts_with("[remote ") {
            RejectReason::Remote
        } else {
            match reason {
                Some("non-fast-forward") => RejectReason::NonFastForward,
                Some("fetch first") => RejectReason::FetchFirst,
                Some("stale info") => RejectReason::StaleInfo,
                Some("already exists") => RejectReason::AlreadyExists,
                Some("needs force") => RejectReason::NeedsForce,
                _ => RejectReason::Other,
            }
        }),
        _ => return None,
    };
    Some(PushedRef {
        status,
        local: (!from.is_empty() && from != "(delete)").then(|| from.to_owned()),
        remote: to.to_owned(),
        summary: summary.to_owned(),
        reason: reason.map(str::to_owned),
    })
}

enum Message {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Closed,
    Prompt(Prompt),
}

/// Forwards a pipe of the child. The thread ends when every process holding the pipe did.
fn read_pipe(
    mut pipe: impl Read + Send + 'static,
    sender: Sender<Message>,
    wrap: fn(Vec<u8>) -> Message,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("git-remote-pipe".into())
        .spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        if sender.send(wrap(buffer[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = sender.send(Message::Closed);
        })?;
    Ok(())
}

/// The child and the process group it leads. Kills the group unless git was waited for.
pub(crate) struct Group {
    pub(crate) child: Child,
    pub(crate) reaped: bool,
}

impl Group {
    fn signal(&self, signal: i32) {
        // A negative pid names the group. It fails harmlessly once the group is empty.
        if let Ok(pid) = i32::try_from(self.child.id()) {
            kill(-pid, signal);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            self.signal(SIGKILL);
            let _ = self.child.wait();
        }
    }
}

/// Starts the command in a session of its own, without a controlling terminal. `GPG_TTY` goes
/// too: gpg hands it to its agent, whose terminal `pinentry` would open that device however the
/// command was started. A graphical `pinentry` goes by `DISPLAY` or `WAYLAND_DISPLAY`.
pub(crate) fn detach(command: &mut Command) {
    command.env_remove("GPG_TTY");
    // SAFETY: the closure only calls setsid, which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
}

/// Runs a command that talks to a remote: the result and git's stdout. `secrets` are kept out
/// of the events and the log, but not out of stdout.
pub(crate) fn run(
    runner: &GitRunner,
    args: &[impl AsRef<OsStr>],
    context: &RemoteContext,
    secrets: &Secrets,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<(RemoteResult, Vec<u8>)> {
    if context.cancel.is_cancelled() {
        return Err(GitError::Cancelled);
    }
    let (sender, receiver) = mpsc::channel();
    let listener = match &context.askpass {
        Some(program) => {
            let sender = sender.clone();
            let listener = Listener::start(move |prompt| {
                // Fails only when the operation is over: the dropped prompt cancels.
                let _ = sender.send(Message::Prompt(prompt));
            })?;
            Some((listener, program))
        }
        None => None,
    };

    // Hooks run here (pre-push, post-merge), so the user's locale stays.
    let runner = runner.clone().with_read_only(false).with_user_locale();
    let (mut command, _) = runner.command(args);
    if let Some((listener, program)) = &listener {
        listener.set_env(&mut command, program, UserAskpass::of(&runner));
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    detach(&mut command);
    // Until git is gone, which `group` sees to.
    let _listed = runner.listed(&command);
    let mut logged = Logged::start(runner.cwd(), command.get_args());
    let child = command.spawn().map_err(|e| {
        logged.not_started();
        runner.spawn_error(e)
    })?;
    logged.pid(child.id());
    let mut group = Group {
        child,
        reaped: false,
    };
    if let Some(pipe) = group.child.stdout.take() {
        read_pipe(pipe, sender.clone(), Message::Stdout)?;
    }
    if let Some(pipe) = group.child.stderr.take() {
        read_pipe(pipe, sender.clone(), Message::Stderr)?;
    }

    let mut log = String::new();
    let mut emit = |mut event: ProgressEvent| {
        // A password may be echoed, by git, ssh, a hook or the server.
        match &mut event {
            ProgressEvent::Line(text) | ProgressEvent::Phase { name: text, .. } => {
                secrets.hide(text);
            }
            ProgressEvent::Prompt(prompt) => secrets.hide(&mut prompt.text),
        }
        if let ProgressEvent::Line(line) = &event
            && log.len() < MAX_LOG
        {
            log.push_str(line);
            log.push('\n');
        }
        on_event(event);
    };
    let mut out_parser = ProgressParser::new();
    let mut err_parser = ProgressParser::new();
    let mut stdout = Vec::new();
    let mut open = 2;
    let mut status = None;
    let mut cancelled: Option<Instant> = None;
    let mut exited: Option<Instant> = None;
    let mut heard = Instant::now();
    loop {
        if context.cancel.is_cancelled() && status.is_none() && cancelled.is_none() {
            group.signal(SIGTERM);
            cancelled = Some(Instant::now());
        }
        if cancelled.is_some_and(|at| at.elapsed() >= KILL_GRACE) {
            group.signal(SIGKILL);
        }
        match receiver.recv_timeout(POLL) {
            Ok(message) => {
                heard = Instant::now();
                match message {
                    Message::Stdout(bytes) => {
                        stdout.extend_from_slice(&bytes);
                        out_parser.push(&bytes, &mut emit);
                    }
                    Message::Stderr(bytes) => err_parser.push(&bytes, &mut emit),
                    Message::Closed => open -= 1,
                    Message::Prompt(prompt) => emit(ProgressEvent::Prompt(prompt)),
                }
            }
            // This function holds a sender, so the channel never disconnects.
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
        }
        if status.is_none() {
            status = group.child.try_wait()?;
            if status.is_some() {
                group.reaped = true;
                exited = Some(Instant::now());
                logged.exited(status.and_then(|s| s.code()));
            }
        }
        if let Some(exited) = exited
            && (open == 0
                || heard.max(exited).elapsed() >= LINGER_QUIET
                || exited.elapsed() >= LINGER_MAX)
        {
            break;
        }
    }
    if cancelled.is_some() {
        // Whatever of the group ignored SIGTERM.
        group.signal(SIGKILL);
        return Err(GitError::Cancelled);
    }
    out_parser.finish(&mut emit);
    err_parser.finish(&mut emit);
    let result = RemoteResult {
        exit: status.and_then(|s| s.code()),
        output_log: log,
    };
    Ok((result, stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(args: Vec<String>) -> String {
        args.join(" ")
    }

    fn push_line(options: PushOptions) -> String {
        joined(push_args(&options, "remote").unwrap())
    }

    fn to_remote() -> PushOptions {
        PushOptions {
            refspecs: vec![("from-branch".into(), "to-branch".into())],
            ..PushOptions::default()
        }
    }

    // `CommandsTests.PushCmd`.
    #[test]
    fn ge_push_cmd() {
        let plain = PushOptions {
            refspecs: vec![("from-branch".into(), String::new())],
            ..PushOptions::default()
        };
        assert_eq!(push_line(plain), "push --progress remote from-branch");
        assert_eq!(
            push_line(to_remote()),
            "push --progress remote from-branch:refs/heads/to-branch"
        );
        let force = |force| PushOptions {
            force,
            ..to_remote()
        };
        assert_eq!(
            push_line(force(ForceMode::Force)),
            "push -f --progress remote from-branch:refs/heads/to-branch"
        );
        assert_eq!(
            push_line(force(ForceMode::WithLease)),
            "push --force-with-lease --progress remote from-branch:refs/heads/to-branch"
        );
        let track = PushOptions {
            set_upstream: true,
            ..to_remote()
        };
        assert_eq!(
            push_line(track),
            "push -u --progress remote from-branch:refs/heads/to-branch"
        );
        // `Commands.Push` without a source branch.
        let head = PushOptions {
            refspecs: vec![(String::new(), "to-branch".into())],
            ..PushOptions::default()
        };
        assert_eq!(
            push_line(head),
            "push --progress remote HEAD:refs/heads/to-branch"
        );
    }

    #[test]
    fn ge_push_cmd_recurse_submodules() {
        for (recurse_submodules, option) in [
            (RecurseSubmodules::Check, "--recurse-submodules=check"),
            (
                RecurseSubmodules::OnDemand,
                "--recurse-submodules=on-demand",
            ),
        ] {
            let options = PushOptions {
                recurse_submodules,
                ..to_remote()
            };
            assert_eq!(
                push_line(options),
                format!("push {option} --progress remote from-branch:refs/heads/to-branch")
            );
        }
    }

    #[test]
    fn passwords_in_urls_are_not_shown() {
        for (text, shown) in [
            (
                "git push https://me:s3cret@host/repo.git main:main",
                "git push https://me:***@host/repo.git main:main",
            ),
            (
                "fatal: unable to access 'http://me:p@ss:w@host:8080/r/': refused",
                "fatal: unable to access 'http://me:***@host:8080/r/': refused",
            ),
            (
                "ssh://me:x@h and ftp://you:y@h",
                "ssh://me:***@h and ftp://you:***@h",
            ),
            ("https://:token@host", "https://:***@host"),
        ] {
            assert_eq!(redact_passwords(text), shown);
        }
        for harmless in [
            "https://host:8080/path@x",
            "https://me@host/repo.git",
            "ssh://git@host:22/repo",
            "git@host:path/repo.git",
            "From https://host/repo\n me:x@y",
            "://",
        ] {
            assert!(
                matches!(redact_passwords(harmless), Cow::Borrowed(_)),
                "{harmless}"
            );
        }
    }

    #[test]
    fn a_password_cut_by_a_slash_or_space_and_secret_parameters_are_not_shown() {
        for (text, shown) in [
            ("https://user:pa/SECRET@host/x", "https://user:***@host/x"),
            ("https://user:pa SECRET@host/x", "https://user:***@host/x"),
            (
                "fatal: unable to access 'https://user:pa/SECRET@host/x/': URL rejected",
                "fatal: unable to access 'https://user:***@host/x/': URL rejected",
            ),
            ("https://a@b.org:pa/SECRET@host", "https://a@b.org:***@host"),
            ("https://user:p@SECRET/x@host/r", "https://user:***@host/r"),
            (
                "https://host/x?access_token=SECRET",
                "https://host/x?access_token=***",
            ),
            (
                "'https://host/x?page=2&private_token=SECRET&Sig=SECRET' and more",
                "'https://host/x?page=2&private_token=***&Sig=***' and more",
            ),
            (
                "https://me:SECRET@h/x?key=SECRET#password=SECRET",
                "https://me:***@h/x?key=***#password=***",
            ),
        ] {
            assert_eq!(redact_passwords(text), shown);
        }
        let error = GitError::Failed {
            args: "ls-remote".into(),
            code: Some(128),
            stderr: "unable to access 'https://user:pa SECRET@host/'".into(),
        };
        assert_eq!(
            error.to_string(),
            "git ls-remote failed with exit code 128: unable to access 'https://user:***@host/'"
        );
        for harmless in [
            "https://host:8080/path@x",
            "cannot reach 'https://host:8080': write to admin@example.org",
            "Failed to connect to https://host: ask me@x.org",
            "http://[fe80::a]/x of me@y",
            "https://host/a/b mail me@x.org",
            "https://host/x?page=2&monkey=1&sort=key",
            "what?token=1 and me@x.org",
        ] {
            assert!(
                matches!(redact_passwords(harmless), Cow::Borrowed(_)),
                "{harmless}"
            );
        }
    }

    #[test]
    fn tokens_as_user_names_are_not_shown() {
        let random = "0123456789abcdef0123456789abcdef01234567";
        for token in [
            "ghp_abc123",
            "gho_abc123",
            "ghu_abc123",
            "ghs_abc123",
            "ghr_abc123",
            "github_pat_11AB_cd",
            "glpat-abc123",
            random,
            "a1B2c3D4e5F6g7H8i9J0",
        ] {
            let url = format!("see https://{token}@host/r");
            assert_eq!(redact_passwords(&url), "see https://***@host/r");
            let url = format!("HTTP://{token}:x-oauth-basic@host/r");
            assert_eq!(redact_passwords(&url), "HTTP://***:***@host/r");
            // Where ssh or git show it without the scheme.
            let source = format!("https://{token}@host/r");
            let text = format!("{token}@host and '{token}'");
            assert_eq!(hidden(&[&source], &text), "***@host and '***'");
        }
        for harmless in [
            "https://me@host/r",
            "https://john.doe%40example.com@host/r",
            "https://JohnSmithDeveloper2024@host/r",
            "https://build-agent-for-the-release-2024@host/r",
            "https://x-token-auth@host/r",
            "https://oauth2@host/r",
            &format!("ssh://{random}@host/r"),
        ] {
            assert!(
                matches!(redact_passwords(harmless), Cow::Borrowed(_)),
                "{harmless}"
            );
        }
    }

    fn hidden(urls: &[&str], text: &str) -> String {
        let mut secrets = Secrets::default();
        urls.iter().for_each(|url| secrets.add(url));
        let mut text = text.to_owned();
        secrets.sorted().hide(&mut text);
        text
    }

    #[test]
    fn passwords_without_their_scheme() {
        // As written and as git decodes it; `+` stays.
        assert_eq!(
            hidden(
                &["ssh://me:p%40s+@host/r"],
                "me:p%40s+@host: me:p@s+@host: 'me:p@s+' denied"
            ),
            "me:***@host: me:***@host: 'me:***' denied"
        );
        // Without a user, and too short to hide on its own.
        assert_eq!(hidden(&["ssh://:t@h/r"], ":t@h :token"), ":***@h :token");
        assert_eq!(
            hidden(&["ssh://me:x@h/r"], "me:x@h: name:xyz me:x"),
            "me:***@h: name:xyz me:x"
        );
        // The longer password first.
        assert_eq!(
            hidden(
                &["ssh://me:abc@a/r", "ssh://me:abcdef@b/r"],
                "me:abcdef@b me:abc@a me:abcdef"
            ),
            "me:***@b me:***@a me:***"
        );
        // OpenSSH cuts long user names in some prompts.
        assert_eq!(
            hidden(
                &["ssh://me:0123456789012345678901234567890123@h/r"],
                "me:012345678901234567890123456@h's old password:"
            ),
            "me:***@h's old password:"
        );
        // An encoded slash splits host and path.
        assert_eq!(
            hidden(&["ssh://me:pa%2Fss@h/r"], "me:pa git-upload-pack '/ss@h/r'"),
            "me:*** git-upload-pack '/***@h/r'"
        );
        // git ends the user info at the first `@`; the rest of the password shows as host.
        let url = "http://ada:pa@ss-hunter@host:8/x.git";
        assert_eq!(
            hidden(
                &[url],
                "unable to access 'http://ss-hunter@host:8/x.git/': ss-hunter@host"
            ),
            "unable to access 'http://***@host:8/x.git/': ***@host"
        );
        // Short, and two of them.
        assert_eq!(
            hidden(&["http://ada:p@s@host/r"], "'http://s@host/r' is@not"),
            "'http://***@host/r' is@not"
        );
        assert_eq!(
            hidden(
                &["http://ada:pa@ss-hu@nter@host/r"],
                "http://ss-hu@nter@host/r/"
            ),
            "http://***@host/r/"
        );
        for harmless in [
            "ssh://git@host/r",
            "ssh://me:@host/r",
            "host:path",
            "/a:b@c",
        ] {
            let mut secrets = Secrets::default();
            secrets.add(harmless);
            assert!(secrets.0.is_empty(), "{harmless}");
        }
    }

    // `CommandsTests.PushAllCmd`.
    #[test]
    fn ge_push_all_cmd() {
        let all = |force, set_upstream| {
            push_line(PushOptions {
                all: true,
                force,
                set_upstream,
                ..PushOptions::default()
            })
        };
        assert_eq!(all(ForceMode::None, false), "push --progress --all remote");
        assert_eq!(
            all(ForceMode::Force, false),
            "push -f --progress --all remote"
        );
        assert_eq!(
            all(ForceMode::WithLease, false),
            "push --force-with-lease --progress --all remote"
        );
        assert_eq!(
            all(ForceMode::None, true),
            "push -u --progress --all remote"
        );
    }

    // `CommandsTests.PushTagCmd`: all tags; one tag is a refspec here.
    #[test]
    fn ge_push_tag_cmd() {
        let tags = |force| {
            push_line(PushOptions {
                tags: true,
                force,
                ..PushOptions::default()
            })
        };
        assert_eq!(tags(ForceMode::None), "push --progress remote --tags");
        assert_eq!(tags(ForceMode::Force), "push -f --progress remote --tags");
        assert_eq!(
            tags(ForceMode::WithLease),
            "push --force-with-lease --progress remote --tags"
        );
        let one = PushOptions {
            refspecs: vec![("refs/tags/tag".into(), "refs/tags/tag".into())],
            ..PushOptions::default()
        };
        assert_eq!(
            push_line(one),
            "push --progress remote refs/tags/tag:refs/tags/tag"
        );
    }

    // `GitPushAction` and `Commands.DeleteRemoteBranches`.
    #[test]
    fn ge_push_multiple_and_delete() {
        let options = PushOptions {
            refspecs: vec![
                ("refs/heads/a".into(), "a".into()),
                ("+refs/heads/b".into(), "c".into()),
            ],
            delete: vec!["gone".into()],
            ..PushOptions::default()
        };
        assert_eq!(
            push_line(options),
            "push --progress remote refs/heads/a:refs/heads/a +refs/heads/b:refs/heads/c \
             :refs/heads/gone"
        );
    }

    #[test]
    fn push_refuses_names_that_change_the_refspec() {
        for (refspecs, delete) in [
            (vec![(String::new(), String::new())], vec![]),
            (vec![("a:b".to_owned(), "c".to_owned())], vec![]),
            (vec![("--mirror".to_owned(), String::new())], vec![]),
            (vec![], vec![String::new()]),
            (vec![], vec![":".to_owned()]),
        ] {
            let options = PushOptions {
                refspecs,
                delete,
                ..PushOptions::default()
            };
            assert!(push_args(&options, "remote").is_err(), "{options:?}");
        }
        assert!(argument("--upload-pack=x", "remote").is_err());
    }

    // `GitCommandHelpersTest.TestFetchArguments` and `GitModuleTests.FetchCmd` (`--unshallow`
    // and `--prune-tags` are not ported).
    #[test]
    fn ge_fetch_cmd() {
        let spec = "+some-branch:refs/heads/local";
        let fetch =
            |source, refspec, tags, prune| joined(fetch_args(source, refspec, tags, prune, false));
        assert_eq!(
            fetch("origin", Some(spec), TagMode::None, false),
            "fetch --progress origin +some-branch:refs/heads/local --no-tags"
        );
        assert_eq!(
            fetch("origin", Some(spec), TagMode::All, false),
            "fetch --progress origin +some-branch:refs/heads/local --tags"
        );
        assert_eq!(
            fetch("origin", Some(spec), TagMode::Default, false),
            "fetch --progress origin +some-branch:refs/heads/local"
        );
        let url = "https://host.com/repo";
        assert_eq!(
            fetch(url, Some("+some-branch"), TagMode::None, false),
            "fetch --progress https://host.com/repo +some-branch --no-tags"
        );
        assert_eq!(
            fetch("origin", None, TagMode::None, false),
            "fetch --progress origin --no-tags"
        );
        assert_eq!(
            fetch("origin", Some(spec), TagMode::None, true),
            "fetch --progress origin +some-branch:refs/heads/local --no-tags --prune --force"
        );
        assert_eq!(
            fetch("--all", None, TagMode::Default, true),
            "fetch --progress --all --prune --force"
        );
    }

    // `GitCommandHelpersTest.TestFetchArguments`, the pull cases.
    #[test]
    fn ge_pull_cmd() {
        let pull = |mode, remote| {
            let options = PullOptions {
                mode,
                tags: TagMode::None,
                ..PullOptions::default()
            };
            joined(pull_args(&options, remote, Some("some-branch")))
        };
        assert_eq!(
            pull(PullMode::Rebase, "origin"),
            "pull --rebase --progress origin +some-branch --no-tags"
        );
        // GE passes no flag when merging, see the module documentation.
        assert_eq!(
            pull(PullMode::Merge, "https://host.com/repo"),
            "pull --no-rebase --ff --progress https://host.com/repo +some-branch --no-tags"
        );
        assert_eq!(
            pull(PullMode::FastForwardOnly, "origin"),
            "pull --ff-only --no-rebase --progress origin +some-branch --no-tags"
        );
    }

    #[test]
    fn porcelain_lines() {
        let text = "To /x/remote.git\n\
            !\trefs/heads/main:refs/heads/main\t[rejected] (non-fast-forward)\n\
            !\trefs/heads/a:refs/heads/a\t[remote rejected] (pre-receive hook declined)\n\
            *\trefs/heads/b:refs/heads/b\t[new branch]\n\
            \x20\trefs/heads/c:refs/heads/c\t111..222\n\
            -\t:refs/heads/d\t[deleted]\n\
            =\trefs/tags/v1:refs/tags/v1\t[up to date]\n\
            branch 'b' set up to track 'origin/b'.\n\
            Done\n";
        let refs = parse_push_porcelain(text);
        let statuses: Vec<PushStatus> = refs.iter().map(|r| r.status).collect();
        assert_eq!(
            statuses,
            [
                PushStatus::Rejected(RejectReason::NonFastForward),
                PushStatus::Rejected(RejectReason::Remote),
                PushStatus::New,
                PushStatus::FastForward,
                PushStatus::Deleted,
                PushStatus::UpToDate,
            ]
        );
        assert_eq!(refs[0].local.as_deref(), Some("refs/heads/main"));
        assert_eq!(refs[0].reason.as_deref(), Some("non-fast-forward"));
        assert_eq!(refs[1].reason.as_deref(), Some("pre-receive hook declined"));
        assert_eq!(refs[4].local, None);
        assert_eq!(refs[4].remote, "refs/heads/d");
    }

    #[test]
    fn remote_listing() {
        let text = "origin\tgit@host:a b.git (fetch) [blob:none]\n\
            origin\tgit@host:push.git (push)\n\
            origin\tgit@host:second.git (push)\n\
            up\t/path (x)/r.git (fetch)\n\
            up\t/path (x)/r.git (push)\n";
        let remote = |name: &str, fetch: &str, push: &str| Remote {
            name: name.into(),
            fetch_url: fetch.into(),
            push_url: push.into(),
        };
        assert_eq!(
            parse_remotes(text),
            [
                remote("origin", "git@host:a b.git", "git@host:push.git"),
                remote("up", "/path (x)/r.git", "/path (x)/r.git"),
            ]
        );
    }
}
