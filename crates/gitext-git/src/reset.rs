//! Resetting the current branch, and moving another one without checking it out.
//!
//! Port of `Commands.Reset`, `FormResetCurrentBranch` and `FormResetAnotherBranch`.
//!
//! [`ResetMode::Hard`] is the only thing in this crate that runs `git reset --hard`, and only
//! because the caller asked for it: show what [`reset_preview`] says first.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::branch::is_merged;
use crate::commit::printed;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::remote::git_paths;
use crate::runner::GitRunner;
use crate::sequencer::{commit_id, invalid};
use crate::status::{StatusOptions, status};
use crate::worktrees::list_worktrees;

/// What `git reset` does besides moving the branch. There is deliberately no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    /// Nothing: index and work tree stay, the undone changes are staged.
    Soft,
    /// The index becomes the target; the work tree stays.
    Mixed,
    /// Index and work tree become the target, keeping uncommitted changes of other files;
    /// refused if a file with such changes differs between HEAD and the target.
    Keep,
    /// As [`Keep`](Self::Keep), but staged changes are dropped (and it can abort a merge);
    /// refused if a file has unstaged changes and would have to be updated.
    Merge,
    /// Index and work tree become the target. **All uncommitted changes of tracked files are
    /// lost, and untracked files where the target has files are overwritten.**
    Hard,
}

impl ResetMode {
    fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Keep => "--keep",
            ResetMode::Merge => "--merge",
            ResetMode::Hard => "--hard",
        }
    }
}

/// A successful [`reset`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetResult {
    /// Where HEAD was: `git reset <old_head>` goes back. `None` on an unborn branch.
    pub old_head: Option<ObjectId>,
    /// Where it is now.
    pub new_head: ObjectId,
    /// What git and the hooks printed.
    pub output: String,
}

/// A commit a reset would leave without any ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreachableCommit {
    /// The commit.
    pub id: ObjectId,
    /// Its subject.
    pub subject: String,
}

/// What resetting to a commit would do, for the warning of a UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetPreview {
    /// HEAD now; `None` on an unborn branch.
    pub head: Option<ObjectId>,
    /// The commit the revision names.
    pub target: ObjectId,
    /// Tracked files with staged, unstaged or conflicted changes. [`ResetMode::Hard`] loses
    /// these. Includes changed files git was told to overlook (`assume-unchanged`, and
    /// `skip-worktree` ones where the target differs), which [`status`](fn@crate::status)
    /// does not show.
    pub uncommitted: Vec<PathBuf>,
    /// Untracked (or ignored) files and directories where the target has files.
    /// [`ResetMode::Hard`] overwrites them.
    pub overwritten_untracked: Vec<PathBuf>,
    /// Commits of HEAD that no branch, tag, other ref or work tree would keep, newest first
    /// (any mode; only the reflog remembers them).
    pub unreachable: Vec<UnreachableCommit>,
}

fn head(runner: &GitRunner) -> Result<Option<ObjectId>> {
    let out = runner.run(["rev-parse", "--verify", "--quiet", "HEAD"])?;
    Ok(ObjectId::from_hex(out.stdout.trim_ascii()))
}

fn current_ref(runner: &GitRunner) -> Result<Option<String>> {
    let out = runner.run(["symbolic-ref", "--quiet", "HEAD"])?;
    Ok(out.success().then(|| out.stdout_lossy().trim().to_owned()))
}

fn unreachable(
    runner: &GitRunner,
    head: ObjectId,
    target: ObjectId,
) -> Result<Vec<UnreachableCommit>> {
    let current = current_ref(runner)?;
    let mut revisions = format!("{head}\n^{target}\n");
    let refs = runner.run_ok(["for-each-ref", "--format=%(objectname) %(refname)"])?;
    for line in refs.stdout_lossy().lines() {
        // The stash is no place a user looks for commits, and dropping it drops them.
        if let Some((id, name)) = line.split_once(' ')
            && Some(name) != current.as_deref()
            && name != "refs/stash"
        {
            revisions.push_str(&format!("^{id}\n"));
        }
    }
    // Detached HEADs of the other work trees hold commits too.
    for worktree in list_worktrees(runner)? {
        if !worktree.current
            && let Some(id) = worktree.head
        {
            revisions.push_str(&format!("^{id}\n"));
        }
    }
    let out = runner.run_ok_with_input(
        [
            "log",
            "--stdin",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--format=%H %s",
        ],
        revisions.as_bytes(),
    )?;
    Ok(out
        .stdout_lossy()
        .lines()
        .filter_map(|line| {
            let (id, subject) = line.split_once(' ')?;
            Some(UnreachableCommit {
                id: id.parse().ok()?,
                subject: subject.to_owned(),
            })
        })
        .collect())
}

fn holds_untracked(runner: &GitRunner, directory: &Path) -> Result<bool> {
    let args: [&OsStr; 5] = [
        "ls-files".as_ref(),
        "-z".as_ref(),
        "--others".as_ref(),
        "--".as_ref(),
        directory.as_os_str(),
    ];
    let out = runner
        .clone()
        .with_env("GIT_LITERAL_PATHSPECS", "1")
        .run_ok(args)?;
    Ok(!out.stdout.is_empty())
}

/// What is where a file of `target` would be created.
fn overwritten(runner: &GitRunner, target: ObjectId) -> Result<Vec<PathBuf>> {
    // In the target but not in the index: everything there now is not tracked.
    let out = runner.run_ok([
        "diff-index",
        "--cached",
        "--name-only",
        "--no-renames",
        "--diff-filter=D",
        "-z",
        &target.to_hex(),
        "--",
    ])?;
    let root = runner.cwd();
    let mut found: Vec<PathBuf> = Vec::new();
    for name in out.stdout.split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let file = path::from_bytes(name);
        // The first part of the path that is not a directory, or the path itself.
        let mut parts: Vec<&Path> = file.ancestors().collect();
        parts.reverse();
        for part in parts.into_iter().filter(|p| !p.as_os_str().is_empty()) {
            let Ok(metadata) = root.join(part).symlink_metadata() else {
                break;
            };
            if part == file || !metadata.is_dir() {
                // A directory with nothing but tracked files is nothing to warn about.
                let lost = !metadata.is_dir() || holds_untracked(runner, part)?;
                if lost && !found.iter().any(|f| f == part) {
                    found.push(part.to_owned());
                }
                break;
            }
        }
    }
    Ok(found)
}

/// What has to go before git can write `file`: a parent that is not a directory, or a directory
/// holding something where the file belongs; for a `submodule`, anything but a directory.
fn obstruction(runner: &GitRunner, file: &Path, submodule: bool) -> Result<Option<PathBuf>> {
    let mut parts: Vec<&Path> = file.ancestors().collect();
    parts.reverse();
    for part in parts.into_iter().filter(|p| !p.as_os_str().is_empty()) {
        let Ok(metadata) = runner.cwd().join(part).symlink_metadata() else {
            break;
        };
        let lost = match (part == file, submodule) {
            (false, _) => !metadata.is_dir(),
            (true, true) => !metadata.is_dir(),
            (true, false) => metadata.is_dir() && holds_untracked(runner, part)?,
        };
        if lost {
            return Ok(Some(part.to_owned()));
        }
    }
    Ok(None)
}

/// The changed files whose changes git was told not to look at, also those with something else
/// in their place; with a `target`, as far as `reset --hard` to it can touch them.
pub(crate) fn overlooked(runner: &GitRunner, target: Option<ObjectId>) -> Result<Vec<PathBuf>> {
    let listed = runner.run_ok(["ls-files", "-v", "--stage", "-z"])?.stdout;
    // `<tag> <mode> <object> <stage>\t<path>`: a lower case tag is assume-unchanged, `S`
    // skip-worktree.
    let mut flagged: Vec<(&[u8], bool, bool)> = listed
        .split(|&b| b == 0)
        .filter_map(|record| {
            let tab = record.iter().position(|&b| b == b'\t')?;
            let (&tag, info) = record[..tab].split_first()?;
            let skipped = tag.eq_ignore_ascii_case(&b's');
            let submodule = info.starts_with(b" 160000 ");
            (skipped || tag.is_ascii_lowercase()).then_some((
                &record[tab + 1..],
                skipped,
                submodule,
            ))
        })
        .collect();
    if let Some(target) = target
        && flagged.iter().any(|&(_, skipped, _)| skipped)
    {
        // A skipped file is left alone while the target has what the index has.
        let out = runner.run_ok([
            "diff-index",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            &target.to_hex(),
            "--",
        ])?;
        let differs: HashSet<&[u8]> = out.stdout.split(|&b| b == 0).collect();
        flagged.retain(|&(name, skipped, _)| !skipped || differs.contains(name));
    }
    let mut replaced = Vec::new();
    let mut hidden: Vec<(&[u8], bool)> = Vec::new();
    for (name, skipped, submodule) in flagged {
        let file = path::from_bytes(name);
        if obstruction(runner, &file, submodule)?.is_some() {
            replaced.push(file);
        } else if runner
            .cwd()
            .join(&file)
            .symlink_metadata()
            .is_ok_and(|m| !m.is_dir())
        {
            hidden.push((name, skipped));
        }
    }
    if hidden.is_empty() {
        return Ok(replaced);
    }

    // Look with the bits cleared, in a copy of the index.
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        "gitextrust-preview-index-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let mut files = git_paths(runner, &["index", &name])?.into_iter();
    let (index, copy) = (
        files.next().unwrap_or_default(),
        std::path::absolute(files.next().unwrap_or_default())?,
    );
    std::fs::copy(index, &copy)?;
    let changed = changed_without_bits(runner, &copy, &hidden);
    let _ = std::fs::remove_file(&copy);
    replaced.extend(changed?);
    Ok(replaced)
}

fn changed_without_bits(
    runner: &GitRunner,
    index: &Path,
    hidden: &[(&[u8], bool)],
) -> Result<Vec<PathBuf>> {
    let runner = runner
        .clone()
        .with_read_only(false)
        .with_env("GIT_INDEX_FILE", index);
    let mut names = Vec::new();
    for &(name, _) in hidden {
        names.extend_from_slice(name);
        names.push(0);
    }
    for flag in ["--no-assume-unchanged", "--no-skip-worktree"] {
        runner.run_ok_with_input(["update-index", flag, "-z", "--stdin"], &names)?;
    }
    // Fails where files differ, which is what is asked next.
    runner.run(["update-index", "-q", "--refresh"])?;
    let out = runner.run_ok(["diff-files", "--name-only", "-z", "--ignore-submodules=all"])?;
    let changed: HashSet<&[u8]> = out.stdout.split(|&b| b == 0).collect();
    Ok(hidden
        .iter()
        .filter(|(name, _)| changed.contains(name))
        .map(|&(name, _)| path::from_bytes(name))
        .collect())
}

/// Looks at what resetting to `target` would lose, changing nothing. `runner` must be rooted at
/// the work tree. Blocks; a long history takes a while.
pub fn reset_preview(runner: &GitRunner, target: &str) -> Result<ResetPreview> {
    let target = commit_id(runner, target)?;
    let head = head(runner)?;
    let options = StatusOptions {
        untracked: false,
        ignored: false,
    };
    let mut uncommitted: Vec<PathBuf> = status(runner, &options)?
        .entries
        .into_iter()
        .filter(|e| e.staged.is_some() || e.unstaged.is_some() || e.conflict.is_some())
        .map(|e| e.path)
        .collect();
    for path in overlooked(runner, Some(target))? {
        if !uncommitted.contains(&path) {
            uncommitted.push(path);
        }
    }
    // `overwritten` looks at what the index has not; here something took a tracked file's place.
    let mut overwritten_untracked = overwritten(runner, target)?;
    for path in &uncommitted {
        if let Some(part) = obstruction(runner, path, false)?
            && !overwritten_untracked.contains(&part)
        {
            overwritten_untracked.push(part);
        }
    }
    Ok(ResetPreview {
        head,
        target,
        uncommitted,
        overwritten_untracked,
        unreachable: match head {
            Some(head) => unreachable(runner, head, target)?,
            None => Vec::new(),
        },
    })
}

/// `git reset --<mode> <target>`: moves the current branch (or a detached HEAD) to `target`.
/// Blocks.
///
/// [`ResetMode::Hard`] destroys uncommitted work, see [`reset_preview`]. git refusing
/// (`--keep`, `--merge`, `--soft` during a merge) is [`GitError::Failed`] with its message and
/// changes nothing.
pub fn reset(runner: &GitRunner, target: &str, mode: ResetMode) -> Result<ResetResult> {
    let new_head = commit_id(runner, target)?;
    let old_head = head(runner)?;
    let id = new_head.to_hex();
    let args = ["reset", mode.flag(), &id, "--"];
    let out = runner
        .clone()
        .with_read_only(false)
        .with_user_locale()
        .run(args)?;
    if !out.success() {
        return Err(GitError::Failed {
            args: args.join(" "),
            code: out.code,
            stderr: printed(&out),
        });
    }
    Ok(ResetResult {
        old_head,
        new_head,
        output: printed(&out),
    })
}

/// A successful [`move_branch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedBranch {
    /// Where the branch was.
    pub old: ObjectId,
    /// Where it is now.
    pub new: ObjectId,
}

/// The work tree that has the local `branch` checked out, or is rebasing (also with
/// `--update-refs`) or bisecting it; this one included.
pub fn branch_checked_out_in(runner: &GitRunner, branch: &str) -> Result<Option<PathBuf>> {
    let short = branch.strip_prefix("refs/heads/").unwrap_or(branch);
    let full = format!("refs/heads/{short}");
    let trees = list_worktrees(runner)?;
    if let Some(tree) = trees.iter().find(|w| w.branch.as_deref() == Some(short)) {
        return Ok(Some(tree.path.clone()));
    }
    // A rebase or bisect detaches HEAD but still holds the branch.
    let common = runner.run_ok(["rev-parse", "--git-common-dir"])?;
    let common = runner
        .cwd()
        .join(path::from_bytes(common.stdout.trim_ascii_end()));
    let mut directories = vec![common.clone()];
    if let Ok(linked) = std::fs::read_dir(common.join("worktrees")) {
        directories.extend(linked.flatten().map(|e| e.path()));
    }
    for directory in directories {
        let holds = |file: &str, name: &str| {
            std::fs::read_to_string(directory.join(file)).is_ok_and(|t| t.trim() == name)
        };
        // The branches `--update-refs` moves when the rebase is done: name, old and new id.
        let updated = std::fs::read_to_string(directory.join("rebase-merge/update-refs"))
            .is_ok_and(|t| t.lines().any(|line| line == full));
        if updated
            || holds("rebase-merge/head-name", &full)
            || holds("rebase-apply/head-name", &full)
            || holds("BISECT_START", short)
        {
            // `gitdir` of a linked work tree names the `.git` file in it.
            let tree = std::fs::read(directory.join("gitdir")).ok().and_then(|g| {
                path::from_bytes(g.trim_ascii_end())
                    .parent()
                    .map(Path::to_owned)
            });
            let tree = tree.or_else(|| trees.first().map(|w| w.path.clone()));
            return Ok(Some(tree.unwrap_or(directory)));
        }
    }
    Ok(None)
}

/// Points the local `branch` at `target` without checking it out (`update-ref`, only if the
/// branch is still where it was read).
///
/// Without `force` only a fast-forward: check with
/// [`is_merged`]`(branch, target)` whether to ask. [`InvalidInput`](std::io::ErrorKind) if it is
/// not a local branch, is checked out (or being rebased or bisected) in any work tree, or the
/// move is not a fast-forward and not forced. [`MovedBranch::old`] is what to move back to.
pub fn move_branch(
    runner: &GitRunner,
    branch: &str,
    target: &str,
    force: bool,
) -> Result<MovedBranch> {
    let short = branch.strip_prefix("refs/heads/").unwrap_or(branch);
    let full = format!("refs/heads/{short}");
    let exists = runner.run(["show-ref", "--verify", "--quiet", &full])?;
    if !exists.success() {
        return Err(invalid(format!("'{short}' is not a local branch")));
    }
    let old = commit_id(runner, &full)?;
    let new = commit_id(runner, target)?;
    if let Some(tree) = branch_checked_out_in(runner, short)? {
        return Err(invalid(format!(
            "branch '{short}' is checked out in '{}'",
            tree.display()
        )));
    }
    if !force && !is_merged(runner, &full, &new.to_hex())? {
        return Err(invalid(format!(
            "moving '{short}' to {new} is not a fast-forward"
        )));
    }
    let message = format!("reset: moving to {new}");
    runner.clone().with_read_only(false).run_ok([
        "update-ref",
        "-m",
        &message,
        &full,
        &new.to_hex(),
        &old.to_hex(),
    ])?;
    Ok(MovedBranch { old, new })
}
