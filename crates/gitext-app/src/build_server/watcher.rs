//! The thread that asks a build server, as GE's `BuildServerWatcher` does: the builds that run,
//! the finished ones of the last three days and then all of them; after that the running ones
//! every 10 seconds while there are any and every 2 minutes while there are none, with the
//! newly finished ones. A failure makes the pause longer, up to an hour; a refused login stops
//! it until the user gives another one.

use gitext_i18n::trf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use gitext_git::{CancelToken, GitRunner, list_remotes};

use super::adapters::{self, Adapter, Names, Setup};
use super::client::{Fail, Login};
use super::login::{self, Place};
use super::model::{BuildInfo, BuildStatus};
use super::settings::{BuildSettings, ServerKind};
use crate::fmt;
use crate::http::Cancel;

/// Seconds between questions while builds run, and while none does.
const SHORT: u32 = 10;
const LONG: u32 = 120;
const MAX_BACKOFF: u32 = 3600;
/// How far back the first question for finished builds goes, in milliseconds.
const RECENT: i64 = 3 * 86_400_000;

/// What a watcher is started with.
pub(super) struct Spec {
    pub(super) kind: ServerKind,
    pub(super) settings: BuildSettings,
    pub(super) address: String,
    pub(super) place: Option<Place>,
    /// The login chosen in this run; without one the helpers are asked, if the settings say a
    /// login is used or the server refuses a guest.
    pub(super) login: Option<Login>,
    /// git in the repository.
    pub(super) git: GitRunner,
    /// The name of the repository's folder.
    pub(super) folder: String,
    /// How long a second of the pauses is: the tests shorten it.
    pub(super) second: Duration,
}

/// What the watcher tells.
#[derive(Debug)]
pub(super) enum News {
    Build(Box<BuildInfo>),
    /// A round of questions was answered.
    Fine,
    Failed(String),
    /// The server wants a login, or another one: nothing more is asked.
    Refused(String),
}

/// The thread; dropping this stops it, and what it says afterwards goes nowhere.
pub(super) struct Watcher {
    news: Receiver<News>,
    poke: Sender<()>,
    cancel: Cancel,
    git_cancel: CancelToken,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.git_cancel.cancel();
    }
}

impl Watcher {
    pub(super) fn start(spec: Spec, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let (tx, news) = mpsc::channel();
        let (poke, poked) = mpsc::channel();
        let cancel = Cancel::default();
        let git_cancel = CancelToken::new();
        let tokens = (cancel.clone(), git_cancel.clone());
        std::thread::Builder::new()
            .name("build-server".into())
            .spawn(move || {
                let tell = |news: News| {
                    if tx.send(news).is_ok() {
                        wake();
                    }
                };
                run(&spec, &poked, &tokens.0, &tokens.1, &tell);
            })
            .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))?;
        Ok(Self {
            news,
            poke,
            cancel,
            git_cancel,
        })
    }

    pub(super) fn news(&self) -> impl Iterator<Item = News> + '_ {
        self.news.try_iter()
    }

    /// Ask now: the user refreshed.
    pub(super) fn poke(&self) {
        let _ = self.poke.send(());
    }
}

/// `repoProject` and `repoName` of the address of a remote (GE's `RepoNameExtractor`).
fn names_of(url: &str) -> (String, String) {
    let mut parts = url
        .trim_end_matches('/')
        .rsplit(['/', ':', '\\'])
        .map(str::to_owned);
    let repository = parts.next().unwrap_or_default();
    let repository = repository
        .strip_suffix(".git")
        .map_or_else(|| repository.clone(), str::to_owned);
    (parts.next().unwrap_or_default(), repository)
}

/// What the variables in the settings stand for: the remote of the current branch, else the
/// first one.
fn read_names(git: &GitRunner, settings: &BuildSettings, kind: ServerKind, folder: &str) -> Names {
    let mut names = Names {
        folder: folder.to_owned(),
        ..Default::default()
    };
    // git is asked only if a field has a variable.
    if !kind.keys().iter().any(|k| settings.get(k).contains("{c")) {
        return names;
    }
    let remotes = list_remotes(git).unwrap_or_default();
    let upstream = git
        .run(["rev-parse", "--symbolic-full-name", "@{upstream}"])
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let upstream = upstream.strip_prefix("refs/remotes/").unwrap_or_default();
    let current = remotes.iter().find(|r| {
        upstream
            .strip_prefix(&r.name)
            .is_some_and(|rest| rest.starts_with('/'))
    });
    if let Some(remote) = current.or_else(|| remotes.first()) {
        (names.project, names.repository) = names_of(&remote.fetch_url);
    }
    names
}

/// What is known between the rounds.
struct Polling {
    loaded: bool,
    running: bool,
    /// Builds ran since the finished ones were last asked for.
    saw_running: bool,
    /// The start of the oldest build that was seen running, or when the watcher started.
    since: i64,
    asked_finished: Instant,
    poked: bool,
}

impl Polling {
    fn new() -> Self {
        Self {
            loaded: false,
            running: false,
            saw_running: false,
            since: fmt::now_unix() * 1000,
            asked_finished: Instant::now(),
            poked: false,
        }
    }

    fn round(
        &mut self,
        adapter: &mut dyn Adapter,
        long: Duration,
        emit: &mut dyn FnMut(BuildInfo),
    ) -> Result<(), Fail> {
        let mut since = self.since;
        let running = adapter.running(&mut |build| {
            if build.status == BuildStatus::InProgress && build.start > 0 {
                since = since.min(build.start);
            }
            emit(build);
        })?;
        self.since = since;
        let ended = self.running && !running;
        self.running = running;
        self.saw_running |= running;
        if !self.loaded {
            adapter.finished(Some(fmt::now_unix() * 1000 - RECENT), emit)?;
            adapter.finished(None, emit)?;
            self.loaded = true;
            self.asked_finished = Instant::now();
        } else if self.poked
            || (self.saw_running && (ended || self.asked_finished.elapsed() >= long))
        {
            adapter.finished(Some(self.since), emit)?;
            self.saw_running = running;
            self.asked_finished = Instant::now();
        }
        self.poked = false;
        Ok(())
    }
}

/// The pause after a round, in seconds.
fn pause(running: bool, failures: u32) -> u32 {
    match failures {
        0 if running => SHORT,
        0 => LONG,
        failures => SHORT
            .saturating_mul(1 << (failures - 1).min(16))
            .min(MAX_BACKOFF),
    }
}

fn run(
    spec: &Spec,
    poked: &Receiver<()>,
    cancel: &Cancel,
    git_cancel: &CancelToken,
    tell: &dyn Fn(News),
) {
    // The helpers are asked at most once.
    let mut filled = spec.login.is_some();
    let mut login = spec.login.clone().unwrap_or_default();
    let fill = || {
        let place = spec.place.as_ref()?;
        login::fill(&spec.git, place, git_cancel)
    };
    if !filled && spec.settings.use_login {
        filled = true;
        login = fill().unwrap_or_default();
    }
    let names = read_names(&spec.git, &spec.settings, spec.kind, &spec.folder);
    let mut failures = 0_u32;
    'login: loop {
        let setup = Setup {
            settings: &spec.settings,
            address: &spec.address,
            login: &login,
            cancel,
            names: &names,
        };
        let mut adapter = match adapters::build(spec.kind, &setup) {
            Ok(adapter) => adapter,
            Err(fail) => return tell(News::Failed(fail.text().to_owned())),
        };
        let mut polling = Polling::new();
        loop {
            let round = polling.round(adapter.as_mut(), spec.second * LONG, &mut |build| {
                if !cancel.is_cancelled() {
                    tell(News::Build(Box::new(build)));
                }
            });
            if cancel.is_cancelled() {
                return;
            }
            match round {
                Ok(()) => {
                    failures = 0;
                    tell(News::Fine);
                }
                Err(Fail::Cancelled) => return,
                Err(Fail::Unauthorized(text)) => {
                    if !filled && login == Login::Guest {
                        filled = true;
                        if let Some(found) = fill() {
                            login = found;
                            continue 'login;
                        }
                    }
                    return tell(News::Refused(text));
                }
                Err(fail) => {
                    failures = failures.saturating_add(1);
                    tell(News::Failed(fail.text().to_owned()));
                }
            }
            match poked.recv_timeout(spec.second * pause(polling.running, failures)) {
                Ok(()) => {
                    while poked.try_recv().is_ok() {}
                    polling.poked = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_as_ge_and_longer_after_failures() {
        assert_eq!(pause(true, 0), 10);
        assert_eq!(pause(false, 0), 120);
        assert_eq!(pause(true, 1), 10);
        assert_eq!(pause(false, 3), 40);
        assert_eq!(pause(false, 100), 3600);
    }

    #[test]
    fn names_of_remote_addresses() {
        for url in [
            "https://example.com/proj/repo.git",
            "git@example.com:proj/repo.git",
            "/srv/proj/repo/",
        ] {
            assert_eq!(
                names_of(url),
                ("proj".to_owned(), "repo".to_owned()),
                "{url}"
            );
        }
    }

    /// Records what it is asked for.
    struct Fake {
        running: Vec<bool>,
        asked: Vec<Option<i64>>,
    }

    impl Adapter for Fake {
        fn running(&mut self, _emit: &mut dyn FnMut(BuildInfo)) -> Result<bool, Fail> {
            Ok(self.running.remove(0))
        }

        fn finished(
            &mut self,
            since: Option<i64>,
            _emit: &mut dyn FnMut(BuildInfo),
        ) -> Result<(), Fail> {
            self.asked.push(since);
            Ok(())
        }
    }

    #[test]
    fn finished_builds_are_asked_for_again_only_after_running_ones() {
        let mut fake = Fake {
            running: vec![false, false, true, true, false, false],
            asked: Vec::new(),
        };
        let mut polling = Polling::new();
        let long = Duration::from_secs(3600);
        let mut counts = Vec::new();
        for _ in 0..6 {
            polling.round(&mut fake, long, &mut |_| {}).unwrap();
            counts.push(fake.asked.len());
        }
        // The last three days and all; nothing until what ran has ended.
        assert_eq!(counts, [2, 2, 2, 2, 3, 3]);
        assert!(fake.asked[1].is_none() && fake.asked[2].is_some());
    }
}
