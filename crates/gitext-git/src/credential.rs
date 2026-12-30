//! Git's credential helpers: `git credential fill`, `approve` and `reject`.
//!
//! This is where the program keeps tokens for web APIs: nowhere of its own. What a helper hands
//! out goes over stdin and stdout, which the command log never records, and
//! [`Credential`] does not show it in `Debug` either.
//!
//! The commands run outside every repository, so that the configuration of a repository that was
//! merely opened cannot add a helper that is then handed the token.

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::command_log::Logged;
use crate::error::{GitError, Result};
use crate::remote::Group;
use crate::runner::{CancelToken, GitRunner};

/// What a helper answers is a handful of short lines.
const MAX_ANSWER: u64 = 64 * 1024;

/// A credential as git's helpers exchange it, `key=value` lines.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    lines: Vec<u8>,
}

impl Credential {
    /// The one for `https://host`. `None` if a value holds a line break or a NUL, which the
    /// protocol cannot carry.
    pub fn new(host: &str, username: &str, password: &str) -> Option<Self> {
        Self::at(host, "", username, password)
    }

    /// [`Credential::new`] for one `path` below the host, which the helpers keep apart from
    /// the others. An empty path is none.
    pub fn at(host: &str, path: &str, username: &str, password: &str) -> Option<Self> {
        if [host, path, username, password]
            .iter()
            .any(|v| v.contains(['\n', '\r', '\0']))
        {
            return None;
        }
        Some(Self {
            lines: format!(
                "{}username={username}\npassword={password}\n",
                about(host, path)
            )
            .into_bytes(),
        })
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.lines.split(|&b| b == b'\n').find_map(|line| {
            let value = line.strip_prefix(key.as_bytes())?.strip_prefix(b"=")?;
            std::str::from_utf8(value).ok()
        })
    }

    /// The account.
    pub fn username(&self) -> Option<&str> {
        self.value("username")
    }

    /// The password or token.
    pub fn password(&self) -> Option<&str> {
        self.value("password")
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential(..)")
    }
}

/// The credential git's helpers have for `https://host`; git asks nobody. `None` if they have
/// none, or if none is configured. A helper may take its time (a locked keyring): `cancel`
/// stops it.
pub fn credential_fill(
    runner: &GitRunner,
    host: &str,
    cancel: &CancelToken,
) -> Result<Option<Credential>> {
    credential_fill_at(runner, host, "", cancel)
}

/// [`credential_fill`] for one `path` below the host.
pub fn credential_fill_at(
    runner: &GitRunner,
    host: &str,
    path: &str,
    cancel: &CancelToken,
) -> Result<Option<Credential>> {
    if [host, path].iter().any(|v| v.contains(['\n', '\r', '\0'])) {
        return Ok(None);
    }
    let input = format!("{}\n", about(host, path));
    let (code, mut lines) = exchange(runner, "fill", input.as_bytes(), cancel)?;
    if code != Some(0) {
        return Ok(None);
    }
    // The blank line that may end the answer would end the input of approve too early.
    while lines.ends_with(b"\n\n") {
        lines.pop();
    }
    let credential = Credential { lines };
    let filled = credential.password().is_some_and(|p| !p.is_empty());
    Ok(filled.then_some(credential))
}

/// The lines that say what a credential is for.
fn about(host: &str, path: &str) -> String {
    if path.is_empty() {
        format!("protocol=https\nhost={host}\n")
    } else {
        format!("protocol=https\nhost={host}\npath={path}\n")
    }
}

/// Tells the helpers that the credential worked, so that they keep it.
pub fn credential_approve(runner: &GitRunner, credential: &Credential) -> Result<()> {
    tell(runner, "approve", credential)
}

/// Tells the helpers that the credential was refused, so that they forget it.
pub fn credential_reject(runner: &GitRunner, credential: &Credential) -> Result<()> {
    tell(runner, "reject", credential)
}

fn tell(runner: &GitRunner, verb: &str, credential: &Credential) -> Result<()> {
    let mut input = credential.lines.clone();
    input.push(b'\n');
    let (code, _) = exchange(runner, verb, &input, &CancelToken::new())?;
    if code == Some(0) {
        Ok(())
    } else {
        Err(GitError::Failed {
            args: format!("credential {verb}"),
            code,
            // Not git's: a helper may print the credential there.
            stderr: "the credential helper failed".to_owned(),
        })
    }
}

/// Whether a credential helper is configured for `https://host`.
pub fn credential_helper_configured(runner: &GitRunner, host: &str) -> Result<bool> {
    let runner = outside(runner);
    let out = runner.run([
        "config",
        "-z",
        "--get-regexp",
        r"^credential\.(.*\.)?helper$",
    ])?;
    let mut helpers = 0;
    for entry in out.stdout.split(|&b| b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let (key, value) = entry.split_once('\n').unwrap_or((entry.as_ref(), ""));
        let section = key
            .strip_prefix("credential.")
            .and_then(|k| k.strip_suffix("helper"));
        let Some(section) = section else { continue };
        let applies = section.is_empty() || section.contains(host);
        if applies {
            // An empty value drops the helpers named before it.
            helpers = if value.is_empty() { 0 } else { helpers + 1 };
        }
    }
    Ok(helpers > 0)
}

/// `runner` for the root directory, which no repository configuration reaches.
fn outside(runner: &GitRunner) -> GitRunner {
    runner.in_dir("/").with_read_only(true)
}

/// Runs `git credential <verb>` with `input`: its exit code and what it printed.
fn exchange(
    runner: &GitRunner,
    verb: &str,
    input: &[u8],
    cancel: &CancelToken,
) -> Result<(Option<i32>, Vec<u8>)> {
    let runner = outside(runner);
    // git drops the path of a web address unless it is told to keep it.
    let with_path = input
        .split(|&b| b == b'\n')
        .any(|l| l.starts_with(b"path="));
    let keep: &[&str] = if with_path {
        &["-c", "credential.useHttpPath=true"]
    } else {
        &[]
    };
    let args = keep.iter().copied().chain(["credential", verb]);
    let (mut command, _) = runner.command(args);
    prepare(&mut command);
    let mut log = Logged::start(runner.cwd(), command.get_args());
    let mut group = Group {
        child: command.spawn().map_err(|e| {
            log.not_started();
            runner.spawn_error(e)
        })?,
        reaped: false,
    };
    log.pid(group.child.id());
    if let Some(mut stdin) = group.child.stdin.take() {
        // Far less than a pipe holds; a git that stopped reading says why in its exit status.
        match stdin.write_all(input) {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => return Err(e.into()),
            _ => {}
        }
    }
    let (sender, receiver) = mpsc::channel();
    if let Some(stdout) = group.child.stdout.take() {
        std::thread::Builder::new()
            .name("git credential".to_owned())
            .spawn(move || {
                let mut answer = Vec::new();
                let _ = stdout.take(MAX_ANSWER).read_to_end(&mut answer);
                let _ = sender.send(answer);
            })?;
    }
    // The helper is a grandchild that holds the pipe: dropping the group kills it too.
    let answer = loop {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(answer) => break answer,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break Vec::new(),
        }
    };
    let status = group.child.wait()?;
    group.reaped = true;
    log.exited(status.code());
    Ok((status.code(), answer))
}

fn prepare(command: &mut Command) {
    crate::remote::detach(command);
    // An empty askpass program is none, and keeps git from trying `core.askPass` or
    // `SSH_ASKPASS`: without a terminal it then fails instead of asking.
    command
        .env("GIT_ASKPASS", "")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
}
