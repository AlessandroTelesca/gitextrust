//! The git commands of this process that may write and have not ended: what quitting the
//! application would stop halfway.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

static RUNNING: Mutex<Vec<(u64, RunningGit)>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A git command that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningGit {
    /// git's subcommand: `merge`, `fetch`, ...
    pub command: String,
    /// The directory it runs in.
    pub cwd: PathBuf,
}

/// Lists a command until it is dropped.
#[derive(Debug)]
pub(crate) struct Listed(u64);

impl Drop for Listed {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|(id, _)| *id != self.0);
    }
}

/// Subcommands that change nothing and may take long, whichever runner starts them.
const READS: [&str; 5] = ["ls-remote", "status", "diff", "log", "rev-list"];

/// List `command`, which runs in `cwd`, unless it only reads.
pub(crate) fn list(command: &Command, cwd: PathBuf) -> Option<Listed> {
    let mut args = command.get_args();
    let name = loop {
        match args.next()?.to_str()? {
            "--no-pager" => {}
            "-c" => {
                args.next();
            }
            name => break name,
        }
    };
    if READS.map(OsStr::new).contains(&OsStr::new(name)) {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let git = RunningGit {
        command: name.to_owned(),
        cwd,
    };
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    running.push((id, git));
    Some(Listed(id))
}

/// The commands running now that may write, oldest first: those of runners that are not
/// read-only, the operations with progress among them.
pub fn running_writes() -> Vec<RunningGit> {
    let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    running.iter().map(|(_, git)| git.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_are_listed_while_they_run_and_reads_are_not() {
        let cwd = PathBuf::from("/nowhere/running-test");
        let listed = |args: &[&str]| {
            let mut command = Command::new("git");
            command.arg("--no-pager").args(args);
            list(&command, cwd.clone())
        };
        let names = || {
            let here = running_writes().into_iter().filter(|g| g.cwd == cwd);
            here.map(|g| g.command).collect::<Vec<_>>()
        };
        let merge = listed(&["-c", "rerere.enabled=false", "merge", "topic"]);
        assert!(listed(&["ls-remote", "origin"]).is_none());
        assert_eq!(names(), ["merge"]);
        drop(merge);
        assert!(names().is_empty());
    }
}
