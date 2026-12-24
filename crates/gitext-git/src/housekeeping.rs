//! Git for the built-in plugins: branches that can go (GE's `DeleteUnusedBranches`), remote
//! branches without a local one (`CreateLocalBranches`) and the command of the periodic
//! background fetch (`BackgroundFetch`), which must never ask anything.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::remote::{self, Secrets};
use crate::{
    CancelToken, GitError, GitRunner, ObjectId, RemoteContext, RemoteResult, Result, list_branches,
    list_remotes, list_worktrees,
};

/// What to list with [`unused_branches`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnusedQuery {
    /// The remote-tracking branches of this remote instead of the local branches.
    pub remote: Option<String>,
    /// The branch the others should be merged into; empty means `HEAD`.
    pub reference: String,
    /// List those that are not merged into it too.
    pub include_unmerged: bool,
}

/// A branch that may be deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedBranch {
    /// `topic`, or `origin/topic` for a remote-tracking branch.
    pub name: String,
    /// What it pointed to when it was listed.
    pub id: ObjectId,
    /// The commit date, unix time.
    pub date: i64,
    pub author: String,
    pub subject: String,
    /// Every commit of it is in the reference branch.
    pub merged: bool,
}

fn full_name(query: &UnusedQuery, name: &str) -> String {
    match query.remote {
        Some(_) => format!("refs/remotes/{name}"),
        None => format!("refs/heads/{name}"),
    }
}

fn line_of(runner: &GitRunner, args: &[&str]) -> Result<Option<String>> {
    let out = runner.run(args)?;
    Ok(out
        .success()
        .then(|| out.stdout_lossy().trim().to_owned())
        .filter(|line| !line.is_empty()))
}

fn invalid(message: String) -> GitError {
    GitError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message,
    ))
}

fn ref_exists(runner: &GitRunner, full: &str) -> Result<bool> {
    Ok(runner
        .run(["show-ref", "--verify", "--quiet", full])?
        .success())
}

/// The reference branch: its full name if it is a branch, and its commit. As GE, a short name
/// is a local branch before a remote one.
fn reference(runner: &GitRunner, typed: &str) -> Result<(Option<String>, String)> {
    let typed = typed.trim();
    let typed = if typed.is_empty() { "HEAD" } else { typed };
    let mut full = None;
    if typed == "HEAD" {
        full = line_of(runner, &["symbolic-ref", "--quiet", "HEAD"])?;
    } else if typed.starts_with("refs/") {
        full = Some(typed.to_owned());
    } else {
        for prefix in ["refs/heads/", "refs/remotes/"] {
            let candidate = format!("{prefix}{typed}");
            if ref_exists(runner, &candidate)? {
                full = Some(candidate);
                break;
            }
        }
    }
    // An unborn `HEAD` names a branch that is not there.
    let spec = match &full {
        Some(full) if typed != "HEAD" => full.as_str(),
        _ => typed,
    };
    let commit = format!("{spec}^{{commit}}");
    let args = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &commit,
    ];
    let id = line_of(runner, &args)?
        .ok_or_else(|| invalid(format!("'{typed}' does not name a commit")))?;
    Ok((full, id))
}

/// The local branches git works on, by full name, with why: checked out here or in another
/// worktree, or being rebased or bisected in one.
fn branches_in_use(runner: &GitRunner) -> Result<HashMap<String, String>> {
    let mut used = HashMap::new();
    for worktree in list_worktrees(runner)? {
        if let Some(branch) = &worktree.branch {
            let why = format!("checked out in {}", worktree.path.display());
            used.insert(format!("refs/heads/{branch}"), why);
        }
    }
    if let Some(head) = line_of(runner, &["symbolic-ref", "--quiet", "HEAD"])? {
        used.insert(head, "the current branch".to_owned());
    }
    // A rebase or bisect has detached its worktree, and still works on the branch.
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = PathBuf::from(line_of(runner, &args)?.unwrap_or_default());
    let linked = std::fs::read_dir(common.join("worktrees"));
    let linked = linked.into_iter().flatten().flatten().map(|e| e.path());
    for dir in std::iter::once(common.clone()).chain(linked) {
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        let mut names = vec![
            read("rebase-merge/head-name"),
            read("rebase-apply/head-name"),
        ];
        let bisected = read("BISECT_START");
        if !bisected.trim().is_empty() {
            names.push(format!("refs/heads/{}", bisected.trim()));
        }
        // What `rebase --update-refs` will move.
        names.extend(read("rebase-merge/update-refs").lines().map(str::to_owned));
        for name in names {
            let name = name.trim();
            if name.starts_with("refs/heads/") {
                let why = "used by a rebase or bisect in progress".to_owned();
                used.entry(name.to_owned()).or_insert(why);
            }
        }
    }
    Ok(used)
}

/// The branches that are never offered, by full name: those in use and the reference branch.
/// Of a remote also what stands for those there, and its default branch.
fn protected(
    runner: &GitRunner,
    query: &UnusedQuery,
    reference: Option<&str>,
) -> Result<HashMap<String, String>> {
    let mut kept = branches_in_use(runner)?;
    let current = line_of(runner, &["symbolic-ref", "--quiet", "HEAD"])?;
    if let Some(reference) = reference {
        kept.insert(reference.to_owned(), "the reference branch".to_owned());
    }
    let Some(remote) = &query.remote else {
        return Ok(kept);
    };
    let locals = list_branches(runner)?;
    for own in [current.as_deref(), reference].into_iter().flatten() {
        let Some(short) = own.strip_prefix("refs/heads/") else {
            continue;
        };
        let why = format!("belongs to the branch {short}");
        kept.insert(format!("refs/remotes/{remote}/{short}"), why.clone());
        let upstream = locals
            .iter()
            .find(|b| !b.is_remote && b.name == short)
            .and_then(|b| b.upstream.as_deref());
        if let Some(upstream) = upstream {
            kept.insert(format!("refs/remotes/{upstream}"), why);
        }
    }
    let head = format!("refs/remotes/{remote}/HEAD");
    if let Some(default) = line_of(runner, &["symbolic-ref", "--quiet", &head])? {
        kept.insert(default, format!("the default branch of {remote}"));
    }
    Ok(kept)
}

/// The branches `query` offers for deletion, sorted by name. Never the current branch, one
/// that a worktree has checked out, or the reference branch.
pub fn unused_branches(runner: &GitRunner, query: &UnusedQuery) -> Result<Vec<UnusedBranch>> {
    let (reference_name, reference_id) = reference(runner, &query.reference)?;
    let kept = protected(runner, query, reference_name.as_deref())?;
    let prefix = match &query.remote {
        Some(remote) => format!("refs/remotes/{remote}/"),
        None => "refs/heads/".to_owned(),
    };
    // Remote names may overlap (`a` and `a/b`): a ref belongs to the longest that fits.
    let others: Vec<String> = match &query.remote {
        Some(remote) => list_remotes(runner)?
            .into_iter()
            .map(|r| r.name)
            .filter(|name| name.starts_with(&format!("{remote}/")))
            .map(|name| format!("refs/remotes/{name}/"))
            .collect(),
        None => Vec::new(),
    };
    let merged_arg = format!("--merged={reference_id}");
    let args = ["for-each-ref", "--format=%(refname)", &merged_arg, &prefix];
    let merged: std::collections::HashSet<String> = runner
        .run_ok(args)?
        .stdout_lossy()
        .lines()
        .map(str::to_owned)
        .collect();
    let format = "--format=%(refname)%00%(objectname)%00%(symref)%00%(committerdate:unix)%00\
                  %(authorname)%00%(contents:subject)";
    let out = runner.run_ok(["for-each-ref", format, &prefix])?;
    let mut branches = Vec::new();
    for line in out.stdout_lossy().lines() {
        let fields: Vec<&str> = line.splitn(6, '\0').collect();
        let &[full, id, symref, date, author, subject] = fields.as_slice() else {
            return Err(GitError::Parse(format!("for-each-ref line: {line}")));
        };
        let merged = merged.contains(full);
        if !symref.is_empty()
            || kept.contains_key(full)
            || others.iter().any(|other| full.starts_with(other.as_str()))
            || !(merged || query.include_unmerged)
        {
            continue;
        }
        let name = full
            .strip_prefix("refs/remotes/")
            .or_else(|| full.strip_prefix("refs/heads/"))
            .unwrap_or(full);
        // A ref that is not a commit has no date.
        let (Ok(id), Ok(date)) = (id.parse(), date.parse()) else {
            continue;
        };
        branches.push(UnusedBranch {
            name: name.to_owned(),
            id,
            date,
            author: author.to_owned(),
            subject: subject.to_owned(),
            merged,
        });
    }
    Ok(branches)
}

/// Why `branch`, listed by `query`, is not to be deleted any more; `None` if it still is what
/// the list showed. Ask right before deleting it.
pub fn unused_branch_changed(
    runner: &GitRunner,
    query: &UnusedQuery,
    branch: &UnusedBranch,
) -> Result<Option<String>> {
    let full = full_name(query, &branch.name);
    let commit = format!("{full}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", &commit];
    let now = line_of(runner, &args)?;
    let Some(now) = now else {
        return Ok(Some("it is gone".to_owned()));
    };
    if now != branch.id.to_hex() {
        return Ok(Some(format!("it has moved to {now} since it was listed")));
    }
    let (reference_name, reference_id) = reference(runner, &query.reference)?;
    if let Some(why) = protected(runner, query, reference_name.as_deref())?.remove(&full) {
        return Ok(Some(format!("it is {why}")));
    }
    if branch.merged {
        let id = branch.id.to_hex();
        let args = ["merge-base", "--is-ancestor", &id, &reference_id];
        if !runner.run(args)?.success() {
            let into = &query.reference;
            return Ok(Some(format!("it is not merged into {into} any more")));
        }
    }
    Ok(None)
}

/// Delete the local branch `branch`, listed by `query`, if it still is what the list showed.
/// `Ok(Some(why))`: it was kept. git removes the ref only while it points where the list said,
/// so a commit made meanwhile is never lost.
pub fn delete_unused_branch(
    runner: &GitRunner,
    query: &UnusedQuery,
    branch: &UnusedBranch,
) -> Result<Option<String>> {
    if query.remote.is_some() {
        return Err(invalid("a remote branch is deleted by a push".to_owned()));
    }
    if let Some(why) = unused_branch_changed(runner, query, branch)? {
        return Ok(Some(why));
    }
    let writer = runner.clone().with_read_only(false);
    let full = full_name(query, &branch.name);
    let id = branch.id.to_hex();
    let out = writer.run(["update-ref", "--no-deref", "-d", &full, &id])?;
    if !out.success() {
        return Ok(Some(out.stderr_lossy()));
    }
    // Its upstream and the like, as `git branch -D` does. There may be none.
    let section = format!("branch.{}", branch.name);
    writer.run(["config", "--local", "--remove-section", &section])?;
    Ok(None)
}

/// The branches of `remote` (without the remote's name) that have no local branch of the same
/// name, and those that have one.
pub fn branches_without_local(
    runner: &GitRunner,
    remote: &str,
) -> Result<(Vec<String>, Vec<String>)> {
    let branches = list_branches(runner)?;
    let locals: std::collections::HashSet<&str> = branches
        .iter()
        .filter(|b| !b.is_remote)
        .map(|b| b.name.as_str())
        .collect();
    let prefix = format!("{remote}/");
    let (present, missing) = branches
        .iter()
        .filter(|b| b.is_remote && b.remote.as_deref() == Some(remote))
        .filter_map(|b| b.name.strip_prefix(&prefix))
        .map(str::to_owned)
        .partition(|name| locals.contains(name.as_str()));
    Ok((missing, present))
}

/// `git branch --track <branch> refs/remotes/<remote>/<branch>`. An existing branch is an
/// error, never overwritten.
pub fn create_tracking_branch(runner: &GitRunner, remote: &str, branch: &str) -> Result<()> {
    let start = format!("refs/remotes/{remote}/{branch}");
    let writer = runner.clone().with_read_only(false);
    writer.run_ok(["branch", "--track", "--", branch, &start])?;
    Ok(())
}

/// Run `git <args>` without anybody to ask: no terminal, no askpass program, no window of a
/// credential helper or of ssh. What would ask fails instead. The command is not one of the
/// [running writes](crate::running_writes): quitting does not wait for it or ask about it.
pub fn run_unattended(
    runner: &GitRunner,
    args: &[String],
    cancel: CancelToken,
) -> Result<RemoteResult> {
    let mut runner = runner.clone().unlisted();
    for (key, value) in [
        // Set but empty: git then asks neither `core.askPass` nor `SSH_ASKPASS`.
        ("GIT_ASKPASS", ""),
        ("SSH_ASKPASS", ""),
        ("SSH_ASKPASS_REQUIRE", "never"),
        ("GIT_TERMINAL_PROMPT", "0"),
        // git-credential-manager.
        ("GCM_INTERACTIVE", "never"),
        // Whatever else would open a window.
        ("DISPLAY", ""),
        ("WAYLAND_DISPLAY", ""),
    ] {
        runner = runner.with_env(key, value);
    }
    let mut all = vec!["-c".to_owned(), "credential.interactive=false".to_owned()];
    all.extend_from_slice(args);
    let context = RemoteContext {
        askpass: None,
        cancel,
    };
    let secrets = Secrets::of_repository(&runner, None);
    Ok(remote::run(&runner, &all, &context, &secrets, |_| {})?.0)
}

/// Every ref with what it points to: to tell whether a fetch brought anything.
pub fn ref_state(runner: &GitRunner) -> Result<Vec<u8>> {
    let out = runner.run_ok(["for-each-ref", "--format=%(objectname) %(refname)"])?;
    Ok(out.stdout)
}
