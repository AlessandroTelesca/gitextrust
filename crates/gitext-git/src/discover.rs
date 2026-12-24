//! Finding the repository for a path.
//!
//! Port of the discovery done by `GitModule`/`GitDirectoryResolver` (work tree root, git
//! directory, common git directory), done with one `git rev-parse` call instead of probing
//! `.git` files by hand, which is what makes linked worktrees and `GIT_DIR` redirection work.
//!
//! A bare repository has no work tree: [`RepoInfo::work_tree`] is `None` and git runs in the git
//! directory ([`RepoInfo::root`]), where git itself refuses what needs a work tree. Functions of
//! this crate that write files themselves check that there is one. A linked worktree of a bare
//! repository is a work tree like any other.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::error::{GitError, Result};
use crate::object_id::ObjectFormat;
use crate::runner::GitRunner;

/// Where a repository lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    /// Root of the work tree (`--show-toplevel`); `None` for a bare repository.
    pub work_tree: Option<PathBuf>,
    /// The git directory of this work tree (`--absolute-git-dir`). For a linked worktree this is
    /// `<main>/.git/worktrees/<name>`.
    pub git_dir: PathBuf,
    /// The common git directory shared by all worktrees (`--git-common-dir`); equal to
    /// [`git_dir`](Self::git_dir) for a normal repository. Refs, objects and `config` live here.
    pub common_dir: PathBuf,
    /// The hash the objects are named with.
    pub object_format: ObjectFormat,
}

impl RepoInfo {
    /// `true` for a repository without a work tree.
    pub fn is_bare(&self) -> bool {
        self.work_tree.is_none()
    }

    /// The folder of the repository: the work tree, or the git directory of a bare repository,
    /// which is not to be treated as a work tree.
    pub fn root(&self) -> &Path {
        self.work_tree.as_deref().unwrap_or(&self.git_dir)
    }

    /// `true` for a linked worktree (created with `git worktree add`).
    pub fn is_linked_worktree(&self) -> bool {
        self.git_dir != self.common_dir
    }

    /// A read-only [`GitRunner`] rooted at [`root`](Self::root).
    pub fn runner(&self) -> GitRunner {
        GitRunner::new(self.root())
    }
}

/// Fails if the runner's directory is not inside a work tree. For what writes files itself: in a
/// bare repository they would land in the git directory.
pub(crate) fn require_work_tree(runner: &GitRunner) -> Result<()> {
    let out = runner.run_ok(["rev-parse", "--is-inside-work-tree"])?;
    if out.stdout.starts_with(b"true") {
        return Ok(());
    }
    Err(crate::sequencer::invalid(
        "this repository has no work tree",
    ))
}

/// Finds the repository containing `path` (the path itself or any parent may be the work tree
/// root, or the repository itself if it is bare).
///
/// Errors: [`GitError::NotARepository`] outside any repository (or if `path` does not exist as a
/// directory: [`GitError::Io`] with `NotFound`), [`GitError::Failed`] for anything else git
/// rejects (for example "dubious ownership" or `safe.bareRepository`; the message is in
/// `stderr`).
///
/// Needs git 2.31 or newer (`--path-format=absolute`).
pub fn discover(path: impl AsRef<Path>) -> Result<RepoInfo> {
    let path = path.as_ref();
    if !path.is_dir() {
        return Err(GitError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} is not a directory", path.display()),
        )));
    }
    let runner = GitRunner::new(path);
    // --show-toplevel is asked last: in a bare repository it fails after the rest is answered.
    const OPTIONS: [&str; 5] = [
        "--is-bare-repository",
        "--show-object-format",
        "--absolute-git-dir",
        "--git-common-dir",
        "--show-toplevel",
    ];
    let mut args = vec!["rev-parse", "--path-format=absolute"];
    args.extend(OPTIONS);
    let out = runner.run(args)?;
    let bare = out.stdout.starts_with(b"true\n");
    if out.success() || bare {
        let wanted = &OPTIONS[..if bare { 4 } else { 5 }];
        let bad = || GitError::Parse("unexpected rev-parse output".into());
        // One line each. More of them: a path has a line break, so each is asked for alone,
        // or another directory would be taken for the repository.
        let lines = out.stdout.iter().filter(|&&b| b == b'\n').count();
        let answers: Vec<Vec<u8>> = if lines == wanted.len() {
            out.stdout
                .split(|&b| b == b'\n')
                .take(lines)
                .map(<[u8]>::to_vec)
                .collect()
        } else {
            wanted
                .iter()
                .map(|option| {
                    let out = runner.run_ok(["rev-parse", "--path-format=absolute", option])?;
                    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
                    Ok(line.to_vec())
                })
                .collect::<Result<_>>()?
        };
        let folder = |at: usize| {
            answers
                .get(at)
                .filter(|line| !line.is_empty())
                .map(|line| PathBuf::from(std::ffi::OsStr::from_bytes(line)))
                .ok_or_else(bad)
        };
        let object_format = answers
            .get(1)
            .and_then(|name| ObjectFormat::from_name(name))
            .ok_or_else(bad)?;
        return Ok(RepoInfo {
            work_tree: if bare { None } else { Some(folder(4)?) },
            git_dir: folder(2)?,
            common_dir: folder(3)?,
            object_format,
        });
    }

    let stderr = out.stderr_lossy();
    if stderr.contains("not a git repository") {
        return Err(GitError::NotARepository {
            path: path.to_owned(),
            stderr,
        });
    }
    Err(GitError::Failed {
        args: format!("rev-parse {}", OPTIONS.join(" ")),
        code: out.code,
        stderr,
    })
}
