//! GitHub and GitHub Enterprise (GE's `GitHub3` plugin): the "GitHub" menu with "Fork/Clone
//! repository", and the plugin's settings page. Nothing is asked of a server before the user
//! opens the window.

mod api;
mod fork_clone;
mod git_job;
mod remotes;
mod session;
pub(crate) mod settings;

use std::path::PathBuf;

use egui::Context;
use gitext_git::GitRunner;
use gitext_ui::Icon;

use crate::config::Prefs;
use crate::desktop::open_url;
use crate::plugins::PluginId;
use crate::{Action, Dialog, GitExtApp};
use api::Token;
use fork_clone::ForkClone;
use session::Env;
use settings::GitHubPrefs;

/// What the menu asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    ForkClone,
}

/// The part of the application.
#[derive(Default)]
pub(crate) struct GitHub {
    /// Where to ask instead of GitHub: the headless tests' own server.
    api: Option<String>,
    window: Option<Box<ForkClone>>,
    /// Tokens kept for this run, by host. Nothing of them is written anywhere.
    tokens: Vec<(String, Token)>,
    /// The program git and ssh ask for passwords; `None`: this program.
    pub(crate) askpass: Option<PathBuf>,
}

impl GitHub {
    /// Whether the window is open.
    pub(crate) fn is_active(&self) -> bool {
        self.window.is_some()
    }

    pub(crate) fn log(&self) -> Option<&str> {
        self.window.as_ref()?.log()
    }

    /// The application ends.
    pub(crate) fn shutdown(&mut self) {
        self.window = None;
    }
}

/// What the window asks the application for.
#[derive(Default)]
struct Outcome {
    close: bool,
    /// Open this repository.
    open: Option<PathBuf>,
    /// A message box: title and text.
    message: Option<(&'static str, String)>,
    keep_dialog_open: Option<bool>,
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

    /// Whether git runs for the GitHub window.
    pub fn is_github_busy(&self) -> bool {
        self.github.window.as_ref().is_some_and(|w| w.is_busy())
    }

    pub(crate) fn github_command(&mut self, ctx: &Context, command: Command) {
        if !self.free_to_manage() {
            return;
        }
        match command {
            Command::ForkClone => self.open_fork_clone(ctx),
        }
        ctx.request_repaint();
    }

    fn open_fork_clone(&mut self, ctx: &Context) {
        // Another instance may have saved other hosts since.
        if let Some(dir) = &self.options.config_dir {
            self.plugins.settings.github = GitHubPrefs::load(dir);
        }
        let hosts = self.plugins.settings.github.hosts();
        let mut runner = GitRunner::new("/");
        for (key, value) in &self.options.git_env {
            runner = runner.with_env(key, value);
        }
        // As the Clone dialog: where the last clone went, else beside the last repository.
        let destination = self.clone.prefs().destination.clone().or_else(|| {
            let recent = self.recent.paths().first()?;
            Some(recent.parent()?.display().to_string())
        });
        let askpass = self.github.askpass.clone();
        let destination = destination.unwrap_or_default();
        let window = ForkClone::new(hosts, runner, askpass, destination);
        self.github.window = Some(Box::new(window));
        ctx.request_repaint();
    }

    pub(crate) fn show_github(&mut self, ctx: &Context) {
        let keep_open = self.remotes.prefs.keep_dialog_open;
        let mut git = GitRunner::new("/");
        for (key, value) in &self.options.git_env {
            git = git.with_env(key, value);
        }
        let github = &mut self.github;
        let Some(window) = &mut github.window else {
            return;
        };
        let mut env = Env {
            api: github.api.as_deref(),
            git,
            tokens: &mut github.tokens,
        };
        let out = window.show(ctx, &mut env, keep_open);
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
