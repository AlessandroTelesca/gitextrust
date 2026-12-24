//! A bounded log of every git process this crate starts, for the "Git command log" window.
//!
//! Port of `GitCommands/Logging/CommandLog.cs` (`CommandLog`, `CommandLogEntry`), the list of
//! `FormGitCommandLog`. It is kept by the runner: there is nothing to switch on.
//!
//! **No secrets are kept.** Passwords and tokens in URLs, and the values of options and
//! configuration keys that carry credentials, are replaced by `***` before an entry is stored.
//! Neither stdin nor any environment variable is ever recorded, nor what git printed.
//!
//! What differs from GE: there is no "UI thread" column and no call stack, and an answer taken
//! from the [`CommandCache`](crate::CommandCache) is listed too ([`CommandEntry::cached`]).

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::remote::redact_passwords;

/// The newest entries that are kept (`MaxEntryCount` of the C#).
pub const COMMAND_LOG_CAPACITY: usize = 500;

/// Longer argument lists are cut, so the log stays small.
const MAX_ARGS: usize = 4096;

/// What became of a logged command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    /// Not ended yet.
    Running,
    /// Ended with this exit code.
    Exited(i32),
    /// Ended by a signal, cancelled, or given up before it was waited for.
    Killed,
    /// git could not be started.
    NotStarted,
}

/// One git process (or cached answer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    /// Counts up over the life of the program; the order of the starts.
    pub id: u64,
    /// When it was started.
    pub started: SystemTime,
    /// How long it ran; `None` while it is running.
    pub duration: Option<Duration>,
    /// The directory it ran in.
    pub cwd: PathBuf,
    /// The arguments after `git`, secrets masked; those with blanks in `"`.
    pub args: String,
    /// The process id, `None` for a cached answer.
    pub pid: Option<u32>,
    /// Running, its exit code, ...
    pub status: CommandStatus,
    /// The answer came from the [`CommandCache`](crate::CommandCache): no process ran.
    pub cached: bool,
}

impl CommandEntry {
    /// The arguments without `-c key=value` in front (`CommandLogEntry.ColumnLine`).
    pub fn short_args(&self) -> &str {
        let mut rest = self.args.as_str();
        while let Some(after) = rest.strip_prefix("-c ") {
            // A quoted `key=value` ends with its quote.
            let end = match after.strip_prefix('"') {
                Some(quoted) => quoted.find("\" ").map(|at| at + 3),
                None => after.find(' ').map(|at| at + 1),
            };
            match end {
                Some(end) => rest = &after[end..],
                None => break,
            }
        }
        rest
    }

    /// One row of the list: duration, exit code, `git` and the arguments. The UI adds the
    /// time of [`started`](Self::started) in the local time zone.
    pub fn line(&self) -> String {
        let duration = match self.duration {
            _ if self.cached => "cached".to_owned(),
            Some(duration) => format!("{} ms", duration.as_millis()),
            None => "running".to_owned(),
        };
        let exit = match self.status {
            CommandStatus::Exited(code) => code.to_string(),
            CommandStatus::Running => String::new(),
            CommandStatus::Killed => "killed".to_owned(),
            CommandStatus::NotStarted => "failed".to_owned(),
        };
        let pid = self.pid.map(|pid| pid.to_string()).unwrap_or_default();
        format!("{duration:>9} {pid:>7} {exit:>3} git {}", self.short_args())
    }

    /// Everything about it (`CommandLogEntry.Detail`), for the pane below the list.
    pub fn detail(&self) -> String {
        let duration = match self.duration {
            Some(duration) => format!("{:.3} ms", duration.as_secs_f64() * 1000.0),
            None => "still running".to_owned(),
        };
        let exit = match self.status {
            CommandStatus::Exited(code) => code.to_string(),
            CommandStatus::Running => "unknown".to_owned(),
            CommandStatus::Killed => "killed".to_owned(),
            CommandStatus::NotStarted => "git could not be started".to_owned(),
        };
        let pid = match self.pid {
            Some(pid) => pid.to_string(),
            None if self.cached => "none, cached answer".to_owned(),
            None => "unknown".to_owned(),
        };
        format!(
            "Arguments:   {}\nWorking dir: {}\nProcess ID:  {pid}\nDuration:    {duration}\n\
             Exit code:   {exit}",
            self.args,
            self.cwd.display()
        )
    }
}

/// The entries, ids without gaps.
static LOG: Mutex<VecDeque<CommandEntry>> = Mutex::new(VecDeque::new());
/// Under the lock of [`LOG`].
static NEXT: AtomicU64 = AtomicU64::new(0);
static CHANGES: AtomicU64 = AtomicU64::new(0);

fn log() -> MutexGuard<'static, VecDeque<CommandEntry>> {
    LOG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A copy of the log, oldest first.
pub fn command_log() -> Vec<CommandEntry> {
    log().iter().cloned().collect()
}

/// Empties the log (`CommandLog.Clear`).
pub fn clear_command_log() {
    log().clear();
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// Changes whenever the log does: cheap to ask every frame whether to read it again.
pub fn command_log_revision() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

fn push(mut entry: CommandEntry) -> u64 {
    let mut log = log();
    entry.id = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = entry.id;
    if log.len() >= COMMAND_LOG_CAPACITY {
        log.pop_front();
    }
    log.push_back(entry);
    drop(log);
    CHANGES.fetch_add(1, Ordering::Relaxed);
    id
}

/// Changes the entry `id`, if it is still kept.
fn update(id: u64, change: impl FnOnce(&mut CommandEntry)) {
    let mut log = log();
    let Some(first) = log.front().map(|entry| entry.id) else {
        return;
    };
    let Some(at) = id.checked_sub(first) else {
        return;
    };
    // After a clear the ids still follow each other.
    if let Some(entry) = usize::try_from(at).ok().and_then(|at| log.get_mut(at)) {
        change(entry);
    }
    drop(log);
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

fn entry<'a>(cwd: &Path, args: impl Iterator<Item = &'a OsStr>) -> CommandEntry {
    CommandEntry {
        id: 0,
        started: SystemTime::now(),
        duration: None,
        cwd: cwd.to_owned(),
        args: masked_line(args),
        pid: None,
        status: CommandStatus::Running,
        cached: false,
    }
}

/// The log entry of a process, from before it is started. Dropped without
/// [`exited`](Self::exited) it counts as killed.
#[derive(Debug)]
pub(crate) struct Logged {
    id: u64,
    start: Instant,
    done: bool,
}

impl Logged {
    /// `args` as the command got them; a leading `--no-pager` (every command has it) is left
    /// out.
    pub(crate) fn start<'a>(cwd: &Path, args: impl Iterator<Item = &'a OsStr>) -> Self {
        let args = args.skip_while(|a| *a == "--no-pager");
        Logged {
            start: Instant::now(),
            id: push(entry(cwd, args)),
            done: false,
        }
    }

    pub(crate) fn pid(&self, pid: u32) {
        update(self.id, |entry| entry.pid = Some(pid));
    }

    fn end(&mut self, status: CommandStatus) {
        if !std::mem::replace(&mut self.done, true) {
            let duration = self.start.elapsed();
            update(self.id, |entry| {
                entry.duration = Some(duration);
                entry.status = status;
            });
        }
    }

    /// The process ended; `code` is `None` if a signal ended it.
    pub(crate) fn exited(&mut self, code: Option<i32>) {
        self.end(code.map_or(CommandStatus::Killed, CommandStatus::Exited));
    }

    pub(crate) fn not_started(&mut self) {
        self.end(CommandStatus::NotStarted);
    }
}

impl Drop for Logged {
    fn drop(&mut self) {
        self.end(CommandStatus::Killed);
    }
}

/// An answer that needed no process.
pub(crate) fn cached<'a>(cwd: &Path, args: impl Iterator<Item = &'a OsStr>) {
    let mut entry = entry(cwd, args);
    entry.duration = Some(Duration::ZERO);
    entry.status = CommandStatus::Exited(0);
    entry.cached = true;
    push(entry);
}

/// The name of a configuration key or option whose value is a credential.
fn is_secret_name(name: &str) -> bool {
    const PARTS: [&str; 12] = [
        "smtppass",
        "extraheader",
        "password",
        "passwd",
        "token",
        "secret",
        "apikey",
        "api_key",
        "authorization",
        "cookie",
        "sslkey",
        "credential",
    ];
    let name = name.to_ascii_lowercase();
    PARTS.iter().any(|part| name.contains(part))
}

/// Commands that take a URL: only there is `a:b@c` a password and not `<revision>:<path>`.
const NETWORK: [&str; 8] = [
    "clone",
    "fetch",
    "pull",
    "push",
    "ls-remote",
    "remote",
    "submodule",
    "config",
];

/// Passwords in URLs, headers given as they are sent and, for a `remote` command,
/// `user:password@host` without a scheme.
fn mask_word(word: &str, remote: bool) -> String {
    let lower = word.to_ascii_lowercase();
    if ["authorization:", "proxy-authorization:", "cookie:"]
        .iter()
        .any(|header| lower.trim_start().starts_with(header))
    {
        let name = word.split(':').next().unwrap_or_default();
        return format!("{name}: ***");
    }
    if lower.contains("sshpass") {
        return "***".to_owned();
    }
    let word = redact_passwords(word);
    if remote
        && !word.contains("://")
        && !word.contains(char::is_whitespace)
        && let Some((user_info, host)) = word.rsplit_once('@')
        && let Some((user, password)) = user_info.split_once(':')
        && !user.contains('/')
        && !password.is_empty()
        && !password.contains('/')
        && !host.is_empty()
        && !host.starts_with('{')
    {
        return format!("{user}:***@{host}");
    }
    word.into_owned()
}

/// The value of a proxy setting with its password as `***`. Unlike a URL elsewhere it may have
/// no `scheme://`, and whatever stands between the first `:` and the last `@` is the password.
pub fn redact_proxy(value: &str) -> String {
    let start = value.find("://").map_or(0, |at| at + 3);
    let (scheme, rest) = value.split_at(start);
    if let Some((user_info, host)) = rest.rsplit_once('@')
        && let Some((user, password)) = user_info.split_once(':')
        && !password.is_empty()
    {
        return format!("{scheme}{user}:***@{host}");
    }
    redact_passwords(value).into_owned()
}

/// The arguments as one line, without secrets.
pub(crate) fn masked_line<'a>(args: impl Iterator<Item = &'a OsStr>) -> String {
    let mut line = String::new();
    // The command, once it is past `-c` and other options.
    let mut command: Option<String> = None;
    // The next argument is the value of `-c`.
    let mut setting = false;
    // Everything that follows is a secret: the values of a `config` key.
    let mut secret = false;
    // Everything that follows is a proxy: the values of a `config` key such as `http.proxy`.
    let mut proxy = false;
    for arg in args {
        let arg = arg.to_string_lossy();
        let remote = command.as_deref().is_some_and(|c| NETWORK.contains(&c));
        let is_proxy = |key: &str| key.to_ascii_lowercase().ends_with(".proxy");
        let shown = if secret && !arg.starts_with('-') {
            "***".to_owned()
        } else if proxy && !arg.starts_with('-') {
            redact_proxy(&arg)
        } else if std::mem::take(&mut setting) {
            match arg.split_once('=') {
                Some((key, value)) if !value.is_empty() && is_secret_name(key) => {
                    format!("{}=***", mask_word(key, false))
                }
                Some((key, value)) if is_proxy(key) => {
                    format!("{key}={}", redact_proxy(value))
                }
                _ => mask_word(&arg, false),
            }
        } else if let Some((option, value)) = arg.split_once('=')
            && option.starts_with("--")
            && !value.is_empty()
            && is_secret_name(option)
        {
            format!("{option}=***")
        } else {
            if command.as_deref() == Some("config") && !arg.starts_with('-') && is_secret_name(&arg)
            {
                secret = true;
            }
            proxy |= command.as_deref() == Some("config") && is_proxy(&arg);
            mask_word(&arg, remote)
        };
        if command.is_none() {
            if arg == "-c" {
                setting = true;
            } else if !arg.starts_with('-') {
                command = Some(arg.to_string());
            }
        }
        // A message has lines; the log has one per command.
        let shown = if shown.contains(['\n', '\r']) {
            shown.replace('\r', "\\r").replace('\n', "\\n")
        } else {
            shown
        };
        if !line.is_empty() {
            line.push(' ');
        }
        if shown.is_empty() || shown.contains(char::is_whitespace) {
            line.push('"');
            line.push_str(&shown);
            line.push('"');
        } else {
            line.push_str(&shown);
        }
        if line.len() > MAX_ARGS {
            let mut cut = MAX_ARGS;
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            line.truncate(cut);
            line.push('…');
            break;
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(args: &[&str]) -> String {
        masked_line(args.iter().map(OsStr::new))
    }

    #[test]
    fn proxy_passwords_are_masked_however_they_are_written() {
        for (value, shown) in [
            ("http://me:s3cret@proxy:8080", "http://me:***@proxy:8080"),
            ("me:s3/cret@proxy:8080", "me:***@proxy:8080"),
            ("http://me:p@ss word@proxy", "http://me:***@proxy"),
            ("me@proxy:8080", "me@proxy:8080"),
            ("proxy:8080", "proxy:8080"),
        ] {
            assert_eq!(redact_proxy(value), shown);
        }
        assert_eq!(
            masked(&["config", "--global", "http.proxy", "me:s3/cret@proxy:8080"]),
            "config --global http.proxy me:***@proxy:8080"
        );
        assert_eq!(
            masked(&["-c", "http.proxy=me:s3/cret@proxy:8080", "fetch"]),
            "-c http.proxy=me:***@proxy:8080 fetch"
        );
    }

    #[test]
    fn secrets_in_arguments_are_masked() {
        for (args, shown) in [
            (
                &["clone", "https://me:s3cret@host/r.git", "to"][..],
                "clone https://me:***@host/r.git to",
            ),
            (
                &[
                    "clone",
                    "https://ghp_0123456789abcdefghij0123456789abcdef@github.com/a/b",
                ],
                "clone https://***@github.com/a/b",
            ),
            (
                &["push", "me:s3cret@host:repo.git"],
                "push me:***@host:repo.git",
            ),
            (
                &[
                    "-c",
                    "http.extraHeader=Authorization: Basic c2VjcmV0",
                    "fetch",
                ],
                "-c http.extraHeader=*** fetch",
            ),
            (
                &["-c", "url.https://u:pw@h/.insteadOf=x", "fetch"],
                "-c url.https://u:***@h/.insteadOf=x fetch",
            ),
            (
                &[
                    "config",
                    "--local",
                    "http.https://h/.extraheader",
                    "AUTHORIZATION: s3cret",
                ],
                "config --local http.https://h/.extraheader ***",
            ),
            (
                &[
                    "config",
                    "--global",
                    "--replace-all",
                    "sendemail.smtpPass",
                    "x",
                ],
                "config --global --replace-all sendemail.smtpPass ***",
            ),
            (
                &["config", "sendemail.smtppassword", "s3cret"],
                "config sendemail.smtppassword ***",
            ),
            (&["x", "--password=s3cret"], "x --password=***"),
            (
                &["x", "Authorization: Bearer s3cret"],
                "x \"Authorization: ***\"",
            ),
        ] {
            assert_eq!(masked(args), shown);
        }
    }

    #[test]
    fn ordinary_arguments_are_left_alone() {
        for (args, shown) in [
            (
                &["show", "stash@{0}", "HEAD:path@host"][..],
                "show stash@{0} HEAD:path@host",
            ),
            (&["push", "origin", "main:@"], "push origin main:@"),
            (
                &["push", "origin", "HEAD:refs/heads/a@b"],
                "push origin HEAD:refs/heads/a@b",
            ),
            (
                &["commit", "-m", "Fix: mail me@x.org"],
                "commit -m \"Fix: mail me@x.org\"",
            ),
            (&["log", "--author=a@b"], "log --author=a@b"),
            (&["clone", "git@host:repo.git"], "clone git@host:repo.git"),
            (&["commit", "-m", "a\nb"], "commit -m a\\nb"),
            (
                &["-c", "core.quotepath=false", "diff", ""],
                "-c core.quotepath=false diff \"\"",
            ),
        ] {
            assert_eq!(masked(args), shown);
        }
    }

    #[test]
    fn only_the_newest_entries_are_kept() {
        let cwd = Path::new("/kept");
        let mut first = Logged::start(cwd, [OsStr::new("first")].into_iter());
        for _ in 0..COMMAND_LOG_CAPACITY {
            cached(cwd, [OsStr::new("x")].into_iter());
        }
        assert_eq!(command_log().len(), COMMAND_LOG_CAPACITY);
        // It is gone: ending it changes no other entry.
        first.exited(Some(3));
        assert!(
            command_log()
                .iter()
                .all(|e| e.status != CommandStatus::Exited(3))
        );
        let last = Logged::start(cwd, [OsStr::new("--no-pager"), "last".as_ref()].into_iter());
        last.pid(7);
        drop(last);
        let newest = command_log().pop().unwrap();
        assert_eq!((newest.args.as_str(), newest.pid), ("last", Some(7)));
        assert_eq!(newest.status, CommandStatus::Killed);
    }

    #[test]
    fn long_argument_lists_are_cut_and_configuration_is_left_out_of_rows() {
        let long = "ä".repeat(MAX_ARGS);
        let line = masked(&["add", &long]);
        assert!(line.len() <= MAX_ARGS + '…'.len_utf8() && line.ends_with('…'));
        let mut entry = entry(
            Path::new("/w"),
            ["-c", "a.b=c", "-c", "d.e=f g", "log"]
                .map(OsStr::new)
                .into_iter(),
        );
        assert_eq!(entry.short_args(), "log");
        entry.cached = true;
        assert!(entry.line().ends_with("git log"));
    }
}
