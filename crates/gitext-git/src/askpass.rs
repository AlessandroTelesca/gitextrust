//! Passwords and passphrases for git and ssh, asked through this program.
//!
//! GE points `SSH_ASKPASS` at a helper program (`GitExtSshAskPass.exe` on Windows, `ssh-askpass`
//! otherwise, see `EnvironmentConfiguration`). Here the application binary is that helper:
//!
//! 1. While a fetch, pull or push runs, this module listens on a Unix socket in a directory
//!    only the user can enter. git gets `GIT_ASKPASS` and `SSH_ASKPASS` set to the program and
//!    [`SOCKET_ENV`] set to the socket.
//! 2. git or ssh starts the program with the question as its only argument.
//!    Its `main` sees [`is_helper_invocation`] and calls [`run_helper`] instead of opening a
//!    window.
//! 3. The helper sends the question over the socket. It becomes a
//!    [`ProgressEvent::Prompt`](crate::ProgressEvent::Prompt) of the running operation.
//! 4. The answer goes back the same way and the helper prints it for git to read.
//!
//! A helper the user already has is left alone, as GE leaves `SSH_ASKPASS` alone unless it is
//! empty. git takes the first of `GIT_ASKPASS`, `core.askPass` and `SSH_ASKPASS` that is there;
//! its questions go to the program only if that one is missing or empty. ssh knows only
//! `SSH_ASKPASS`; its questions go to the program only if that is missing or empty. With their
//! own `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE` is set to `force`, as GE does, unless the user set
//! it too.
//!
//! Nothing is stored or logged; git's own credential helpers, which git asks first, and
//! ssh-agent are what remember secrets.

use std::ffi::OsString;
use std::fmt;
use std::fs::DirBuilder;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::runner::GitRunner;

/// Set to the socket of the waiting operation when the program is started as askpass helper.
pub const SOCKET_ENV: &str = "GITEXTRUST_ASKPASS_SOCKET";

/// Longest question read from a helper.
const MAX_PROMPT: u64 = 64 << 10;
/// A Unix socket path must be shorter than 108 bytes.
const MAX_SOCKET_PATH: usize = 107;

/// A question of git or ssh, waiting for the user.
#[derive(Debug)]
pub struct Prompt {
    /// The question as git or ssh wrote it, e.g. `Password for 'https://me@host': ` or
    /// `Enter passphrase for key '/home/me/.ssh/id_ed25519': `. May have several lines (the
    /// host key question of ssh).
    pub text: String,
    /// Hide what is typed: everything but a user name and a yes/no question.
    pub is_secret: bool,
    /// Where the answer goes.
    pub reply: PromptReply,
}

/// Answers one [`Prompt`]. Dropping it cancels, and git then fails the operation.
pub struct PromptReply(SyncSender<Option<Secret>>);

impl PromptReply {
    /// Gives git or ssh the answer. Never blocks.
    pub fn answer(self, answer: String) {
        let _ = self.0.send(Some(Secret(answer.into_bytes())));
    }

    /// The user declined to answer.
    pub fn cancel(self) {
        let _ = self.0.send(None);
    }
}

impl fmt::Debug for PromptReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PromptReply")
    }
}

/// Bytes that are overwritten when dropped (best effort: copies made elsewhere remain).
struct Secret(Vec<u8>);

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

fn is_secret(prompt: &str) -> bool {
    !(prompt.starts_with("Username for ") || prompt.contains("(yes/no") || prompt.contains("'yes'"))
}

/// The running program, to be used as askpass helper.
pub fn current_program() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    if path.exists() {
        return Some(path);
    }
    // The file was replaced (an update) while running; the running image can still be started.
    Some(PathBuf::from(format!("/proc/{}/exe", std::process::id())))
}

/// The program's own options: none of them is a question.
const OPTIONS: [&str; 5] = ["-h", "--help", "-V", "--version", "--bench-load"];

/// `true` if git or ssh started this process to ask a question: [`SOCKET_ENV`] is set and the
/// only argument is not one of the program's options. The program must then call
/// [`run_helper`] and exit, before it does anything else.
pub fn is_helper_invocation() -> bool {
    let mut args = std::env::args_os().skip(1);
    std::env::var_os(SOCKET_ENV).is_some()
        && matches!(
            (args.next(), args.next()),
            (Some(question), None) if !OPTIONS.iter().any(|o| question == *o)
        )
}

/// The askpass settings the user already has; see the module documentation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UserAskpass {
    /// git finds a helper of theirs.
    git: bool,
    /// ssh does.
    ssh: bool,
    /// `SSH_ASKPASS_REQUIRE` is theirs.
    require: bool,
}

impl UserAskpass {
    /// What the commands of `runner` would find.
    pub(crate) fn of(runner: &GitRunner) -> Self {
        let set = |v: OsString| !v.is_empty();
        let configured = || {
            let out = runner.run(["config", "--get", "core.askPass"]).ok()?;
            out.success()
                .then(|| OsString::from_vec(out.stdout.trim_ascii().to_vec()))
        };
        let ssh = runner.env_var("SSH_ASKPASS");
        // As git chooses (`prompt.c`): the first of these that is there, even if it is empty.
        let git = runner
            .env_var("GIT_ASKPASS")
            .or_else(configured)
            .or_else(|| ssh.clone());
        Self {
            git: git.is_some_and(set),
            ssh: ssh.is_some_and(set),
            require: runner.env_var("SSH_ASKPASS_REQUIRE").is_some_and(set),
        }
    }
}

/// The askpass helper: asks the question in the first argument over the socket in
/// [`SOCKET_ENV`], prints the answer and succeeds. Fails if the user cancelled or nobody
/// listens. Never writes anything else to stdout.
pub fn run_helper() -> ExitCode {
    let Some(socket) = std::env::var_os(SOCKET_ENV) else {
        return ExitCode::FAILURE;
    };
    let question: OsString = std::env::args_os().nth(1).unwrap_or_default();
    match ask(Path::new(&socket), question.as_bytes()) {
        Ok(Some(answer)) => {
            let mut out = io::stdout().lock();
            let written = out
                .write_all(&answer.0)
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush());
            match written {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            }
        }
        Ok(None) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("askpass: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The helper's side of the exchange: the question, then end of stream; back comes `+` and the
/// answer, or `-`.
fn ask(socket: &Path, question: &[u8]) -> io::Result<Option<Secret>> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(question)?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = Secret(Vec::new());
    stream.read_to_end(&mut reply.0)?;
    Ok(match reply.0.split_first() {
        Some((b'+', answer)) => Some(Secret(answer.to_vec())),
        _ => None,
    })
}

type OnPrompt = dyn Fn(Prompt) + Send + Sync;

/// The application's side: a socket that turns each question into a [`Prompt`]. Stops listening
/// and removes the socket when dropped.
pub(crate) struct Listener {
    dir: PathBuf,
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    /// `on_prompt` runs on a thread of its own for each question.
    pub(crate) fn start(on_prompt: impl Fn(Prompt) + Send + Sync + 'static) -> io::Result<Self> {
        let dir = private_dir()?;
        let mut this = Listener {
            socket: dir.join("s"),
            dir,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        };
        let listener = UnixListener::bind(&this.socket)?;
        let stopped = Arc::clone(&this.stop);
        let on_prompt: Arc<OnPrompt> = Arc::new(on_prompt);
        let accept = move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                let on_prompt = Arc::clone(&on_prompt);
                // Parallel fetches ask at the same time. A failure to start the thread closes
                // the stream, which the helper reports as cancelled.
                let _ = std::thread::Builder::new()
                    .name("git-askpass-prompt".into())
                    .spawn(move || {
                        let _ = serve(stream, &*on_prompt);
                    });
            }
        };
        this.thread = Some(
            std::thread::Builder::new()
                .name("git-askpass".into())
                .spawn(accept)?,
        );
        Ok(this)
    }

    /// Makes git and ssh ask through `program`, where the user has no helper of their own.
    pub(crate) fn set_env(&self, command: &mut Command, program: &Path, user: UserAskpass) {
        command.env(SOCKET_ENV, &self.socket);
        if !user.git {
            command.env("GIT_ASKPASS", program);
        }
        if !user.ssh {
            command.env("SSH_ASKPASS", program);
        }
        // Also with a terminal (OpenSSH 8.4 and newer).
        if !user.ssh || !user.require {
            command.env("SSH_ASKPASS_REQUIRE", "force");
        }
        // Older ssh only uses askpass if DISPLAY is set (as GE does).
        if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
            command.env("DISPLAY", ":");
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop; if that fails the thread is left behind rather than waited for.
        let woken = UnixStream::connect(&self.socket).is_ok();
        if let Some(thread) = self.thread.take()
            && woken
        {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// A new directory with mode 0700, short enough to hold a socket.
fn private_dir() -> io::Result<PathBuf> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let bases = [
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        Some(std::env::temp_dir()),
        Some(PathBuf::from("/tmp")),
    ];
    let mut error = io::Error::other("no directory for the askpass socket");
    for base in bases.into_iter().flatten().filter(|b| b.is_absolute()) {
        let nanos = std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .map_or(0, |d| d.subsec_nanos());
        let dir = base.join(format!(
            "gitextrust-askpass-{}-{}-{nanos:x}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        if dir.as_os_str().len() + "/s".len() > MAX_SOCKET_PATH {
            continue;
        }
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => error = e,
        }
    }
    Err(error)
}

fn serve(mut stream: UnixStream, on_prompt: &OnPrompt) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut question = Vec::new();
    (&stream).take(MAX_PROMPT).read_to_end(&mut question)?;
    let text = String::from_utf8_lossy(&question).into_owned();
    let (sender, receiver) = sync_channel(1);
    on_prompt(Prompt {
        is_secret: is_secret(&text),
        text,
        reply: PromptReply(sender),
    });
    match receiver.recv() {
        Ok(Some(answer)) => {
            stream.write_all(b"+")?;
            stream.write_all(&answer.0)
        }
        Ok(None) | Err(_) => stream.write_all(b"-"),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn question_and_answer_over_the_socket() {
        let (tx, rx) = mpsc::channel();
        let listener = Listener::start(move |p| tx.send(p).unwrap()).unwrap();
        let mode = std::fs::metadata(&listener.dir).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o700);

        let socket = listener.socket.clone();
        let helper = std::thread::spawn(move || {
            let first = ask(&socket, b"Password for 'https://me@host': ").unwrap();
            let second = ask(&socket, b"Username for 'https://host': ").unwrap();
            (first.map(|s| s.0.clone()), second.map(|s| s.0.clone()))
        });
        let prompt = rx.recv().unwrap();
        assert_eq!(prompt.text, "Password for 'https://me@host': ");
        assert!(prompt.is_secret);
        prompt.reply.answer("p\u{e4}ss word".into());
        let prompt = rx.recv().unwrap();
        assert!(!prompt.is_secret);
        drop(prompt);

        let (first, second) = helper.join().unwrap();
        assert_eq!(first.as_deref(), Some("p\u{e4}ss word".as_bytes()));
        assert_eq!(second, None);

        let dir = listener.dir.clone();
        drop(listener);
        assert!(!dir.exists());
    }

    #[test]
    fn what_is_secret() {
        assert!(is_secret("Enter passphrase for key '/home/me/.ssh/id': "));
        assert!(is_secret("me@host's password: "));
        assert!(!is_secret(
            "The authenticity of host 'h' can't be established.\nAre you sure you want to \
             continue connecting (yes/no/[fingerprint])? "
        ));
        assert!(!is_secret("Please type 'yes', 'no' or the fingerprint: "));
    }
}
