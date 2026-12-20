//! Error type shared by everything in this crate.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Everything that can go wrong while talking to `git`.
#[derive(Debug)]
pub enum GitError {
    /// The `git` executable could not be started (not installed, bad working directory, ...).
    Spawn {
        /// The program that was started.
        program: String,
        /// The OS error.
        source: io::Error,
    },
    /// An I/O error while reading from or waiting for a running `git` process, or on the file system.
    Io(io::Error),
    /// `git` ran and exited with a non-zero status (or was killed by a signal).
    Failed {
        /// The arguments, joined with spaces, for diagnostics.
        args: String,
        /// The exit code, `None` if the process was killed by a signal.
        code: Option<i32>,
        /// What `git` wrote to stderr, lossily decoded and trimmed.
        stderr: String,
    },
    /// The directory is not inside a git repository.
    NotARepository {
        /// The directory that was probed.
        path: PathBuf,
        /// What `git` wrote to stderr.
        stderr: String,
    },
    /// The directory is a bare repository. Bare repositories are not supported yet.
    BareRepository {
        /// The git directory of the bare repository.
        git_dir: PathBuf,
    },
    /// The operation was cancelled through a [`CancelToken`](crate::CancelToken).
    Cancelled,
    /// `git` produced output that this crate cannot parse (e.g. a SHA-256 repository).
    Parse(String),
}

impl GitError {
    /// `true` for [`GitError::Cancelled`]. Callers that cancel on purpose usually swallow this.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, GitError::Cancelled)
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::Spawn { program, source } => write!(f, "cannot start {program}: {source}"),
            GitError::Io(e) => write!(f, "I/O error: {e}"),
            GitError::Failed { args, code, stderr } => {
                match code {
                    Some(c) => write!(f, "git {args} failed with exit code {c}")?,
                    None => write!(f, "git {args} was killed by a signal")?,
                }
                if !stderr.is_empty() {
                    write!(f, ": {stderr}")?;
                }
                Ok(())
            }
            GitError::NotARepository { path, .. } => {
                write!(f, "{} is not inside a git repository", path.display())
            }
            GitError::BareRepository { git_dir } => {
                write!(
                    f,
                    "{} is a bare repository (not supported yet)",
                    git_dir.display()
                )
            }
            GitError::Cancelled => write!(f, "operation cancelled"),
            GitError::Parse(m) => write!(f, "cannot parse git output: {m}"),
        }
    }
}

impl std::error::Error for GitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            GitError::Spawn { source, .. } => Some(source),
            GitError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for GitError {
    fn from(e: io::Error) -> Self {
        GitError::Io(e)
    }
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, GitError>;
