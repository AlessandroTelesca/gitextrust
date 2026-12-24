//! Running the `git` executable: one-shot and streaming.
//!
//! Port of `GitCommands/Git/Executable.cs` (process start, redirected output, stderr capture,
//! non-zero exit turned into an error) and the environment set up by
//! `GitCommands/Git/EnvironmentConfiguration.cs`. Only the parts relevant to a read-only Linux
//! client are kept; see the crate docs for what was left out.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use crate::cache::{CachedOutput, CommandCache};
use crate::command_log::{self, Logged};
use crate::error::{GitError, Result};
use crate::running::{self, Listed};

/// Stderr kept from a streaming process; the rest is drained and dropped so git never blocks.
const MAX_STDERR: usize = 1 << 20;

/// Locks a mutex, ignoring poisoning (the data is plain state that stays valid).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The captured result of a finished `git` process.
#[derive(Debug, Clone)]
pub struct Output {
    /// Exit code, `None` if the process was killed by a signal.
    pub code: Option<i32>,
    /// Everything written to stdout.
    pub stdout: Vec<u8>,
    /// Everything written to stderr.
    pub stderr: Vec<u8>,
}

impl Output {
    /// `true` if git exited with status 0.
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// Stdout decoded as UTF-8, invalid sequences replaced.
    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Stderr decoded as UTF-8, invalid sequences replaced, trimmed.
    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

/// Runs `git` in a fixed working directory.
///
/// Cheap to clone. Create one per repository with [`GitRunner::new`] and share it between
/// threads (it holds no process state).
///
/// The child environment (mirroring `EnvironmentConfiguration.SetEnvironmentVariables`, reduced
/// to what matters on Linux for non-interactive read-only use):
///
/// * `GIT_TERMINAL_PROMPT=0` - never ask for credentials on a terminal that does not exist.
/// * `LC_ALL=C` - stable, English error messages that callers can match on.
/// * `GIT_OPTIONAL_LOCKS=0` (read-only runners, the default) - the environment form of
///   `--no-optional-locks`, which the C# passes to background `status`/`diff`/`for-each-ref`
///   (`Commands.GetRefs(noLocks: true)`), so browsing never takes `index.lock` from a foreground
///   commit.
///
/// `--no-pager` is always passed. Everything else (`HOME`, `PATH`, `GIT_DIR`, ...) is inherited.
/// The C#'s `SSH_ASKPASS`/`DISPLAY`/`SSH_ASKPASS_REQUIRE` setup is for fetch/push and `TERM=msys`
/// is a Windows workaround; neither is needed for read-only local commands.
#[derive(Debug, Clone)]
pub struct GitRunner {
    program: OsString,
    cwd: PathBuf,
    read_only: bool,
    c_locale: bool,
    /// Left out of the running writes even when it writes.
    unlisted: bool,
    env: Vec<(OsString, OsString)>,
}

impl GitRunner {
    /// A runner for `git` found on `PATH`, with working directory `cwd`, in read-only mode.
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        GitRunner {
            program: OsString::from("git"),
            cwd: cwd.into(),
            read_only: true,
            c_locale: true,
            unlisted: false,
            env: Vec::new(),
        }
    }

    /// Uses a specific git executable instead of the one on `PATH`.
    pub fn with_program(mut self, program: impl Into<OsString>) -> Self {
        self.program = program.into();
        self
    }

    /// Sets read-only mode. When `false`, `GIT_OPTIONAL_LOCKS` is not set (foreground commands
    /// that are allowed to refresh the index).
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Sets an environment variable for every git process of this runner (e.g.
    /// `GIT_AUTHOR_DATE`). Applied last, so it also overrides the variables set by the runner.
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// The same runner, whose commands are not [running writes](crate::running_writes): for
    /// work in the background that may be stopped at any time.
    pub(crate) fn unlisted(mut self) -> Self {
        self.unlisted = true;
        self
    }

    /// The same runner for the work tree (or repository) at `cwd`.
    pub(crate) fn rooted_at(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = cwd.into();
        self
    }

    /// The same runner without `LC_ALL=C`, for commands that run the user's hooks (commit):
    /// a hook written in a scripting language may fail on non-ASCII text in the C locale.
    pub(crate) fn with_user_locale(mut self) -> Self {
        self.c_locale = false;
        self
    }

    /// The same runner, running in another directory.
    pub fn in_dir(&self, cwd: impl Into<PathBuf>) -> Self {
        GitRunner {
            cwd: cwd.into(),
            ..self.clone()
        }
    }

    /// The working directory commands run in.
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The environment variable `key` as the git processes of this runner see it.
    pub(crate) fn env_var(&self, key: &str) -> Option<OsString> {
        let own = self.env.iter().rev().find(|(k, _)| k == key);
        own.map_or_else(|| std::env::var_os(key), |(_, v)| Some(v.clone()))
    }

    pub(crate) fn command<I, S>(&self, args: I) -> (Command, String)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = Command::new(&self.program);
        cmd.current_dir(&self.cwd)
            .arg("--no-pager")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        if self.c_locale {
            cmd.env("LC_ALL", "C");
        }
        if self.read_only {
            cmd.env("GIT_OPTIONAL_LOCKS", "0");
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        for a in args {
            cmd.arg(a.as_ref());
        }
        // For error messages: as in the command log, without secrets.
        let shown = command_log::masked_line(cmd.get_args().skip(1));
        (cmd, shown)
    }

    /// Lists `command` among the [running writes](crate::running_writes) while the result
    /// lives, unless this runner only reads.
    pub(crate) fn listed(&self, command: &Command) -> Option<Listed> {
        if self.read_only || self.unlisted {
            return None;
        }
        running::list(command, self.cwd.clone())
    }

    pub(crate) fn spawn_error(&self, source: io::Error) -> GitError {
        GitError::Spawn {
            program: self.program.to_string_lossy().into_owned(),
            source,
        }
    }

    /// Starts `cmd`, a command of this runner, and waits for it; it is logged.
    fn capture(&self, cmd: &mut Command) -> Result<Output> {
        let mut log = Logged::start(&self.cwd, cmd.get_args());
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = cmd.spawn().map_err(|e| {
            log.not_started();
            self.spawn_error(e)
        })?;
        log.pid(child.id());
        let out = child.wait_with_output()?;
        log.exited(out.status.code());
        Ok(Output {
            code: out.status.code(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    /// Runs git to completion and captures stdout and stderr. A non-zero exit is **not** an
    /// error here, inspect [`Output::code`]; use [`run_ok`](Self::run_ok) for the checked form.
    pub fn run<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, _) = self.command(args);
        let _listed = self.listed(&cmd);
        self.capture(&mut cmd)
    }

    /// Like [`run`](Self::run) but turns a non-zero exit into [`GitError::Failed`].
    pub fn run_ok<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, shown) = self.command(args);
        let _listed = self.listed(&cmd);
        let output = self.capture(&mut cmd)?;
        if output.success() {
            Ok(output)
        } else {
            Err(GitError::Failed {
                args: shown,
                code: output.code,
                stderr: output.stderr_lossy(),
            })
        }
    }

    /// [`run`](Self::run) with `input` written to git's stdin (`git apply -`,
    /// `--pathspec-from-file=-`, `update-index --stdin`). A non-zero exit is not an error.
    pub fn run_with_input<I, S>(&self, args: I, input: &[u8]) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, _) = self.command(args);
        self.feed(&mut cmd, input)
    }

    /// Like [`run_with_input`](Self::run_with_input) but turns a non-zero exit into
    /// [`GitError::Failed`].
    pub fn run_ok_with_input<I, S>(&self, args: I, input: &[u8]) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, shown) = self.command(args);
        let output = self.feed(&mut cmd, input)?;
        if output.success() {
            Ok(output)
        } else {
            Err(GitError::Failed {
                args: shown,
                code: output.code,
                stderr: output.stderr_lossy(),
            })
        }
    }

    /// [`run`](Self::run) without a controlling terminal, see
    /// [`run_ok_with_input_detached`](Self::run_ok_with_input_detached).
    pub(crate) fn run_detached<I, S>(&self, args: I) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, _) = self.command(args);
        crate::remote::detach(&mut cmd);
        let _listed = self.listed(&cmd);
        self.capture(&mut cmd)
    }

    /// [`run_ok_with_input`](Self::run_ok_with_input) without a controlling terminal, as the
    /// operations run: a signing program that would ask on it fails instead of waiting unseen.
    pub(crate) fn run_ok_with_input_detached<I, S>(&self, args: I, input: &[u8]) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, shown) = self.command(args);
        crate::remote::detach(&mut cmd);
        let output = self.feed(&mut cmd, input)?;
        if output.success() {
            Ok(output)
        } else {
            Err(GitError::Failed {
                args: shown,
                code: output.code,
                stderr: output.stderr_lossy(),
            })
        }
    }

    fn feed(&self, cmd: &mut Command, input: &[u8]) -> Result<Output> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let _listed = self.listed(cmd);
        let mut log = Logged::start(&self.cwd, cmd.get_args());
        let mut child = cmd.spawn().map_err(|e| {
            log.not_started();
            self.spawn_error(e)
        })?;
        log.pid(child.id());
        let stdin = child.stdin.take();
        // Written from a second thread: git may fill its output pipes before it read everything.
        let (written, out) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.map_or(Ok(()), |mut s| s.write_all(input)));
            let out = child.wait_with_output();
            (writer.join(), out)
        });
        let out = out?;
        log.exited(out.status.code());
        match written {
            Ok(Err(e)) if e.kind() != io::ErrorKind::BrokenPipe => return Err(e.into()),
            // BrokenPipe: git stopped reading, its exit status says why.
            _ => {}
        }
        Ok(Output {
            code: out.status.code(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    /// [`run_ok`](Self::run_ok) that `token` can stop from another thread: git is killed and the
    /// result is [`GitError::Cancelled`]. Stderr is only reported on failure.
    pub fn run_ok_with<I, S>(&self, args: I, token: CancelToken) -> Result<Output>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut stream = self.stream_with(args, token)?;
        let mut stdout = Vec::new();
        stream.read_to_end(&mut stdout)?;
        stream.finish()?;
        Ok(Output {
            code: Some(0),
            stdout,
            stderr: Vec::new(),
        })
    }

    /// Runs a command whose output can never change (e.g. `log -1 <full sha>`), through `cache`.
    ///
    /// The cache key is the argument list only (not the working directory), so use one
    /// [`CommandCache`] per repository. Only successful runs are stored, as in
    /// `GitModule.GitCommandCache`.
    pub fn run_cached<I, S>(&self, cache: &CommandCache, args: I) -> Result<CachedOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run_cached_with(cache, args, CancelToken::new())
    }

    /// [`run_cached`](Self::run_cached) that `token` can stop, like
    /// [`run_ok_with`](Self::run_ok_with). A cached answer is returned even if it was cancelled.
    pub fn run_cached_with<I, S>(
        &self,
        cache: &CommandCache,
        args: I,
        token: CancelToken,
    ) -> Result<CachedOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<S> = args.into_iter().collect();
        let key = CommandCache::key(args.iter().map(|a| a.as_ref()));
        if let Some(hit) = cache.get(&key) {
            command_log::cached(&self.cwd, args.iter().map(|a| a.as_ref()));
            return Ok(hit);
        }
        let out = self.run_ok_with(args.iter().map(|a| a.as_ref()), token)?;
        let cached = CachedOutput {
            stdout: out.stdout.into(),
            stderr: out.stderr.into(),
        };
        cache.insert(key, cached.clone());
        Ok(cached)
    }

    /// Starts git and returns immediately; stdout can be read incrementally from the returned
    /// [`GitStream`] (it implements [`Read`]) while git is still writing.
    pub fn stream<I, S>(&self, args: I) -> Result<GitStream>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.stream_with(args, CancelToken::new())
    }

    /// [`stream`](Self::stream) with a caller-provided [`CancelToken`], so cancellation can be
    /// requested before the process even exists.
    pub fn stream_with<I, S>(&self, args: I, token: CancelToken) -> Result<GitStream>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let (mut cmd, shown) = self.command(args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if token.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let listed = self.listed(&cmd);
        let mut log = Logged::start(&self.cwd, cmd.get_args());
        let mut child = cmd.spawn().map_err(|e| {
            log.not_started();
            self.spawn_error(e)
        })?;
        log.pid(child.id());
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stderr_thread = std::thread::Builder::new()
            .name("git-stderr".into())
            .spawn(move || {
                let mut kept = Vec::new();
                if let Some(mut s) = stderr {
                    let mut buf = [0u8; 4096];
                    loop {
                        match s.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let room = MAX_STDERR.saturating_sub(kept.len());
                                kept.extend_from_slice(&buf[..n.min(room)]);
                            }
                        }
                    }
                }
                kept
            })?;
        let child = Arc::new(Mutex::new(child));
        token.register(&child);
        Ok(GitStream {
            _listed: listed,
            log,
            child,
            stdout,
            stderr_thread: Some(stderr_thread),
            token,
            args: shown,
            result: None,
        })
    }
}

/// Requests cancellation of a running [`GitStream`] (or a [`LogTask`](crate::LogTask)) from any
/// thread. Cheap to clone; all clones share state.
#[derive(Clone, Default)]
pub struct CancelToken {
    inner: Arc<TokenInner>,
}

#[derive(Default)]
struct TokenInner {
    cancelled: AtomicBool,
    child: Mutex<Option<Arc<Mutex<Child>>>>,
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CancelToken(cancelled={})", self.is_cancelled())
    }
}

impl CancelToken {
    /// A fresh, not yet cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` once [`cancel`](Self::cancel) was called.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// Marks the token cancelled and kills the git process attached to it, if any. A reader
    /// blocked on the pipe wakes up with end-of-file. Idempotent.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        let child = lock(&self.inner.child).clone();
        if let Some(child) = child {
            // Err means the child already exited; nothing to do.
            let _ = lock(&child).kill();
        }
    }

    fn register(&self, child: &Arc<Mutex<Child>>) {
        *lock(&self.inner.child) = Some(Arc::clone(child));
        // Cancelled between the check before spawn and now.
        if self.is_cancelled() {
            let _ = lock(child).kill();
        }
    }
}

/// A running git process whose stdout is read incrementally.
///
/// Implements [`Read`] for stdout. After the reader hit end-of-file call
/// [`finish`](Self::finish) to reap the process and learn whether it succeeded. Dropping the
/// stream kills and reaps the process, so abandoning a reader never leaks a git process.
pub struct GitStream {
    _listed: Option<Listed>,
    log: Logged,
    child: Arc<Mutex<Child>>,
    stdout: Option<ChildStdout>,
    stderr_thread: Option<JoinHandle<Vec<u8>>>,
    token: CancelToken,
    args: String,
    result: Option<Result<()>>,
}

impl GitStream {
    /// The token that cancels this stream; clone it to cancel from another thread.
    pub fn cancel_token(&self) -> CancelToken {
        self.token.clone()
    }

    /// Cancels the stream (kills git). Same as `cancel_token().cancel()`.
    pub fn cancel(&self) {
        self.token.cancel();
    }

    /// Waits for the process, and reports [`GitError::Cancelled`] if it was cancelled,
    /// [`GitError::Failed`] (with git's stderr) on a non-zero exit. Idempotent. Call it after
    /// the stream returned end-of-file; if called earlier it blocks until git exits (use
    /// [`cancel`](Self::cancel) first to abort).
    pub fn finish(&mut self) -> Result<()> {
        if self.result.is_none() {
            self.result = Some(self.finish_inner());
        }
        match self.result.as_ref() {
            Some(Ok(())) => Ok(()),
            Some(Err(e)) => Err(clone_error(e)),
            None => Ok(()),
        }
    }

    fn finish_inner(&mut self) -> Result<()> {
        self.stdout = None;
        let status = lock(&self.child).wait()?;
        self.log.exited(status.code());
        let stderr = match self.stderr_thread.take() {
            Some(t) => t.join().unwrap_or_default(),
            None => Vec::new(),
        };
        if self.token.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        if status.success() {
            Ok(())
        } else {
            Err(GitError::Failed {
                args: self.args.clone(),
                code: status.code(),
                stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
            })
        }
    }
}

fn clone_error(e: &GitError) -> GitError {
    match e {
        GitError::Cancelled => GitError::Cancelled,
        GitError::Failed { args, code, stderr } => GitError::Failed {
            args: args.clone(),
            code: *code,
            stderr: stderr.clone(),
        },
        other => GitError::Io(io::Error::other(other.to_string())),
    }
}

impl Read for GitStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.stdout.as_mut() {
            Some(s) => s.read(buf),
            None => Ok(0),
        }
    }
}

impl Drop for GitStream {
    fn drop(&mut self) {
        if self.result.is_none() {
            let mut child = lock(&self.child);
            // Fails if it ended by itself: its exit status is logged then.
            let _ = child.kill();
            if let Ok(status) = child.wait() {
                self.log.exited(status.code());
            }
        }
    }
}

/// Bytes of an `OsStr` (Linux: the raw path bytes).
pub(crate) fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_bytes()
}
