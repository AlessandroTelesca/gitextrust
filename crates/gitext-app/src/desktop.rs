//! Starting other programs: the file manager, a terminal, Git GUI and GitK.
//!
//! Everything goes through [`Desktop`], which the headless tests replace: they never start a
//! program of the user. A program started here has a process group of its own, so what stops
//! this one (Ctrl+C in the terminal it came from) leaves it alone; a thread waits for it, so it
//! leaves no zombie; and it does not get what only the git processes of this program are for.

use gitext_i18n::trf;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, Id};

/// A program that ends with an error this soon did not come up.
const STARTING: Duration = Duration::from_secs(5);

/// A program to start and leave running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    /// Each one an argument of its own: nothing is read by a shell.
    pub args: Vec<OsString>,
    /// Where it starts.
    pub dir: PathBuf,
}

/// Where the programs are and how they are started.
pub trait Host: Send + Sync {
    /// The file of `program`, a name looked up on `PATH` or an absolute path; `None` if there is
    /// nothing to run.
    fn find(&self, program: &str) -> Option<PathBuf>;

    /// An environment variable of the user.
    fn var(&self, name: &str) -> Option<OsString>;

    /// Start `launch` and leave it running. `failed` is called, from another thread, if it ends
    /// with an error right away.
    fn start(&self, launch: &Launch, failed: Box<dyn FnOnce(String) + Send>) -> io::Result<()>;
}

/// The desktop the program runs on. The default one has no programs at all.
#[derive(Clone, Default)]
pub struct Desktop(Option<Arc<dyn Host>>);

impl fmt::Debug for Desktop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Desktop"
        } else {
            "Desktop(none)"
        })
    }
}

impl Desktop {
    /// The user's own.
    pub fn system() -> Self {
        Self::of(System)
    }

    pub fn of(host: impl Host + 'static) -> Self {
        Desktop(Some(Arc::new(host)))
    }

    /// Make it the desktop of everything drawn in `ctx`, for the links ([`open_url`]).
    pub(crate) fn install(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(key(), self));
    }

    pub(crate) fn find(&self, program: &str) -> Option<PathBuf> {
        self.0.as_ref()?.find(program)
    }

    pub(crate) fn var(&self, name: &str) -> Option<OsString> {
        self.0.as_ref()?.var(name)
    }

    /// The one place where another program is started.
    pub(crate) fn start(
        &self,
        launch: &Launch,
        failed: Box<dyn FnOnce(String) + Send>,
    ) -> io::Result<()> {
        match &self.0 {
            Some(host) => host.start(launch, failed),
            None => Err(io::Error::from(io::ErrorKind::Unsupported)),
        }
    }
}

fn key() -> Id {
    Id::unique("desktop")
}

/// The desktop of `ctx`; one without programs if none was installed.
pub(crate) fn installed(ctx: &Context) -> Desktop {
    ctx.data(|d| d.get_temp(key())).unwrap_or_default()
}

/// Open `url` in the default browser. egui's own `open_url` needs a feature that is not enabled,
/// so ask the desktop directly. Best effort: failures are ignored.
pub(crate) fn open_url(ctx: &Context, url: &str) {
    let desktop = installed(ctx);
    if let Some(program) = desktop.find("xdg-open") {
        let launch = Launch {
            program,
            args: vec![url.into()],
            dir: PathBuf::from("/"),
        };
        let _ = desktop.start(&launch, Box::new(|_| {}));
    }
}

struct System;

fn runnable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl Host for System {
    fn find(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            let path = PathBuf::from(program);
            return (path.is_absolute() && runnable(&path)).then_some(path);
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            // Not what happens to lie in the folder this program is in.
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(program))
            .find(|file| runnable(file))
    }

    fn var(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name)
    }

    fn start(&self, launch: &Launch, failed: Box<dyn FnOnce(String) + Send>) -> io::Result<()> {
        let mut child = command(launch, &|name| std::env::var_os(name)).spawn()?;
        let program = launch.program.display().to_string();
        let started = Instant::now();
        // It waits for as long as the program runs; if this one ends first, init takes over.
        std::thread::Builder::new()
            .name("launched".into())
            .spawn(move || {
                if let Ok(status) = child.wait()
                    && !status.success()
                    && started.elapsed() < STARTING
                {
                    failed(trf("{0} failed ({1}).", &[&program, &status]));
                }
            })?;
        Ok(())
    }
}

/// The process of `launch`, without the environment that makes git and ssh ask this program for
/// passwords, and without the start-up notification this program was started with.
fn command(launch: &Launch, var: &dyn Fn(&str) -> Option<OsString>) -> Command {
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.args)
        .current_dir(&launch.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .env_remove(gitext_git::askpass::SOCKET_ENV)
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID");
    let own = gitext_git::askpass::current_program().map(PathBuf::into_os_string);
    let ours = |name: &str| own.is_some() && var(name) == own;
    if ours("GIT_ASKPASS") {
        command.env_remove("GIT_ASKPASS");
    }
    if ours("SSH_ASKPASS") {
        command
            .env_remove("SSH_ASKPASS")
            .env_remove("SSH_ASKPASS_REQUIRE");
    }
    command
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn sh(script: &str, dir: &Path) -> Launch {
        Launch {
            program: System.find("sh").unwrap(),
            args: vec!["-c".into(), script.into()],
            dir: dir.to_owned(),
        }
    }

    fn wait_for(what: impl Fn() -> bool) {
        let start = Instant::now();
        while !what() {
            assert!(start.elapsed() < Duration::from_secs(10), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_program_gets_a_group_of_its_own_and_is_reaped() {
        let dir = std::env::temp_dir().join(format!("gitextrust-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The shell writes its own process line: pid, name, state, parent, group.
        let launch = sh("read -r line < /proc/$$/stat; echo \"$line\" > stat", &dir);
        System
            .start(&launch, Box::new(|message| panic!("{message}")))
            .unwrap();
        let stat = dir.join("stat");
        wait_for(|| std::fs::read_to_string(&stat).is_ok_and(|s| s.ends_with('\n')));
        let line = std::fs::read_to_string(&stat).unwrap();
        let pid = line.split(' ').next().unwrap();
        let group = line.rsplit_once(") ").unwrap().1.split(' ').nth(2).unwrap();
        assert_eq!(group, pid, "{line}");
        // Gone, not a zombie.
        let process = PathBuf::from(format!("/proc/{pid}"));
        wait_for(|| !process.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_early_failure_is_told() {
        let (tx, rx) = mpsc::channel();
        let launch = sh("exit 3", Path::new("/"));
        System
            .start(&launch, Box::new(move |m| tx.send(m).unwrap()))
            .unwrap();
        let message = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            message.contains("sh failed") && message.contains('3'),
            "{message}"
        );
    }

    #[test]
    fn only_programs_that_can_be_run_are_found() {
        assert!(System.find("sh").is_some_and(|p| p.is_absolute()));
        assert!(System.find("/bin/sh").is_some());
        assert_eq!(System.find("/etc/hostname"), None);
        assert_eq!(System.find("bin/sh"), None);
        assert_eq!(System.find("no-such-program-gitextrust"), None);
    }

    #[test]
    fn the_askpass_environment_of_this_program_is_not_passed_on() {
        let launch = sh("", Path::new("/"));
        let removed = |var: &dyn Fn(&str) -> Option<OsString>| -> Vec<String> {
            command(&launch, var)
                .get_envs()
                .filter(|(_, value)| value.is_none())
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect()
        };
        // The user's own helpers stay.
        let theirs = removed(&|_| Some("/usr/bin/ssh-askpass".into()));
        assert!(theirs.contains(&"GITEXTRUST_ASKPASS_SOCKET".to_owned()));
        assert!(
            !theirs
                .iter()
                .any(|n| n.contains("GIT_ASKPASS") && n != "GITEXTRUST_ASKPASS_SOCKET")
        );
        assert!(!theirs.iter().any(|n| n.starts_with("SSH_")));
        let own = gitext_git::askpass::current_program().unwrap();
        let ours = removed(&|_| Some(own.clone().into_os_string()));
        for name in ["GIT_ASKPASS", "SSH_ASKPASS", "SSH_ASKPASS_REQUIRE"] {
            assert!(ours.iter().any(|n| n == name), "{name}: {ours:?}");
        }
    }
}
