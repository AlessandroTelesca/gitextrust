//! Linked work trees: list, add, remove and prune (`git worktree`).
//!
//! Port of `FormManageWorktree`, `FormCreateWorktree`, `GitModule.GetWorktrees/ParseWorktrees`
//! and `GitUICommands.WorktreeDelete`. Staging in a work tree is a different thing and lives
//! elsewhere in this crate.
//!
//! Every function blocks until git is done ([`add_worktree`] checks out all files and runs the
//! `post-checkout` hook). Mistakes this module finds itself are [`GitError::Io`] with
//! [`InvalidInput`](io::ErrorKind::InvalidInput); what git refuses is [`GitError::Failed`].
//!
//! **This module never deletes a file or directory itself**, only git does.
//!
//! What differs from GE: GE deletes the directory itself where git refuses; here
//! [`remove_worktree`] says why and the caller may force it. GE passes
//! `worktree.useRelativePaths=true`, which with git 2.48 or newer makes the repository
//! unreadable for older gits; here git's configuration decides.

use std::io;
use std::path::{Path, PathBuf};

use crate::commit::printed;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::reset::overlooked;
use crate::runner::{GitRunner, Output};

/// One work tree of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Worktree {
    /// Absolute path; for a bare repository the repository itself.
    pub path: PathBuf,
    /// The checked-out commit; `None` for a bare repository or an unborn branch.
    pub head: Option<ObjectId>,
    /// The checked-out branch, without `refs/heads/`.
    pub branch: Option<String>,
    /// HEAD is detached.
    pub detached: bool,
    /// The main entry of a bare repository, without files.
    pub bare: bool,
    /// `Some` if locked, with the reason (which may be empty).
    pub locked: Option<String>,
    /// `Some` if [`prune_worktrees`] would forget it, with git's reason.
    pub prunable: Option<String>,
    /// The main work tree, which cannot be removed.
    pub main: bool,
    /// The one the runner works in.
    pub current: bool,
}

/// What [`add_worktree`] checks out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeTarget {
    /// An existing local branch that no work tree has checked out.
    Branch(String),
    /// A new branch.
    NewBranch {
        /// Its name.
        name: String,
        /// Where it starts: a revision, or empty for HEAD. No upstream is set up.
        start: String,
    },
    /// A commit, tag or other revision, with HEAD detached.
    Detached(String),
}

/// How hard [`remove_worktree`] tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemoveForce {
    /// Only a clean, unlocked work tree. **Ignored files are deleted with it even so.**
    #[default]
    No,
    /// `--force`: **modified and untracked files are deleted for good.** Also needed for a work
    /// tree with submodules.
    Dirty,
    /// `--force --force`: a locked one too.
    Locked,
}

/// What [`remove_worktree`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum WorktreeRemoval {
    /// Gone.
    Removed,
    /// Nothing happened: it has modified or untracked files (or submodules). git's message.
    /// Ask before using [`RemoveForce::Dirty`].
    Dirty(String),
    /// Nothing happened: it is locked. git's message, with the lock reason. Ask before using
    /// [`RemoveForce::Locked`].
    Locked(String),
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

fn failed(args: &str, out: &Output) -> GitError {
    GitError::Failed {
        args: args.into(),
        code: out.code,
        stderr: printed(out),
    }
}

/// The root of the runner's work tree; `None` in a bare repository.
fn toplevel(runner: &GitRunner) -> Result<Option<PathBuf>> {
    let out = runner.run(["rev-parse", "--path-format=absolute", "--show-toplevel"])?;
    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    Ok((out.success() && !line.is_empty()).then(|| path::from_bytes(line)))
}

fn common_dir(runner: &GitRunner) -> Result<PathBuf> {
    let out = runner.run_ok(["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    Ok(path::from_bytes(line))
}

fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// All work trees, the main one first.
///
/// With git older than 2.36 (no `-z`) a path holding a line break is read wrongly.
pub fn list_worktrees(runner: &GitRunner) -> Result<Vec<Worktree>> {
    let with_z = runner.run(["worktree", "list", "--porcelain", "-z"])?;
    let mut worktrees = match with_z.code {
        Some(0) => parse_worktrees(&with_z.stdout, 0),
        // Usage error: no `-z`.
        Some(129) => {
            let out = runner.run_ok(["worktree", "list", "--porcelain"])?;
            parse_worktrees(&out.stdout, b'\n')
        }
        _ => return Err(failed("worktree list", &with_z)),
    };
    let top = toplevel(runner)?;
    let in_bare = top.is_none();
    // In a bare repository there is no work tree: what is open is the repository itself.
    let current = match top {
        Some(top) => canonical(&top),
        None => canonical(&common_dir(runner)?),
    };
    for worktree in &mut worktrees {
        worktree.current = (!in_bare || worktree.bare)
            && current.is_some()
            && canonical(&worktree.path) == current;
    }
    Ok(worktrees)
}

/// `--porcelain`: `key value` fields ended by `separator`, an empty field between records.
fn parse_worktrees(output: &[u8], separator: u8) -> Vec<Worktree> {
    let mut worktrees: Vec<Worktree> = Vec::new();
    let mut open = false;
    for field in output.split(|&b| b == separator) {
        if field.is_empty() {
            open = false;
            continue;
        }
        let space = field.iter().position(|&b| b == b' ');
        let (key, value) = match space {
            Some(at) => (&field[..at], &field[at + 1..]),
            None => (field, &field[field.len()..]),
        };
        if key == b"worktree" {
            worktrees.push(Worktree {
                path: path::from_bytes(value),
                main: worktrees.is_empty(),
                ..Worktree::default()
            });
            open = true;
            continue;
        }
        let Some(worktree) = worktrees.last_mut().filter(|_| open) else {
            continue;
        };
        // Without `-z` a reason with special characters is quoted.
        let text = || {
            let bytes = match separator {
                0 => value.to_vec(),
                _ => path::unquoted(value),
            };
            String::from_utf8_lossy(&bytes).into_owned()
        };
        match key {
            // All zeros on an unborn branch.
            b"HEAD" => worktree.head = ObjectId::from_hex(value).filter(|id| !id.is_zero()),
            b"branch" => {
                let name = value.strip_prefix(b"refs/heads/").unwrap_or(value);
                worktree.branch = Some(String::from_utf8_lossy(name).into_owned());
            }
            b"bare" => worktree.bare = true,
            b"detached" => worktree.detached = true,
            b"locked" => worktree.locked = Some(text()),
            b"prunable" => worktree.prunable = Some(text()),
            _ => {}
        }
    }
    worktrees
}

/// The path GE proposes for a new work tree: `<main work tree>_<branch>`, `/` as `_`.
pub fn suggested_worktree_path(main: &Path, branch: &str) -> PathBuf {
    let parts: Vec<&str> = branch
        .split(['/', '\0'])
        .filter(|p| !p.is_empty())
        .collect();
    let mut name = main.as_os_str().to_owned();
    name.push("_");
    name.push(parts.join("_").trim_end_matches('.'));
    PathBuf::from(name)
}

fn resolve_commit(runner: &GitRunner, rev: &str) -> Result<String> {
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
        .parse::<ObjectId>()
        .map(|id| id.to_hex())
        .map_err(|_| invalid(format!("'{rev}' does not name a commit")))
}

/// Fails unless `dir` is missing or an empty directory: git would refuse only after it had
/// already made the new branch.
pub(crate) fn check_destination(dir: &Path) -> Result<()> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => match entries.next() {
            None => Ok(()),
            Some(_) => Err(invalid(format!("{} is not empty", dir.display()))),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound && dir.symlink_metadata().is_err() => Ok(()),
        Err(e) => Err(invalid(format!("cannot use {}: {e}", dir.display()))),
    }
}

/// Creates a work tree in `dir` (absolute, or relative to the runner's directory), which must
/// not exist or be empty. Returns what git and the hook printed.
///
/// If git fails after it created the new branch of [`WorktreeTarget::NewBranch`], the branch
/// stays; the error says so.
pub fn add_worktree(runner: &GitRunner, dir: &Path, target: &WorktreeTarget) -> Result<String> {
    if dir.as_os_str().is_empty() {
        return Err(invalid("no directory given"));
    }
    check_destination(&runner.cwd().join(dir))?;
    let mut args: Vec<&std::ffi::OsStr> = vec!["worktree".as_ref(), "add".as_ref()];
    let name;
    let start;
    let new_branch = match target {
        WorktreeTarget::Branch(branch) => {
            let full = format!("refs/heads/{branch}");
            if !runner
                .run(["show-ref", "--verify", "--quiet", &full])?
                .success()
            {
                return Err(invalid(format!("no local branch named '{branch}'")));
            }
            // git would detach HEAD instead of checking such a branch out.
            if branch.starts_with('-') {
                return Err(invalid(format!(
                    "rename the branch '{branch}' first: git would take its name for an option"
                )));
            }
            args.extend(["--".as_ref(), dir.as_os_str(), branch.as_ref()]);
            None
        }
        WorktreeTarget::NewBranch {
            name: wanted,
            start: from,
        } => {
            name = crate::branch::validate_branch_name(runner, wanted).map_err(invalid)?;
            start = resolve_commit(runner, if from.is_empty() { "HEAD" } else { from })?;
            args.extend([
                "-b".as_ref(),
                name.as_ref(),
                "--".as_ref(),
                dir.as_os_str(),
                start.as_ref(),
            ]);
            Some(name.as_str())
        }
        WorktreeTarget::Detached(rev) => {
            start = resolve_commit(runner, rev)?;
            args.extend([
                "--detach".as_ref(),
                "--".as_ref(),
                dir.as_os_str(),
                start.as_ref(),
            ]);
            None
        }
    };
    // The hook runs in the user's locale.
    let out = runner
        .clone()
        .with_read_only(false)
        .with_user_locale()
        .run(&args)?;
    if out.success() {
        return Ok(printed(&out));
    }
    let mut error = failed("worktree add", &out);
    if let (Some(branch), GitError::Failed { stderr, .. }) = (new_branch, &mut error) {
        let full = format!("refs/heads/{branch}");
        if runner
            .run(["show-ref", "--verify", "--quiet", &full])?
            .success()
        {
            stderr.push_str(&format!(
                "\nThe new branch '{branch}' was created and kept."
            ));
        }
    }
    Err(error)
}

/// `git worktree remove`: deletes the directory and forgets the work tree. The branch stays.
///
/// `dir` must be absolute, as [`Worktree::path`] is: git would take a relative one for the end of
/// any work tree's path. Untracked files make a work tree [dirty](WorktreeRemoval::Dirty) even
/// where `status.showUntrackedFiles` hides them, and so do changed files git was told to
/// overlook (`assume-unchanged`, `skip-worktree`), which git itself would delete.
///
/// Refuses the work tree the runner works in (git itself would remove it). git refuses the main
/// one. A work tree whose directory is already gone can be removed too.
pub fn remove_worktree(
    runner: &GitRunner,
    dir: &Path,
    force: RemoveForce,
) -> Result<WorktreeRemoval> {
    if !dir.is_absolute() {
        return Err(invalid("the directory must be an absolute path"));
    }
    if let Some(target) = canonical(dir) {
        let inside = |p: Option<PathBuf>| {
            p.and_then(|p| canonical(&p))
                .is_some_and(|p| p.starts_with(&target))
        };
        if inside(toplevel(runner)?) || inside(Some(runner.cwd().to_owned())) {
            return Err(invalid("cannot remove the work tree that is open"));
        }
    }
    if force == RemoveForce::No
        && let Some(message) = overlooked_changes(runner, dir)?
    {
        return Ok(WorktreeRemoval::Dirty(message));
    }
    // With `status.showUntrackedFiles=no` git would not see the untracked files, and delete them.
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "-c".as_ref(),
        "status.showUntrackedFiles=normal".as_ref(),
        "worktree".as_ref(),
        "remove".as_ref(),
    ];
    match force {
        RemoveForce::No => {}
        RemoveForce::Dirty => args.push("--force".as_ref()),
        RemoveForce::Locked => {
            args.push("--force".as_ref());
            args.push("--force".as_ref());
        }
    }
    args.extend(["--".as_ref(), dir.as_os_str()]);
    let out = runner.clone().with_read_only(false).run(&args)?;
    if out.success() {
        return Ok(WorktreeRemoval::Removed);
    }
    let message = out.stderr_lossy();
    if message.contains("cannot remove a locked working tree") {
        Ok(WorktreeRemoval::Locked(message))
    } else if force == RemoveForce::No
        && (message.contains("contains modified or untracked files")
            || message.contains("containing submodules cannot be"))
    {
        Ok(WorktreeRemoval::Dirty(message))
    } else {
        Err(failed("worktree remove", &out))
    }
}

/// What to say about the linked work tree `dir` if it has changes git does not look at.
fn overlooked_changes(runner: &GitRunner, dir: &Path) -> Result<Option<String>> {
    let target = canonical(dir);
    let linked = target.is_some()
        && dir.join(".git").is_file()
        && list_worktrees(runner)?
            .iter()
            .any(|w| !w.main && canonical(&w.path) == target);
    if !linked {
        return Ok(None);
    }
    let changed = overlooked(&runner.clone().rooted_at(dir), None)?;
    if changed.is_empty() {
        return Ok(None);
    }
    let mut message = format!(
        "'{}' contains changed files git was told to overlook (assume-unchanged or \
         skip-worktree):",
        dir.display()
    );
    for path in changed {
        message.push_str(&format!("\n{}", path.display()));
    }
    Ok(Some(message))
}

/// What only the record of a linked work tree holds (`<common dir>/worktrees/<name>`) and is
/// lost with it, by removing or pruning the work tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeRecord {
    /// The operations in progress there: `merge`, `rebase`, `am`, `cherry-pick`, `revert`,
    /// `bisect`.
    pub operations: Vec<&'static str>,
    /// The commits of changes an autostash set aside: nothing else names them.
    pub autostashes: Vec<ObjectId>,
}

/// The `..` and `.` of `path` taken out, without looking at the file system: a pruned work
/// tree's directory is gone.
fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// The directory git keeps for the linked work tree at `dir`.
fn admin_dir(runner: &GitRunner, dir: &Path) -> Result<PathBuf> {
    let records = common_dir(runner)?.join("worktrees");
    for entry in std::fs::read_dir(&records)? {
        let admin = entry?.path();
        let Ok(link) = std::fs::read(admin.join("gitdir")) else {
            continue;
        };
        let link = link.strip_suffix(b"\n").unwrap_or(&link);
        // `<dir>/.git`, relative to the record with `worktree.useRelativePaths`.
        let link = admin.join(path::from_bytes(link));
        if link
            .parent()
            .is_some_and(|p| normalized(p) == normalized(dir))
        {
            return Ok(admin);
        }
    }
    Err(invalid(format!("no record of {}", dir.display())))
}

/// Reads the record of the linked work tree at `dir` (as [`Worktree::path`]), whether or not
/// the directory still exists.
pub fn worktree_record(runner: &GitRunner, dir: &Path) -> Result<WorktreeRecord> {
    let admin = admin_dir(runner, dir)?;
    let has = |name: &str| admin.join(name).exists();
    let am = has("rebase-apply/applying");
    // Between two steps of a sequence only its list says what is going on.
    let todo = std::fs::read(admin.join("sequencer/todo")).unwrap_or_default();
    let reverting = todo.starts_with(b"revert");
    let operations = [
        ("merge", has("MERGE_HEAD")),
        ("rebase", has("rebase-merge") || has("rebase-apply") && !am),
        ("am", am),
        (
            "cherry-pick",
            has("CHERRY_PICK_HEAD") || !todo.is_empty() && !reverting,
        ),
        ("revert", has("REVERT_HEAD") || reverting),
        ("bisect", has("BISECT_LOG")),
    ];
    let autostashes = [
        "MERGE_AUTOSTASH",
        "rebase-merge/autostash",
        "rebase-apply/autostash",
    ];
    Ok(WorktreeRecord {
        operations: operations.iter().filter(|o| o.1).map(|o| o.0).collect(),
        autostashes: autostashes
            .iter()
            .filter_map(|name| std::fs::read(admin.join(name)).ok())
            .filter_map(|text| ObjectId::from_hex(text.trim_ascii()))
            .collect(),
    })
}

/// `git worktree prune`: forgets the work trees whose directory is gone (locked ones stay).
/// Returns what git says it removed.
pub fn prune_worktrees(runner: &GitRunner) -> Result<String> {
    let args = ["worktree", "prune", "--verbose"];
    let out = runner.clone().with_read_only(false).run(args)?;
    if out.success() {
        Ok(printed(&out))
    } else {
        Err(failed("worktree prune", &out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_without_nul() {
        let text = b"worktree /r/main\nHEAD 1111111111111111111111111111111111111111\n\
            branch refs/heads/main\n\n\
            worktree /r/a b\nHEAD 2222222222222222222222222222222222222222\ndetached\n\
            locked \"why\\nnot\"\n\n\
            worktree /r/gone\nHEAD 0000000000000000000000000000000000000000\n\
            branch refs/heads/x/y\nlocked\nprunable gitdir file points to non-existent location\n\n";
        let found = parse_worktrees(text, b'\n');
        assert_eq!(found.len(), 3);
        assert!(found[0].main && !found[1].main);
        assert_eq!(found[0].branch.as_deref(), Some("main"));
        assert_eq!(found[1].path, Path::new("/r/a b"));
        assert!(found[1].detached && found[1].branch.is_none());
        assert_eq!(found[1].locked.as_deref(), Some("why\nnot"));
        assert_eq!(found[2].head, None);
        assert_eq!(found[2].branch.as_deref(), Some("x/y"));
        assert_eq!(found[2].locked.as_deref(), Some(""));
        assert!(found[2].prunable.is_some());
    }

    #[test]
    fn suggested_path() {
        assert_eq!(
            suggested_worktree_path(Path::new("/r/repo"), "feature//x."),
            Path::new("/r/repo_feature_x")
        );
    }
}
