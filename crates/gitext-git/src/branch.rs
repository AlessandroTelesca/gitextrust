//! Branch operations: list, create, checkout, delete, rename and the names they take.
//!
//! Port of `FormCreateBranch`, `FormCheckoutBranch`, `FormDeleteBranch`, `FormRenameBranch`,
//! the matching `Commands` (`Branch`, `CreateOrphan`, `CheckoutBranch`, `DeleteBranch`,
//! `RenameBranch`), `GitModule.CheckBranchFormat` and `GitBranchNameNormaliser`.
//!
//! The dialogs' questions (confirm an unmerged delete or a reset, pop the stash again) belong to
//! the caller: [`is_merged`] and [`CheckoutResult::stashed`] give it what it needs to ask.
//! Submodules are not updated after a checkout, and worktrees that hold a branch are left alone.
//!
//! Mistakes this module finds itself are [`GitError::Io`] with
//! [`InvalidInput`](io::ErrorKind::InvalidInput); everything git refuses is
//! [`GitError::Failed`] with git's message.

use std::io;

use crate::commit::printed;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::runner::{GitRunner, Output};

/// A local or remote-tracking branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    /// Name without `refs/heads/` or `refs/remotes/`: `main`, `origin/main`.
    pub name: String,
    /// Full ref name.
    pub full_ref: String,
    /// A remote-tracking branch.
    pub is_remote: bool,
    /// The remote of a remote-tracking branch.
    pub remote: Option<String>,
    /// The branch checked out in this work tree.
    pub is_head: bool,
    /// The commit it points to.
    pub target: ObjectId,
    /// The upstream of a local branch, e.g. `origin/main`.
    pub upstream: Option<String>,
    /// Commits ahead of and behind the upstream. `None` without an upstream, and also if the
    /// upstream is set but its ref no longer exists ("gone").
    pub ahead_behind: Option<(u32, u32)>,
    /// First paragraph of the tip's message, on one line.
    pub subject: String,
}

/// What [`checkout`] switches to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutTarget {
    /// A local branch, by short name.
    Local(String),
    /// A remote-tracking branch.
    Remote {
        /// Short name, e.g. `origin/main`.
        remote_branch: String,
        /// The local branch to check out at it; `None` detaches HEAD at the remote branch.
        /// [`remote_checkout_names`] gives the names GE proposes.
        new_local: Option<String>,
        /// Move `new_local` there if it already exists (`-B` instead of `-b`). **Commits that
        /// are only on it are dropped from the branch**: ask first unless
        /// [`is_merged`]`(local, remote_branch)`.
        reset: bool,
        /// Make the remote branch the upstream of `new_local`.
        track: bool,
    },
    /// A commit, tag or other revision, with HEAD detached.
    Detached(String),
}

/// What [`checkout`] does with uncommitted changes (`LocalChangesAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalChanges {
    /// Plain `git checkout`: they come along, and git refuses if one would be overwritten.
    #[default]
    Keep,
    /// `checkout --merge`: a three-way merge into the new branch. It **succeeds with
    /// conflicts** too: read the status afterwards.
    Merge,
    /// Stash them first (untracked files only if [`checkout`] is told to). They stay stashed,
    /// see [`stash_pop`].
    Stash,
    /// `checkout --force`. **Destructive and not undoable: all uncommitted changes of tracked
    /// files are lost, staged or not, and untracked files in the way are overwritten.** Only
    /// after the user chose it.
    Reset,
}

/// A successful [`checkout`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutResult {
    /// What git and the hooks printed.
    pub output: String,
    /// A stash entry was made. GE now pops it, asks, or leaves it, depending on
    /// `AutoPopStashAfterCheckoutBranch` (unset, so "ask", by default).
    pub stashed: bool,
}

/// Whether [`create_branch`] makes a branch without history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Orphan {
    /// An ordinary branch.
    #[default]
    No,
    /// `checkout --orphan`: index and work tree stay, everything staged for the first commit.
    KeepFiles,
    /// `switch --orphan` (GE's "Clear working directory and index", on by default in its
    /// dialog): the tracked files are removed. git refuses, changing nothing, if a tracked file
    /// has uncommitted changes, staged or not. Untracked files stay, and files that were only
    /// added to the index stay in it. Needs git 2.23.
    ClearFiles,
}

/// What [`delete_branches`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteReport {
    /// Deleted branches.
    pub deleted: Vec<String>,
    /// Branches git kept, with its reason.
    pub refused: Vec<(String, String)>,
}

/// The local names GE proposes to check out a remote branch with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCheckoutNames {
    /// The local branch that already tracks it, else the name without the remote. GE's default
    /// choice: create it, or reset it if it exists.
    pub local: String,
    /// `local` is an existing branch.
    pub local_exists: bool,
    /// An unused `<remote>_<branch>` name, for "create local branch with custom name".
    pub custom: String,
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

fn writer(runner: &GitRunner) -> GitRunner {
    runner.clone().with_read_only(false)
}

fn failed(args: &[&str], out: &Output) -> GitError {
    GitError::Failed {
        args: args.join(" "),
        code: out.code,
        stderr: printed(out),
    }
}

/// Runs a command that runs the user's hooks, keeping everything they print.
fn run_hooked(runner: &GitRunner, args: &[&str]) -> Result<String> {
    let out = writer(runner).with_user_locale().run(args)?;
    if out.success() {
        Ok(printed(&out))
    } else {
        Err(failed(args, &out))
    }
}

fn ref_exists(runner: &GitRunner, full_name: &str) -> Result<bool> {
    let out = runner.run(["show-ref", "--verify", "--quiet", full_name])?;
    Ok(out.success())
}

fn local_exists(runner: &GitRunner, name: &str) -> Result<bool> {
    ref_exists(runner, &format!("refs/heads/{name}"))
}

/// The commit `rev` names.
pub(crate) fn resolve_commit(runner: &GitRunner, rev: &str) -> Result<ObjectId> {
    let spec = format!("{rev}^{{commit}}");
    let out = runner.run([
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &spec,
    ])?;
    out.stdout_lossy()
        .trim()
        .parse()
        .map_err(|_| invalid(format!("'{rev}' does not name a commit")))
}

fn remote_names(runner: &GitRunner) -> Result<Vec<String>> {
    let out = runner.run_ok(["remote"])?;
    Ok(out.stdout_lossy().lines().map(str::to_owned).collect())
}

/// Splits `origin/topic/x` into the remote and the branch (`GitRefName.GetRemoteName` with the
/// configured remotes; the longest match, as a remote name may contain `/`).
fn split_remote<'a>(name: &'a str, remotes: &[String]) -> Option<(&'a str, &'a str)> {
    let length = remotes
        .iter()
        .filter(|r| {
            name.strip_prefix(r.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .map(String::len)
        .max()?;
    Some((&name[..length], &name[length + 1..]))
}

/// `%(upstream:track,nobracket)`: `ahead 1, behind 2`, `gone`, or nothing when in sync.
fn parse_track(track: &str) -> Option<(u32, u32)> {
    if track == "gone" {
        return None;
    }
    let (mut ahead, mut behind) = (0, 0);
    for part in track.split(", ").filter(|p| !p.is_empty()) {
        match part.split_once(' ')? {
            ("ahead", n) => ahead = n.parse().ok()?,
            ("behind", n) => behind = n.parse().ok()?,
            _ => return None,
        }
    }
    Some((ahead, behind))
}

/// Local branches, then remote-tracking branches, each sorted by name. `<remote>/HEAD` is left
/// out. An unborn branch has no ref and is not listed.
pub fn list_branches(runner: &GitRunner) -> Result<Vec<BranchInfo>> {
    let out = runner.run_ok([
        "for-each-ref",
        "--format=%(refname)%00%(objectname)%00%(HEAD)%00%(symref)%00%(upstream)%00\
         %(upstream:track,nobracket)%00%(contents:subject)",
        "refs/heads",
        "refs/remotes",
    ])?;
    let mut remotes = None;
    let mut branches = Vec::new();
    for line in out.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        let text = String::from_utf8_lossy(line);
        let bad = || GitError::Parse(format!("for-each-ref line: {text}"));
        let fields: Vec<&str> = text.splitn(7, '\0').collect();
        let &[full_ref, id, head, symref, upstream, track, subject] = fields.as_slice() else {
            return Err(bad());
        };
        if !symref.is_empty() {
            continue;
        }
        let (name, is_remote) = match full_ref.strip_prefix("refs/remotes/") {
            Some(name) => (name, true),
            None => (full_ref.strip_prefix("refs/heads/").ok_or_else(bad)?, false),
        };
        let remote = if is_remote {
            if remotes.is_none() {
                remotes = Some(remote_names(runner)?);
            }
            let configured = split_remote(name, remotes.as_deref().unwrap_or_default());
            // Refs of a remote that is not configured (any more).
            configured
                .or_else(|| name.split_once('/'))
                .map(|(remote, _)| remote.to_owned())
        } else {
            None
        };
        let upstream = (!upstream.is_empty()).then(|| {
            upstream
                .strip_prefix("refs/remotes/")
                .or_else(|| upstream.strip_prefix("refs/heads/"))
                .unwrap_or(upstream)
                .to_owned()
        });
        branches.push(BranchInfo {
            name: name.to_owned(),
            full_ref: full_ref.to_owned(),
            is_remote,
            remote,
            is_head: head == "*",
            target: id.parse().map_err(|_| bad())?,
            ahead_behind: upstream.as_ref().and_then(|_| parse_track(track)),
            upstream,
            subject: subject.to_owned(),
        });
    }
    Ok(branches)
}

/// Port of `GitBranchNameNormaliser.Normalise`, which GE applies when the name field loses the
/// focus (`AutoNormaliseBranchName`, on by default). What git does not allow in a branch name is
/// replaced by `replacement` (GE offers `_`, the default, `-` or nothing).
pub fn normalise_branch_name(name: &str, replacement: Option<char>) -> String {
    if name.trim().is_empty() {
        return String::new();
    }
    let token = replacement.map(String::from).unwrap_or_default();
    // In GE's order: rules 10, 9, 8, 7, 5, 4, 3, 6, 1.
    let name = collapse_runs(name, '\\', 1, &token);
    let name = rule09(&name, &token);
    let name = name.replace("@{", &token);
    let name = rule07(&name, &token);
    let name = name.replace(['?', '*', '['], &token);
    let name = rule04(&name, &token);
    let name = collapse_runs(&name, '.', 2, &token);
    let name = rule06(&name, false);
    rule01(&name, &token)
}

/// Replaces every run of at least `min` characters `c` by `with`.
fn collapse_runs(name: &str, c: char, min: usize, with: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut run = 0;
    for next in name.chars().map(Some).chain([None]) {
        if next == Some(c) {
            run += 1;
            continue;
        }
        if run >= min {
            out.push_str(with);
        } else {
            out.extend(std::iter::repeat_n(c, run));
        }
        run = 0;
        out.extend(next);
    }
    out
}

/// No component starts with `.` or ends with `.lock`.
fn rule01(name: &str, token: &str) -> String {
    let components: Vec<String> = name
        .split('/')
        .map(|part| {
            let mut part = match part.strip_prefix('.') {
                Some(_) => format!("{token}{}", part.trim_start_matches('.')),
                None => part.to_owned(),
            };
            if let Some(stem) = part.strip_suffix(".lock") {
                part = format!("{stem}{token}lock");
            }
            part
        })
        .collect();
    components.join("/")
}

/// No control characters, space, `~`, `^`, `:`, `"`, `<`, `>`; letters and digits of any
/// script stay.
fn rule04(name: &str, token: &str) -> String {
    let valid = |c: char| {
        (c > ' ' && c < '~' && !matches!(c, '^' | ':' | '"' | '<' | '>')) || c.is_alphanumeric()
    };
    name.chars()
        .map(|c| if valid(c) { c.into() } else { token.to_owned() })
        .collect()
}

/// No empty components: no `//`, leading `/` or (unless allowed) trailing `/`.
fn rule06(name: &str, allow_trailing_slash: bool) -> String {
    let mut name = collapse_runs(name, '/', 2, "/");
    if name.starts_with('/') {
        name.remove(0);
    }
    if !allow_trailing_slash && name.ends_with('/') {
        name.pop();
    }
    name
}

/// No trailing `.`.
fn rule07(name: &str, token: &str) -> String {
    match name.strip_suffix('.') {
        Some(_) => format!("{}{token}", name.trim_end_matches('.')),
        None => name.to_owned(),
    }
}

/// Not the single character `@`.
fn rule09(name: &str, token: &str) -> String {
    if name == "@" { token } else { name }.to_owned()
}

/// `check-ref-format --branch`, which also expands `@{-n}`.
fn check_format(runner: &GitRunner, name: &str) -> std::result::Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter branch name.".into());
    }
    let out = runner
        .run(["check-ref-format", "--branch", name])
        .map_err(|e| e.to_string())?;
    if !out.success() {
        return Err(format!("“{name}” is not valid branch name."));
    }
    let name = out.stdout_lossy().trim_end_matches('\n').to_owned();
    // `@{-1}` expands to whatever the previous branch is called.
    if name.starts_with('-') {
        return Err(format!("“{name}” is not valid branch name."));
    }
    Ok(name)
}

/// `path` is a ref inside the directory `dir`.
fn is_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Why `name` cannot be a local branch: it exists, or it and an existing branch each need the
/// other's ref to be a directory (`a` and `a/b`). `replacing` is a branch about to be renamed
/// away, so it is in nobody's way.
fn name_conflict(
    runner: &GitRunner,
    name: &str,
    replacing: Option<&str>,
) -> Result<Option<String>> {
    // Everything that could collide lives under the first component.
    let top = name.split_once('/').map_or(name, |(top, _)| top);
    let pattern = format!("refs/heads/{top}");
    let out = runner.run_ok(["for-each-ref", "--format=%(refname)", &pattern])?;
    let text = out.stdout_lossy();
    for other in text.lines().filter_map(|l| l.strip_prefix("refs/heads/")) {
        if Some(other) == replacing {
            continue;
        }
        if other == name {
            return Ok(Some(format!("a branch named '{name}' already exists")));
        }
        if is_under(other, name) || is_under(name, other) {
            return Ok(Some(format!(
                "a branch named '{other}' exists; cannot create '{name}'"
            )));
        }
    }
    Ok(None)
}

fn check_new_name(
    runner: &GitRunner,
    name: &str,
    replacing: Option<&str>,
) -> std::result::Result<String, String> {
    let name = check_format(runner, name)?;
    match name_conflict(runner, &name, replacing).map_err(|e| e.to_string())? {
        Some(reason) => Err(reason),
        None => Ok(name),
    }
}

/// Checks a name for a new branch: the trimmed (and `@{-n}` expanded) name, or why it cannot be
/// used. [`normalise_branch_name`] repairs most invalid names beforehand.
pub fn validate_branch_name(runner: &GitRunner, name: &str) -> std::result::Result<String, String> {
    check_new_name(runner, name, None)
}

/// [`validate_branch_name`] for renaming the local branch `old`, which may become `old/x`, or
/// lose its last component, as `old` itself is not in the way.
pub fn validate_rename(
    runner: &GitRunner,
    old: &str,
    new: &str,
) -> std::result::Result<String, String> {
    check_new_name(runner, new, Some(old))
}

/// `Commands.Branch`.
fn branch_args<'a>(name: &'a str, start: Option<&'a str>, checkout: bool) -> Vec<&'a str> {
    let mut args = if checkout {
        vec!["checkout", "-b", name]
    } else {
        vec!["branch", name]
    };
    args.extend(start);
    args
}

/// Creates a branch at `start` (a revision; empty for HEAD) and optionally checks it out. As in
/// GE git gets the commit id, so no upstream is set up even if `start` is a remote branch.
///
/// An [`Orphan`] branch is always checked out, whatever `checkout` says; GE's dialog always
/// starts it from HEAD (empty `start`). [`Orphan::ClearFiles`] ignores `start`, as the branch
/// has neither history nor files of it (`switch --orphan` takes none).
pub fn create_branch(
    runner: &GitRunner,
    name: &str,
    start: &str,
    checkout: bool,
    orphan: Orphan,
) -> Result<()> {
    let name = check_format(runner, name).map_err(invalid)?;
    let start = match start {
        "" => None,
        rev => Some(resolve_commit(runner, rev)?.to_hex()),
    };
    if orphan == Orphan::No {
        let mut args = branch_args(&name, start.as_deref(), checkout);
        if checkout {
            args.push("--");
            run_hooked(runner, &args)?;
        } else {
            writer(runner).run_ok(args)?;
        }
        return Ok(());
    }
    let args = orphan_args(&name, start.as_deref(), orphan);
    run_hooked(runner, &args)?;
    Ok(())
}

/// `Commands.CreateOrphan`, or the `switch --orphan` `FormCreateBranch` uses to clear the files.
fn orphan_args<'a>(name: &'a str, start: Option<&'a str>, orphan: Orphan) -> Vec<&'a str> {
    if orphan == Orphan::ClearFiles {
        return vec!["switch", "--orphan", name];
    }
    let mut args = vec!["checkout", "--orphan", name];
    args.extend(start);
    args.push("--");
    args
}

/// What `checkout` does about the local branch of a remote one (`CheckoutNewBranchMode`).
#[derive(Clone, Copy)]
enum NewBranch<'a> {
    DontCreate,
    Create(&'a str, bool),
    Reset(&'a str, bool),
}

/// `Commands.CheckoutBranch` / `Commands.Checkout`.
fn checkout_args<'a>(
    target: &'a str,
    changes: LocalChanges,
    new_branch: NewBranch<'a>,
) -> Vec<&'a str> {
    let mut args = vec!["checkout"];
    match changes {
        LocalChanges::Merge => args.push("--merge"),
        LocalChanges::Reset => args.push("--force"),
        LocalChanges::Keep | LocalChanges::Stash => {}
    }
    match new_branch {
        NewBranch::DontCreate => {}
        NewBranch::Create(name, track) => {
            args.extend(["-b", name, if track { "--track" } else { "--no-track" }]);
        }
        NewBranch::Reset(name, track) => {
            args.extend(["-B", name, if track { "--track" } else { "--no-track" }]);
        }
    }
    args.push(target);
    args
}

fn stash_head(runner: &GitRunner) -> Result<Vec<u8>> {
    Ok(runner
        .run(["rev-parse", "--verify", "--quiet", "refs/stash"])?
        .stdout)
}

/// `git stash push`; `true` if there was something to stash.
fn stash_push(runner: &GitRunner, include_untracked: bool) -> Result<bool> {
    let before = stash_head(runner)?;
    let mut args = vec!["stash", "push"];
    if include_untracked {
        args.push("-u");
    }
    let out = writer(runner).run(&args)?;
    if !out.success() {
        return Err(failed(&args, &out));
    }
    Ok(stash_head(runner)? != before)
}

/// Switches to another branch or revision.
///
/// The target is looked up before anything is touched. A local branch is never created by
/// guessing from a remote one. If git refuses, the error holds its message; with
/// [`LocalChanges::Stash`] the changes then stay stashed (as in GE) and the message says so.
///
/// `include_untracked` (GE's `IncludeUntrackedFilesInAutoStash`, off by default) puts untracked
/// files into that stash too; it has no effect with another `local_changes`.
pub fn checkout(
    runner: &GitRunner,
    target: &CheckoutTarget,
    local_changes: LocalChanges,
    include_untracked: bool,
) -> Result<CheckoutResult> {
    let spec;
    let new_local;
    let (rev, new_branch, detach) = match target {
        CheckoutTarget::Local(name) => {
            if !local_exists(runner, name)? {
                return Err(invalid(format!("no local branch named '{name}'")));
            }
            // `checkout -f` would throw the local changes away.
            if name.starts_with('-') {
                return Err(invalid(format!(
                    "rename the branch '{name}' first: git would take its name for an option"
                )));
            }
            (name.as_str(), NewBranch::DontCreate, false)
        }
        CheckoutTarget::Remote {
            remote_branch,
            new_local: local,
            reset,
            track,
        } => {
            // The full name: a local branch or tag may be called `origin/x` too.
            spec = format!("refs/remotes/{remote_branch}");
            if !ref_exists(runner, &spec)? {
                return Err(invalid(format!("no remote branch named '{remote_branch}'")));
            }
            let new_branch = match local {
                None => NewBranch::DontCreate,
                Some(local) => {
                    new_local = check_format(runner, local).map_err(invalid)?;
                    // git would only refuse after the changes were stashed. An existing branch
                    // is fine if it is to be reset.
                    if local_changes == LocalChanges::Stash
                        && !(*reset && local_exists(runner, &new_local)?)
                        && let Some(reason) = name_conflict(runner, &new_local, None)?
                    {
                        return Err(invalid(reason));
                    }
                    if *reset {
                        NewBranch::Reset(&new_local, *track)
                    } else {
                        NewBranch::Create(&new_local, *track)
                    }
                }
            };
            (spec.as_str(), new_branch, local.is_none())
        }
        CheckoutTarget::Detached(rev) => {
            spec = resolve_commit(runner, rev)?.to_hex();
            (spec.as_str(), NewBranch::DontCreate, true)
        }
    };

    let mut args = checkout_args(rev, local_changes, new_branch);
    if detach {
        args.insert(args.len() - 1, "--detach");
    }
    args.push("--");

    let stashed = local_changes == LocalChanges::Stash && stash_push(runner, include_untracked)?;
    match run_hooked(runner, &args) {
        Ok(output) => Ok(CheckoutResult { output, stashed }),
        Err(GitError::Failed { args, code, stderr }) if stashed => Err(GitError::Failed {
            args,
            code,
            stderr: format!(
                "{stderr}\nYour local changes were stashed; `git stash pop` restores them."
            ),
        }),
        Err(e) => Err(e),
    }
}

/// `git stash pop`, to bring back what [`LocalChanges::Stash`] put away. Call it only after
/// [`CheckoutResult::stashed`]. On a conflict git keeps the stash entry and this fails with its
/// message; the work tree then has conflicts to resolve.
pub fn stash_pop(runner: &GitRunner) -> Result<String> {
    let args = ["stash", "pop"];
    let out = writer(runner).run(args)?;
    if out.success() {
        Ok(printed(&out))
    } else {
        Err(failed(&args, &out))
    }
}

/// The local names GE proposes for checking out `remote_branch` (`origin/topic`), as
/// `FormCheckoutBranch.Branches_SelectedIndexChanged`.
pub fn remote_checkout_names(
    runner: &GitRunner,
    remote_branch: &str,
) -> Result<RemoteCheckoutNames> {
    let remotes = remote_names(runner)?;
    let (remote, branch) = split_remote(remote_branch, &remotes)
        .or_else(|| remote_branch.split_once('/'))
        .ok_or_else(|| invalid(format!("'{remote_branch}' is not a remote branch")))?;

    let branches = list_branches(runner)?;
    let locals: Vec<&str> = branches
        .iter()
        .filter(|b| !b.is_remote)
        .map(|b| b.name.as_str())
        .collect();
    let exists = |name: &str| locals.contains(&name);

    let tracking: Vec<&str> = branches
        .iter()
        .filter(|b| !b.is_remote && b.upstream.as_deref() == Some(remote_branch))
        .map(|b| b.name.as_str())
        .collect();
    let local = if tracking.contains(&branch) {
        branch
    } else {
        tracking.first().copied().unwrap_or(branch)
    };

    let mut custom = format!("{remote}_{branch}");
    let mut number = 2;
    while exists(&custom) {
        custom = format!("{remote}_{local}_{number}");
        number += 1;
    }
    Ok(RemoteCheckoutNames {
        local_exists: exists(local),
        local: local.to_owned(),
        custom,
    })
}

/// Whether every commit of `branch` is in `into` (GE compares with `HEAD`). A local branch name
/// wins over a tag of the same name; otherwise both are revisions.
pub fn is_merged(runner: &GitRunner, branch: &str, into: &str) -> Result<bool> {
    let commit = |name: &str| -> Result<String> {
        let full = format!("refs/heads/{name}");
        let rev = if ref_exists(runner, &full)? {
            &full
        } else {
            name
        };
        Ok(resolve_commit(runner, rev)?.to_hex())
    };
    let (branch, into) = (commit(branch)?, commit(into)?);
    let args = ["merge-base", "--is-ancestor", &branch, &into];
    let out = runner.run(args)?;
    match out.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(failed(&args, &out)),
    }
}

/// The best common ancestor of two revisions; `None` if they have no history in common.
pub fn merge_base(runner: &GitRunner, a: &str, b: &str) -> Result<Option<ObjectId>> {
    let (a, b) = (
        resolve_commit(runner, a)?.to_hex(),
        resolve_commit(runner, b)?.to_hex(),
    );
    let args = ["merge-base", &a, &b];
    let out = runner.run(args)?;
    match out.code {
        Some(0) => Ok(ObjectId::from_hex(out.stdout_lossy().trim().as_bytes())),
        Some(1) => Ok(None),
        _ => Err(failed(&args, &out)),
    }
}

/// git's `error:` / `fatal:` lines without the prefix and the hints.
fn reason(out: &Output) -> String {
    let stderr = out.stderr_lossy();
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.starts_with("hint:"))
        .map(|line| {
            line.strip_prefix("error: ")
                .or_else(|| line.strip_prefix("fatal: "))
                .unwrap_or(line)
        })
        .collect();
    lines.join("\n")
}

/// Deletes local branches, one by one: a branch git keeps is reported with git's reason and the
/// others are still deleted.
///
/// Without `force` (`branch -d`) git keeps a branch that is not fully merged into its upstream,
/// or into HEAD if it has none. GE's dialog instead asks when a branch is not merged into HEAD
/// ([`is_merged`]) and then always forces. git never deletes the branch checked out here or in
/// another worktree, forced or not.
///
/// Remote-tracking branches are not deleted yet (`InvalidInput`, before anything happens).
pub fn delete_branches<S: AsRef<str>>(
    runner: &GitRunner,
    names: &[S],
    force: bool,
) -> Result<DeleteReport> {
    if names.is_empty() {
        return Err(invalid("At least one branch is required."));
    }
    for name in names {
        let name = name.as_ref();
        if name.starts_with("refs/remotes/")
            || (!local_exists(runner, name)?
                && ref_exists(runner, &format!("refs/remotes/{name}"))?)
        {
            return Err(invalid(format!(
                "deleting the remote branch '{name}' is not supported yet"
            )));
        }
    }
    let mut report = DeleteReport::default();
    let delete = if force { "-D" } else { "-d" };
    for name in names {
        let name = name.as_ref();
        let out = writer(runner).run(["branch", delete, "--", name])?;
        if out.success() {
            report.deleted.push(name.to_owned());
        } else {
            report.refused.push((name.to_owned(), reason(&out)));
        }
    }
    Ok(report)
}

/// `Commands.RenameBranch`.
fn rename_args<'a>(old: &'a str, new: &'a str, force: bool) -> [&'a str; 5] {
    let rename = if force { "-M" } else { "-m" };
    ["branch", rename, "--", old, new]
}

/// Renames a local branch; its upstream and reflog move with it. With `force` an existing branch
/// called `new` is **overwritten**. Renaming to the same name does nothing, as in GE.
pub fn rename_branch(runner: &GitRunner, old: &str, new: &str, force: bool) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let new = check_format(runner, new).map_err(invalid)?;
    writer(runner).run_ok(rename_args(old, &new, force))?;
    Ok(())
}

#[cfg(test)]
mod tests;
