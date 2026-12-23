//! Finding the repository for a path.
//!
//! Port of the discovery done by `GitModule`/`GitDirectoryResolver` (work tree root, git
//! directory, common git directory), done with one `git rev-parse` call instead of probing
//! `.git` files by hand, which is what makes linked worktrees and `GIT_DIR` redirection work.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::error::{GitError, Result};
use crate::runner::GitRunner;

/// Where a repository lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    /// Root of the work tree (`--show-toplevel`).
    pub work_tree: PathBuf,
    /// The git directory of this work tree (`--absolute-git-dir`). For a linked worktree this is
    /// `<main>/.git/worktrees/<name>`.
    pub git_dir: PathBuf,
    /// The common git directory shared by all worktrees (`--git-common-dir`); equal to
    /// [`git_dir`](Self::git_dir) for a normal repository. Refs, objects and `config` live here.
    pub common_dir: PathBuf,
}

impl RepoInfo {
    /// `true` for a linked worktree (created with `git worktree add`).
    pub fn is_linked_worktree(&self) -> bool {
        self.git_dir != self.common_dir
    }

    /// A read-only [`GitRunner`] rooted at the work tree.
    pub fn runner(&self) -> GitRunner {
        GitRunner::new(&self.work_tree)
    }
}

/// Finds the repository containing `path` (the path itself or any parent may be the work tree
/// root).
///
/// Errors: [`GitError::NotARepository`] outside any repository (or if `path` does not exist as a
/// directory: [`GitError::Io`] with `NotFound`), [`GitError::BareRepository`] for bare
/// repositories (not supported yet), [`GitError::Failed`] for anything else git rejects (for
/// example "dubious ownership"; the message is in `stderr`).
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
    const OPTIONS: [&str; 3] = ["--show-toplevel", "--absolute-git-dir", "--git-common-dir"];
    let mut args = vec!["rev-parse", "--path-format=absolute"];
    args.extend(OPTIONS);
    let out = runner.run(args)?;
    if out.success() {
        let path = |line: &[u8]| {
            (!line.is_empty())
                .then(|| PathBuf::from(std::ffi::OsStr::from_bytes(line)))
                .ok_or_else(|| GitError::Parse("unexpected rev-parse output".into()))
        };
        // One line each. More of them: a path has a line break, so each is asked for alone,
        // or another directory would be taken for the repository.
        let lines = out.stdout.iter().filter(|&&b| b == b'\n').count();
        let [work_tree, git_dir, common_dir] = if lines == OPTIONS.len() {
            let mut lines = out.stdout.split(|&b| b == b'\n');
            [(); 3].map(|()| path(lines.next().unwrap_or_default()))
        } else {
            OPTIONS.map(|option| {
                let out = runner.run_ok(["rev-parse", "--path-format=absolute", option])?;
                path(out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout))
            })
        };
        return Ok(RepoInfo {
            work_tree: work_tree?,
            git_dir: git_dir?,
            common_dir: common_dir?,
        });
    }

    let stderr = out.stderr_lossy();
    if stderr.contains("not a git repository") {
        return Err(GitError::NotARepository {
            path: path.to_owned(),
            stderr,
        });
    }
    // --show-toplevel fails in a bare repository (and inside a .git directory).
    let probe = runner.run(["rev-parse", "--is-bare-repository", "--absolute-git-dir"])?;
    if probe.success() {
        let text = probe.stdout_lossy();
        let mut lines = text.lines();
        if lines.next() == Some("true") {
            let git_dir = lines.next().map(PathBuf::from).unwrap_or_default();
            return Err(GitError::BareRepository { git_dir });
        }
    }
    Err(GitError::Failed {
        args: "rev-parse --show-toplevel --absolute-git-dir --git-common-dir".into(),
        code: out.code,
        stderr,
    })
}
