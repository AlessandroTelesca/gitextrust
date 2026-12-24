//! Create a repository.
//!
//! Port of `FormInit` and `GitModule.Init`. GE runs `git init` on a folder that already is a
//! repository ("Reinitialized"); here that is reported and nothing is done.

use std::io;
use std::path::{Path, PathBuf};

use crate::error::{GitError, Result};
use crate::path;
use crate::runner::GitRunner;

/// The two choices of `FormInit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepositoryKind {
    /// With a work tree.
    #[default]
    Personal,
    /// GE's "Central repository, no working dir": `--bare --shared=all`. This crate cannot open
    /// bare repositories yet.
    Central,
}

/// What [`init_repository`] found or made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitResult {
    /// A new repository.
    Created {
        /// What git printed.
        output: String,
        /// The work tree of the repository the new one is inside of, if any.
        inside: Option<PathBuf>,
    },
    /// The folder already is a repository (its work tree, or a bare repository or git
    /// directory). Nothing was done.
    AlreadyRepository {
        /// Without a work tree.
        bare: bool,
    },
}

fn invalid(message: String) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message))
}

/// What `rev-parse <what>` says in `directory`, `None` outside a repository.
fn parsed(runner: &GitRunner, directory: &Path, what: &str) -> Result<Option<PathBuf>> {
    let out = runner.in_dir(directory).run(["rev-parse", what])?;
    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    Ok(out.success().then(|| path::from_bytes(line)))
}

/// `git init` in `directory`, which is created if missing. `directory` must be absolute. The
/// working directory of `runner` does not matter, but must exist.
pub fn init_repository(
    runner: &GitRunner,
    directory: &Path,
    kind: RepositoryKind,
) -> Result<InitResult> {
    if !directory.is_absolute() {
        return Err(invalid("choose a directory by its full path".into()));
    }
    if directory.exists() && !directory.is_dir() {
        return Err(invalid(format!(
            "cannot create a repository on a file: '{}'",
            directory.display()
        )));
    }
    let mut inside = None;
    // The nearest folder that exists tells what the new one will be inside of.
    let existing = directory.ancestors().find(|a| a.is_dir());
    if let Some(existing) = existing {
        let here = existing == directory;
        if here && parsed(runner, existing, "--git-dir")?.is_some_and(|d| d == Path::new(".")) {
            let bare = parsed(runner, existing, "--is-bare-repository")?;
            return Ok(InitResult::AlreadyRepository {
                bare: bare.is_some_and(|b| b == Path::new("true")),
            });
        }
        inside = parsed(runner, existing, "--show-toplevel")?;
        if here
            && directory.join(".git").exists()
            && inside
                .as_ref()
                .is_some_and(|top| top.canonicalize().ok() == directory.canonicalize().ok())
        {
            return Ok(InitResult::AlreadyRepository { bare: false });
        }
    }
    std::fs::create_dir_all(directory)?;
    let args: &[&str] = match kind {
        RepositoryKind::Personal => &["init"],
        RepositoryKind::Central => &["init", "--bare", "--shared=all"],
    };
    let out = runner
        .in_dir(directory)
        .with_read_only(false)
        .run_ok(args)?;
    Ok(InitResult::Created {
        output: out.stdout_lossy().trim().to_owned(),
        inside,
    })
}
