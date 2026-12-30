//! GitHub and GitHub Enterprise (GE's `GitHub3` plugin): the "GitHub" menu with "Fork/Clone
//! repository", the pull requests of the open repository's remotes, "Add upstream remote", and
//! the plugin's settings page. Nothing is asked of a server before the user opens one of these.

mod api;
mod create_pull_request;
mod fork_clone;
mod git_job;
mod hosted;
mod pull_requests;
mod remotes;
mod session;
pub(crate) mod settings;
mod upstream;

use std::path::{Path, PathBuf};

use egui::{Context, ScrollArea, Ui};
use gitext_git::GitRunner;
use gitext_ui::{Icon, widgets};

use crate::config::Prefs;
use crate::desktop::open_url;
use crate::plugins::PluginId;
use crate::{Action, Dialog, GitExtApp};
use api::Token;
use create_pull_request::CreatePullRequest;
use fork_clone::ForkClone;
use hosted::Remotes;
use pull_requests::PullRequests;
use session::{Env, Task, finished};
use settings::GitHubPrefs;
use upstream::Upstream;

/// What the menu asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    ForkClone,
    PullRequests,
    CreatePullRequest,
    AddUpstream,
}

/// Whether a remote of a repository with the URL `configured` (or, as git resolves it,
/// `resolved`) is on GitHub or one of `hosts`.
pub(crate) fn is_hosted(configured: Option<&str>, resolved: &str, hosts: &[String]) -> bool {
    [configured, Some(resolved)]
        .into_iter()
        .flatten()
        .any(|url| remotes::parse(url, hosts).is_some())
}

/// Why the entries about pull requests and remotes are greyed.
pub(crate) const NO_REPOSITORY: &str = "Open a repository first.";
const READING: &str = "Reading the remotes...";
const NO_REMOTE: &str = "No remote of this repository is on GitHub. GitHub Enterprise servers \
    are named on the GitHub page of the plugin settings.";

/// A window of the plugin that is higher than the program's scrolls.
fn scrolling<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    // The caption and the margins.
    let height = (ui.ctx().content_rect().height() - 72.0).max(120.0);
    let area = ScrollArea::vertical()
        .id_salt("github_window")
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, true]);
    widgets::scroll_area(ui, area, add_contents).inner
}

/// What a window about the open repository works with.
struct Repo {
    /// git in that repository.
    git: GitRunner,
    root: PathBuf,
    /// github.com and the Enterprise servers of the settings.
    hosts: Vec<String>,
}

impl Repo {
    /// Read its remotes on a thread.
    fn read_remotes(&self, ctx: &Context) -> Task<Remotes> {
        let (git, hosts) = (self.git.clone(), self.hosts.clone());
        Task::local(ctx, move || {
            hosted::read(&git, &hosts).map_err(api::Failure::other)
        })
    }
}

enum Window {
    ForkClone(Box<ForkClone>),
    PullRequests(Box<PullRequests>),
    Create(Box<CreatePullRequest>),
    Upstream(Box<Upstream>),
}

impl Window {
    /// The repository it is about; `None` for one that needs none.
    fn root(&self) -> Option<&Path> {
        match self {
            Self::ForkClone(_) => None,
            Self::PullRequests(w) => Some(w.root()),
            Self::Create(w) => Some(w.root()),
            Self::Upstream(w) => Some(w.root()),
        }
    }
}

/// What the menu knows of the remotes of the shown repository.
struct MenuRemotes {
    root: PathBuf,
    /// The frame the menu was last drawn in: a gap means it was opened anew.
    pass: u64,
    task: Option<Task<Remotes>>,
    /// Whether one is on GitHub, once that was read.
    hosted: Option<Result<bool, String>>,
}

/// The part of the application.
#[derive(Default)]
pub(crate) struct GitHub {
    /// Where to ask instead of GitHub: the headless tests' own server.
    api: Option<String>,
    window: Option<Window>,
    menu: Option<MenuRemotes>,
    /// Tokens kept for this run, by host. Nothing of them is written anywhere.
    tokens: Vec<(String, Token)>,
    /// The program git and ssh ask for passwords; `None`: this program.
    pub(crate) askpass: Option<PathBuf>,
}

impl GitHub {
    /// Whether a window is open.
    pub(crate) fn is_active(&self) -> bool {
        self.window.is_some()
    }

    pub(crate) fn log(&self) -> Option<&str> {
        match self.window.as_ref()? {
            Window::ForkClone(w) => w.log(),
            Window::PullRequests(w) => w.log(),
            Window::Create(_) => None,
            Window::Upstream(w) => w.log(),
        }
    }

    /// The application ends.
    pub(crate) fn shutdown(&mut self) {
        self.window = None;
        self.menu = None;
    }

    /// Drop a window that is about another repository than the one shown.
    pub(crate) fn retain(&mut self, root: Option<&Path>) {
        if self
            .window
            .as_ref()
            .and_then(Window::root)
            .is_some_and(|of| Some(of) != root)
        {
            self.window = None;
        }
    }
}

/// What a window asks the application for.
#[derive(Default)]
struct Outcome {
    close: bool,
    /// Open this repository.
    open: Option<PathBuf>,
    /// A message box: title and text.
    message: Option<(&'static str, String)>,
    keep_dialog_open: Option<bool>,
    /// Refs or remotes changed.
    reload: bool,
    /// Another branch was checked out.
    checked_out: bool,
}

/// Open `address` in the browser if it is a web page; returns whether it is one.
fn open_web_page(ctx: &Context, address: &str) -> bool {
    let lower = address.to_ascii_lowercase();
    let web = (lower.starts_with("https://") || lower.starts_with("http://"))
        && !address.contains(|c: char| c.is_control() || c.is_whitespace());
    if web {
        open_url(ctx, address);
    }
    web
}

impl GitExtApp {
    /// Ask this server instead of GitHub. For the headless tests.
    #[doc(hidden)]
    pub fn set_github_api(&mut self, url: &str) {
        self.github.api = Some(url.to_owned());
    }

    /// Whether git runs for a GitHub window.
    pub fn is_github_busy(&self) -> bool {
        match &self.github.window {
            None => false,
            Some(Window::ForkClone(w)) => w.is_busy(),
            Some(Window::PullRequests(w)) => w.is_busy(),
            Some(Window::Create(_)) => false,
            Some(Window::Upstream(w)) => w.is_busy(),
        }
    }

    /// git with the environment of the application, in `runner`'s folder.
    fn github_git(&self, mut runner: GitRunner) -> GitRunner {
        for (key, value) in &self.options.git_env {
            runner = runner.with_env(key, value);
        }
        runner
    }

    /// Why the menu's entries about the shown repository cannot act. Reads its remotes in the
    /// background each time the menu is opened; no server is asked.
    pub(crate) fn github_unavailable(&mut self, ctx: &Context) -> Option<String> {
        let Some(repo) = &self.repo else {
            self.github.menu = None;
            return Some(NO_REPOSITORY.to_owned());
        };
        let root = repo.root();
        let git = self.github_git(repo.info.runner());
        let hosts = self.plugins.settings.github.hosts();
        let pass = ctx.cumulative_pass_nr();
        let menu = &mut self.github.menu;
        if menu.as_ref().is_none_or(|m| m.root != root) {
            *menu = None;
        }
        let menu = menu.get_or_insert_with(|| MenuRemotes {
            root: root.clone(),
            pass: 0,
            task: None,
            hosted: None,
        });
        if menu.pass == 0 || pass.saturating_sub(menu.pass) > 2 {
            let repo = Repo { git, root, hosts };
            menu.task = Some(repo.read_remotes(ctx));
        }
        menu.pass = pass;
        if let Some(read) = finished(&mut menu.task) {
            menu.hosted = Some(match read {
                Ok(remotes) => Ok(!remotes.hosted.is_empty()),
                Err(failure) => Err(failure.text),
            });
        }
        match &menu.hosted {
            None => Some(READING.to_owned()),
            Some(Ok(true)) => None,
            Some(Ok(false)) => Some(NO_REMOTE.to_owned()),
            Some(Err(why)) => Some(why.clone()),
        }
    }

    pub(crate) fn github_command(&mut self, ctx: &Context, command: Command) {
        if !self.free_to_manage() {
            return;
        }
        // Another instance may have saved other hosts since.
        if let Some(dir) = &self.options.config_dir {
            self.plugins.settings.github = GitHubPrefs::load(dir);
        }
        let hosts = self.plugins.settings.github.hosts();
        let repo = self.repo.as_ref().map(|r| Repo {
            git: self.github_git(r.info.runner()),
            root: r.root(),
            hosts: hosts.clone(),
        });
        let askpass = self.github.askpass.clone();
        self.github.window = match (command, repo) {
            (Command::ForkClone, _) => Some(self.fork_clone(hosts)),
            (Command::PullRequests, Some(repo)) => {
                let window = PullRequests::new(ctx, repo, askpass);
                Some(Window::PullRequests(Box::new(window)))
            }
            (Command::CreatePullRequest, Some(repo)) => {
                let window = CreatePullRequest::new(ctx, repo);
                Some(Window::Create(Box::new(window)))
            }
            (Command::AddUpstream, Some(repo)) => {
                let window = Upstream::new(ctx, repo, askpass);
                Some(Window::Upstream(Box::new(window)))
            }
            (_, None) => None,
        };
        ctx.request_repaint();
    }

    fn fork_clone(&self, hosts: Vec<String>) -> Window {
        let runner = self.github_git(GitRunner::new("/"));
        // As the Clone dialog: where the last clone went, else beside the last repository.
        let destination = self.clone.prefs().destination.clone().or_else(|| {
            let recent = self.recent.paths().first()?;
            Some(recent.parent()?.display().to_string())
        });
        let askpass = self.github.askpass.clone();
        let destination = destination.unwrap_or_default();
        let window = ForkClone::new(hosts, runner, askpass, destination);
        Window::ForkClone(Box::new(window))
    }

    pub(crate) fn show_github(&mut self, ctx: &Context) {
        let keep_open = self.remotes.prefs.keep_dialog_open;
        let git = self.github_git(GitRunner::new("/"));
        let github = &mut self.github;
        let Some(window) = &mut github.window else {
            return;
        };
        let mut env = Env {
            api: github.api.as_deref(),
            git,
            tokens: &mut github.tokens,
        };
        let out = match window {
            Window::ForkClone(w) => w.show(ctx, &mut env, keep_open),
            Window::PullRequests(w) => w.show(ctx, &mut env, keep_open),
            Window::Create(w) => w.show(ctx, &mut env),
            Window::Upstream(w) => w.show(ctx, &mut env, keep_open),
        };
        if let Some(keep) = out.keep_dialog_open {
            self.remotes.set_keep_dialog_open(keep);
            ctx.request_repaint();
        }
        if out.close {
            self.github.window = None;
            ctx.request_repaint();
        }
        if let Some((title, text)) = out.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon: Icon::Warning,
            });
            ctx.request_repaint();
        }
        if out.reload {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
            }
            self.windows.reload();
            ctx.request_repaint();
        }
        if out.checked_out {
            self.update_submodules_after_checkout(ctx);
        }
        if let Some(path) = out.open {
            self.apply(ctx, vec![Action::OpenPath(path)]);
        }
    }

    /// What the plugin's entry of the Plugins menu does: its settings (GE's `Execute`).
    pub(crate) fn open_github_settings(&mut self, ctx: &Context) {
        self.open_plugin_settings(ctx, PluginId::GitHub);
    }
}
