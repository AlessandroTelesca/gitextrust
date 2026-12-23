//! What the tests of merge, rebase, cherry-pick, revert, conflicts and reset share.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use gitext_git::{
    ContinueOptions, GitError, GitRunner, Operation, OperationResult, OperationState, Outcome,
    RemoteContext, StagedWork, abort_operation, continue_operation, list_conflicts,
    operation_state, skip_operation,
};

use super::{Repo, git_cmd};

/// A repository on `main` and the runner the library is tested with.
pub(crate) struct Fx {
    pub(crate) repo: Repo,
    pub(crate) runner: GitRunner,
    pub(crate) root: PathBuf,
}

pub(crate) fn runner(path: &Path) -> GitRunner {
    super::staging::isolated(path).with_env("LC_ALL", "C")
}

pub(crate) fn context() -> RemoteContext {
    RemoteContext::default()
}

/// Everything an abort has to bring back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    head: String,
    commit: String,
    index: String,
    /// `git diff`: work tree against index.
    changes: String,
    untracked: String,
    stashes: String,
}

impl Fx {
    pub(crate) fn new() -> Fx {
        Fx::at(None)
    }

    /// With the work tree in a directory of that name inside the temporary one.
    pub(crate) fn at(name: Option<&str>) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let root = match name {
            Some(name) => dir.path().join(name),
            None => dir.path().to_owned(),
        };
        std::fs::create_dir_all(&root).unwrap();
        let repo = Repo {
            dir,
            clock: 1_600_000_000,
        };
        let fx = Fx {
            runner: runner(&root),
            repo,
            root,
        };
        fx.git(&["init", "-q", "-b", "main"]);
        fx.git(&["config", "core.autocrlf", "false"]);
        fx.git(&["config", "core.safecrlf", "false"]);
        fx
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        super::git_in(&self.root, args)
    }

    /// Runs git and ignores whether it succeeds.
    pub(crate) fn try_git(&self, args: &[&str]) {
        git_cmd(&self.root).args(args).output().unwrap();
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub(crate) fn write(&self, name: &str, content: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub(crate) fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    pub(crate) fn exists(&self, name: impl AsRef<OsStr>) -> bool {
        self.root.join(name.as_ref()).symlink_metadata().is_ok()
    }

    /// Commits the index with a new date; returns the id.
    pub(crate) fn commit(&mut self, message: &str) -> String {
        self.repo.clock += 100;
        let date = format!("{} +0000", self.repo.clock);
        let out = git_cmd(&self.root)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .args(["commit", "-q", "--allow-empty", "-m", message])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        self.head()
    }

    /// Writes the file and commits it as `message`.
    pub(crate) fn change(&mut self, name: &str, content: &str, message: &str) -> String {
        self.write(name, content);
        self.git(&["add", "--", name]);
        self.commit(message)
    }

    pub(crate) fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    pub(crate) fn rev(&self, name: &str) -> String {
        self.git(&["rev-parse", name])
    }

    /// The checked-out branch; `HEAD` when detached.
    pub(crate) fn branch(&self) -> String {
        self.git(&["rev-parse", "--abbrev-ref", "HEAD"])
    }

    /// The subjects from HEAD on, newest first.
    pub(crate) fn subjects(&self, range: &str) -> Vec<String> {
        self.git(&["log", "--format=%s", range])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    pub(crate) fn message(&self, rev: &str) -> String {
        self.git(&["log", "-1", "--format=%B", rev])
    }

    /// Names of the files that differ from HEAD in the index.
    pub(crate) fn staged(&self) -> String {
        self.git(&["diff", "--cached", "--name-only"])
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        Snapshot {
            head: self.branch(),
            commit: self.head(),
            index: self.git(&["ls-files", "--stage"]),
            changes: self.git(&["diff"]),
            untracked: self.git(&["ls-files", "--others"]),
            stashes: self.git(&["stash", "list"]),
        }
    }

    pub(crate) fn state(&self) -> Option<OperationState> {
        operation_state(&self.runner).unwrap()
    }

    pub(crate) fn conflicted(&self) -> Vec<String> {
        list_conflicts(&self.runner)
            .unwrap()
            .iter()
            .map(|f| f.path.display().to_string())
            .collect()
    }

    /// Solves a conflict by writing the file.
    pub(crate) fn solve(&self, name: &str, content: &str) {
        self.write(name, content);
        self.git(&["add", "--", name]);
    }

    pub(crate) fn resume(
        &self,
        operation: Operation,
        options: &ContinueOptions,
    ) -> OperationResult {
        continue_operation(&self.runner, operation, options, &context(), |_| {}).unwrap()
    }

    pub(crate) fn skip(&self, operation: Operation) -> OperationResult {
        skip_operation(
            &self.runner,
            operation,
            StagedWork::Protect,
            &context(),
            |_| {},
        )
        .unwrap()
    }

    pub(crate) fn abort(&self, operation: Operation) -> OperationResult {
        abort_operation(
            &self.runner,
            operation,
            StagedWork::Protect,
            &context(),
            |_| {},
        )
        .unwrap()
    }
}

#[track_caller]
pub(crate) fn expect(result: &OperationResult, outcome: Outcome) {
    assert_eq!(result.outcome, outcome, "{}", result.result.output_log);
}

#[track_caller]
pub(crate) fn state_of(result: &OperationResult) -> &OperationState {
    result
        .state
        .as_ref()
        .unwrap_or_else(|| panic!("nothing in progress: {}", result.result.output_log))
}

/// The message of a refusal of the library itself.
#[track_caller]
pub(crate) fn refused<T: std::fmt::Debug>(result: gitext_git::Result<T>) -> String {
    match result {
        Err(GitError::Io(e)) if e.kind() == ErrorKind::InvalidInput => e.to_string(),
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

/// `main` and `topic` diverged: both change the first line of `f`, `topic` then adds `g`.
pub(crate) fn diverged() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("f", "topic\n", "topic f");
    fx.change("g", "g\n", "topic g");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main f");
    fx
}
