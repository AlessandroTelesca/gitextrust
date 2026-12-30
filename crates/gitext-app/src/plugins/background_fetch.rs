//! "Periodic background fetch" (GE's `BackgroundFetchPlugin`): off until an interval is set or
//! "on repository opening" is ticked.
//!
//! It never asks for anything, runs only while nothing else is going on in the application, never
//! twice at once, and stops with the repository it was started for. A list that wants to be read
//! again is read beside the one shown and then put in its place (`RepoView::reload_quietly`).

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use egui::{Context, Ui, ViewportId};
use gitext_git::{
    CancelToken, GitError, GitRunner, redact_passwords, ref_state, run_unattended, running_writes,
};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::{PluginCommand, PluginId, PluginSettings};
use crate::GitExtApp;
use crate::branch_dialogs::{group, labeled};
use crate::config::{Line, Prefs};

const DEFAULT_COMMAND: &str = "fetch --all";
/// GE's shortest interval, in seconds.
const MIN_INTERVAL: u32 = 5;
/// Failures make the pause longer, up to this many seconds (or the interval, if longer).
const MAX_BACKOFF: u64 = 3600;
/// GE's warning, as it stands on its settings page.
const WARNING: &str = "WARNING: be careful when force push with lease having the periodic \
                       background fetch enabled but chose not to auto-refresh after each \
                       fetch.\n\nYou could lose new commits pushed by others to the remote \
                       branch.\n\nBe sure to refresh the revision grid before doing a force push \
                       with lease.";

/// The plugin's settings, under GE's defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FetchPrefs {
    /// "Arguments of git command to run".
    pub(crate) command: String,
    /// Seconds; 0: none.
    pub(crate) interval: u32,
    pub(crate) refresh: bool,
    pub(crate) submodules: bool,
    pub(crate) on_open: bool,
}

impl Default for FetchPrefs {
    fn default() -> Self {
        Self {
            command: DEFAULT_COMMAND.to_owned(),
            interval: 0,
            refresh: false,
            submodules: false,
            on_open: false,
        }
    }
}

impl Prefs for FetchPrefs {
    const FILE: &'static str = "plugin_background_fetch.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let on = value.trim() == "yes";
            match key.trim() {
                "command" => value.clone_into(&mut prefs.command),
                "interval" => prefs.interval = value.trim().parse().unwrap_or(0),
                "refresh" => prefs.refresh = on,
                "submodules" => prefs.submodules = on,
                "on_open" => prefs.on_open = on,
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let yes_no = |on: bool| vec![if on { "yes" } else { "no" }.to_owned()];
        vec![
            ("command", vec![self.command.clone()]),
            ("interval", vec![self.interval.to_string()]),
            ("refresh", yes_no(self.refresh)),
            ("submodules", yes_no(self.submodules)),
            ("on_open", yes_no(self.on_open)),
        ]
    }
}

/// The menu entry opens the settings, as GE's.
pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    app.plugin_command(
        ctx,
        PluginCommand::Settings(Some(PluginId::BackgroundFetch)),
    );
}

pub(super) fn settings(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let prefs = &mut settings.background_fetch;
    let mut enter = false;
    group(ui, tr("Periodic background fetch"), |ui| {
        let caption = 250.0;
        labeled(
            ui,
            tr("Arguments of git command to run"),
            caption,
            |ui, label| {
                let size = egui::vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                let field = ui
                    .add_sized(size, widgets::text_box(&mut prefs.command))
                    .labelled_by(label);
                enter |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            },
        );
        labeled(
            ui,
            tr("Fetch every (seconds) - set to 0 to disable"),
            caption,
            |ui, label| {
                enter |= super::number(ui, &mut prefs.interval, label);
            },
        );
        ui.checkbox(&mut prefs.refresh, tr("Refresh view after fetch"));
        ui.checkbox(&mut prefs.submodules, tr("Fetch all submodules"));
        ui.checkbox(
            &mut prefs.on_open,
            tr("Fetch immediately on repository opening"),
        );
    });
    ui.label(trf(
        "The shortest interval is {0} seconds. The fetch never asks for a password: \
         one that needs it fails, and the Plugins menu says so.",
        &[&MIN_INTERVAL],
    ));
    ui.add_space(6.0);
    ui.label(tr(WARNING));
    enter
}

/// Seconds to wait after a fetch: the interval, doubled with every failure after the first.
fn pause(interval: u32, failures: u32) -> u64 {
    let interval = u64::from(interval.max(MIN_INTERVAL));
    let factor = 1_u64 << failures.saturating_sub(1).min(16);
    interval
        .saturating_mul(factor)
        .min(interval.max(MAX_BACKOFF))
}

/// What a fetch brought.
struct Done {
    cancelled: bool,
    failure: Option<String>,
    /// Some ref is not what it was.
    changed: bool,
}

/// The line of git's output that says what went wrong.
fn reason(output: &str) -> String {
    let lines = || output.lines().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        .or_else(|| lines().next_back())
        .unwrap_or(tr("git failed"))
        .to_owned()
}

fn fetch(runner: &GitRunner, prefs: &FetchPrefs, bare: bool, cancel: &CancelToken) -> Done {
    let before = ref_state(runner).ok();
    let mut commands = Vec::new();
    if prefs.submodules && !bare {
        let each = [
            "submodule",
            "foreach",
            "--recursive",
            "git",
            "fetch",
            "--all",
        ];
        commands.push(each.map(str::to_owned).to_vec());
    }
    let words =
        |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_owned).collect() };
    let mut command = words(&prefs.command);
    if command.is_empty() {
        command = words(DEFAULT_COMMAND);
    }
    commands.push(command);
    let mut failure = None;
    for args in commands {
        match run_unattended(runner, &args, cancel.clone()) {
            Ok(result) if result.success() => {}
            // git may quote the address of a proxy, password and all.
            Ok(result) => {
                failure = Some(redact_passwords(&reason(&result.output_log)).into_owned());
            }
            Err(GitError::Cancelled) => {
                return Done {
                    cancelled: true,
                    failure: None,
                    changed: false,
                };
            }
            Err(e) => failure = Some(e.to_string()),
        }
    }
    Done {
        cancelled: false,
        failure,
        changed: before != ref_state(runner).ok(),
    }
}

/// When to fetch, and the fetch under way.
pub(crate) struct BackgroundFetch {
    /// How long a second of the interval is: the tests shorten it.
    pub(crate) second: Duration,
    /// The repository and the settings `due` was reckoned for.
    scheduled: Option<(PathBuf, FetchPrefs)>,
    due: Option<Instant>,
    failures: u32,
    /// What went wrong the last time.
    error: Option<String>,
    running: Option<(CancelToken, Receiver<Done>)>,
    /// The threads that may still be running, those given up too.
    threads: Vec<(CancelToken, JoinHandle<()>)>,
    /// The list is to be read again.
    refresh: bool,
    /// How many fetches ran to their end.
    done: u64,
}

impl Default for BackgroundFetch {
    fn default() -> Self {
        Self {
            second: Duration::from_secs(1),
            scheduled: None,
            due: None,
            failures: 0,
            error: None,
            running: None,
            threads: Vec::new(),
            refresh: false,
            done: 0,
        }
    }
}

/// The repository shown.
struct Shown {
    root: PathBuf,
    runner: GitRunner,
    bare: bool,
}

impl BackgroundFetch {
    /// What the menu says about the last fetch: why it failed.
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn after(&self, now: Instant, seconds: u64) -> Instant {
        let times = u32::try_from(seconds).unwrap_or(u32::MAX);
        now + self.second.saturating_mul(times)
    }

    /// Give the running fetch up: git is killed.
    fn stop(&mut self) {
        if let Some((cancel, _)) = self.running.take() {
            cancel.cancel();
        }
    }

    /// Stop it and wait: git has a session of its own and would outlive the application.
    pub(crate) fn shutdown(&mut self) {
        self.stop();
        self.due = None;
        for (cancel, thread) in self.threads.drain(..) {
            cancel.cancel();
            let _ = thread.join();
        }
    }

    /// Once a frame, also while the window is not drawn. `quiet`: the user is doing nothing
    /// that a fetch could get in the way of; `ready`: neither is the repository.
    fn tick(
        &mut self,
        ctx: &Context,
        shown: Option<Shown>,
        prefs: &FetchPrefs,
        quiet: bool,
        ready: bool,
    ) {
        self.threads.retain(|(_, t)| !t.is_finished());
        let now = Instant::now();
        let Some(shown) = shown else {
            self.stop();
            self.scheduled = None;
            self.due = None;
            self.error = None;
            self.refresh = false;
            return;
        };
        let interval = (prefs.interval > 0).then(|| prefs.interval.max(MIN_INTERVAL));
        let same = |s: &(PathBuf, FetchPrefs)| s.0 == shown.root;
        let opened = !self.scheduled.as_ref().is_some_and(same);
        if opened || self.scheduled.as_ref().is_some_and(|s| s.1 != *prefs) {
            self.stop();
            self.failures = 0;
            self.error = None;
            self.refresh &= !opened;
            self.due = if opened && prefs.on_open {
                Some(now)
            } else {
                interval.map(|i| self.after(now, u64::from(i)))
            };
            self.scheduled = Some((shown.root.clone(), prefs.clone()));
        }
        if let Some((_, rx)) = &self.running
            && let Ok(done) = rx.try_recv()
        {
            self.running = None;
            if !done.cancelled {
                self.done += 1;
                self.failures = match done.failure {
                    Some(_) => self.failures.saturating_add(1),
                    None => 0,
                };
                self.error = done.failure;
                self.refresh |= done.changed && prefs.refresh;
                self.due = interval.map(|i| self.after(now, pause(i, self.failures)));
            }
        }
        if self.running.is_some() && !quiet {
            // Something else starts: it goes first, and the fetch is made up for.
            self.stop();
            self.due = Some(now);
        }
        if self.running.is_some() {
            return;
        }
        let Some(due) = self.due else {
            return;
        };
        if due > now {
            ctx.request_repaint_after(due - now);
        } else if quiet && ready && self.threads.is_empty() {
            self.start(ctx, shown, prefs.clone());
        } else {
            // GE looks every second whether git still runs.
            ctx.request_repaint_after(self.second);
        }
    }

    fn start(&mut self, ctx: &Context, shown: Shown, prefs: FetchPrefs) {
        let cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        let (token, wake) = (cancel.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("git-background-fetch".into())
            .spawn(move || {
                let _ = tx.send(fetch(&shown.runner, &prefs, shown.bare, &token));
                wake.request_repaint_of(ViewportId::ROOT);
            });
        self.due = None;
        match spawned {
            Ok(thread) => {
                self.threads.push((cancel.clone(), thread));
                self.running = Some((cancel, rx));
            }
            Err(e) => self.error = Some(trf("Cannot start a thread: {0}", &[&e])),
        }
    }
}

impl GitExtApp {
    /// How long a second of the fetch interval lasts. For the headless tests.
    #[doc(hidden)]
    pub fn set_background_fetch_second(&mut self, second: Duration) {
        self.plugins.fetch.second = second;
    }

    /// How many background fetches ran to their end.
    pub fn background_fetches(&self) -> u64 {
        self.plugins.fetch.done
    }

    /// Whether a background fetch is running.
    pub fn is_background_fetching(&self) -> bool {
        self.plugins.fetch.running.is_some()
    }

    /// Whether nothing is in progress that a fetch or a new list could get in the way of: no
    /// dialog, question or command, no commit or stash window, no git of ours that writes.
    fn is_quiet(&self, root: &Path) -> bool {
        self.free_to_manage()
            && !self.quit.is_asking()
            && self.filter.dialog.is_none()
            && !self.windows.is_working()
            && !running_writes().iter().any(|git| git.cwd.starts_with(root))
    }

    /// The clock of the background fetch.
    pub(crate) fn background_tick(&mut self, ctx: &Context) {
        let shown = self.repo.as_ref().map(|r| {
            let mut runner = r.info.runner();
            for (key, value) in &self.options.git_env {
                runner = runner.with_env(key, value);
            }
            Shown {
                root: r.info.root().to_owned(),
                runner,
                bare: r.is_bare(),
            }
        });
        let prefs = &self.plugins.settings.background_fetch;
        // Switched off, as it is by default, it does not even look.
        let off = prefs.interval == 0 && !prefs.on_open && self.plugins.fetch.running.is_none();
        let quiet = !off && shown.as_ref().is_some_and(|s| self.is_quiet(&s.root));
        // A merge or rebase that waits, and an index another git has locked, are in progress.
        let ready = !off
            && self.repo.as_ref().is_some_and(|r| {
                !r.is_loading()
                    && r.operation().is_none()
                    && !r.info.git_dir.join("index.lock").exists()
            });
        self.plugins.fetch.tick(
            ctx,
            shown,
            &self.plugins.settings.background_fetch,
            quiet,
            ready,
        );
    }

    /// Show what a background fetch brought, without moving the list under the user.
    pub(crate) fn show_fetched(&mut self, ctx: &Context) {
        let Some(root) = self.repo.as_ref().map(|r| r.info.root().to_owned()) else {
            return;
        };
        let waiting = self.plugins.fetch.refresh
            || self.repo.as_ref().is_some_and(|r| r.quiet_reload_ready());
        if !waiting || !self.is_quiet(&root) || egui::Popup::is_any_open(ctx) {
            return;
        }
        let Some(r) = &mut self.repo else {
            return;
        };
        if r.quiet_reload_ready() {
            r.take_quiet_reload();
            ctx.request_repaint();
        }
        if self.plugins.fetch.refresh && !r.is_loading() {
            self.plugins.fetch.refresh = false;
            r.reload_quietly();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_make_the_pause_longer_up_to_an_hour() {
        assert_eq!(pause(60, 0), 60);
        assert_eq!(pause(60, 1), 60);
        assert_eq!(pause(60, 2), 120);
        assert_eq!(pause(60, 4), 480);
        assert_eq!(pause(60, 40), 3600);
        assert_eq!(pause(7200, 3), 7200);
        assert_eq!(pause(1, 0), 5);
    }

    #[test]
    fn git_says_what_went_wrong() {
        let output = "Fetching origin\nfatal: could not read Username\nerror: could not fetch";
        assert_eq!(reason(output), "fatal: could not read Username");
        assert_eq!(reason("Fetching origin\n\n"), "Fetching origin");
        assert_eq!(reason(""), "git failed");
    }
}
