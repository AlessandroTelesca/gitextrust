//! Build server integration (GE's `BuildServerIntegration`): the status of the builds of each
//! commit in the list, the "Build Report" tab and the settings page, for GitHub Actions,
//! GitLab, Jenkins, AppVeyor, Azure DevOps and TeamCity.
//!
//! A server is asked only after integration was switched on for the repository on this
//! machine ([`settings`]); logins are with git's credential helpers only ([`login`]).

mod adapters;
mod chooser;
pub(crate) mod client;
mod credentials_dialog;
mod detect;
mod login;
pub(crate) mod model;
pub(crate) mod page;
pub(crate) mod report;
pub(crate) mod settings;
#[cfg(test)]
mod tests;
mod watcher;
mod xml;

use gitext_i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use egui::{Align, Context, Layout, RichText, Ui, UiBuilder, ViewportId, vec2};
use gitext_git::GitRunner;
use gitext_ui::theme::palette;
use gitext_ui::{Icon, icons};

use crate::GitExtApp;
use client::Login;
use credentials_dialog::{Answer, LoginDialog};
use login::Place;
use settings::{BuildSettings, ServerKind};
use watcher::{News, Spec, Watcher};

/// Where the public services are asked.
const GITHUB_API: &str = "https://api.github.com";
const APPVEYOR_API: &str = "https://ci.appveyor.com";

/// What a control of the build status asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuildCommand {
    /// Ask for the login again.
    Credentials,
    /// Hide the message about the server.
    Dismiss,
}

/// Which parts of the column of the list are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BuildColumn {
    pub(crate) icon: bool,
    pub(crate) text: bool,
}

/// The build server of the repository shown.
struct Repository {
    common_dir: PathBuf,
    settings: BuildSettings,
    watcher: Option<Watcher>,
    /// Whether a watcher was started for these settings.
    started: bool,
    /// Why the server did not answer the last time.
    error: Option<String>,
    /// The server refused the login.
    refused: bool,
    /// The message that was closed: it does not come back.
    dismissed: Option<String>,
    /// About the login that was entered.
    note: Option<String>,
}

/// The part of the application.
#[derive(Default)]
pub(crate) struct BuildServers {
    /// Where to ask instead of the public services: the headless tests' own server.
    api: Option<String>,
    second: Option<Duration>,
    repo: Option<Repository>,
    /// The logins entered in this run.
    logins: HashMap<Place, Login>,
    /// The servers whose login was asked for without the user wanting it: once in a run.
    asked: HashSet<Place>,
    dialog: Option<Box<LoginDialog>>,
    /// Logins being handed to git's helpers; what is to be said about them.
    storing: Vec<Receiver<Option<String>>>,
}

impl BuildServers {
    pub(crate) fn is_active(&self) -> bool {
        self.dialog.is_some()
    }

    /// Stop asking and forget the repository: another one is opened.
    pub(crate) fn close(&mut self) {
        self.repo = None;
        self.dialog = None;
    }

    /// Ask the server again now.
    pub(crate) fn poke(&self) {
        if let Some(watcher) = self.repo.as_ref().and_then(|r| r.watcher.as_ref()) {
            watcher.poke();
        }
    }

    /// Whether the "Build Report" tab is wanted.
    pub(crate) fn show_report(&self) -> bool {
        self.repo
            .as_ref()
            .is_some_and(|r| r.settings.active().is_some() && r.settings.show_report)
    }

    fn github_api(&self) -> &str {
        self.api.as_deref().unwrap_or(GITHUB_API)
    }

    fn appveyor_api(&self) -> &str {
        self.api.as_deref().unwrap_or(APPVEYOR_API)
    }

    /// The server's address and the place of its login.
    fn server(&self, kind: ServerKind, settings: &BuildSettings) -> (String, Option<Place>) {
        let address = login::address(kind, settings, self.github_api(), self.appveyor_api());
        (address.to_owned(), login::place(kind, settings, address))
    }

    /// Hand `login` to git's helpers on a thread.
    fn store_login(&mut self, ctx: &Context, git: GitRunner, place: Place, login: Login) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned =
            std::thread::Builder::new()
                .name("build-server-login".into())
                .spawn(move || {
                    let note = match login::store(&git, &place, &login) {
                    Ok(true) => None,
                    Ok(false) => Some(
                        tr("No git credential helper is configured: the login is kept for this \
                         run only.")
                            .to_owned(),
                    ),
                    Err(e) => Some(trf("The login could not be stored: {0}", &[&e])),
                };
                    let _ = tx.send(note);
                    ctx.request_repaint_of(ViewportId::ROOT);
                });
        if spawned.is_ok() {
            self.storing.push(rx);
        }
    }
}

/// The line about the server in the corner of the list: said once, until it is closed or the
/// server answers again.
pub(crate) fn notice(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<crate::Action>) {
    let Some(repo) = &app.builds.repo else { return };
    let message = match (&repo.error, &repo.note) {
        (Some(error), _) => trf("Build status: {0}", &[&error]),
        (None, Some(note)) => note.clone(),
        (None, None) => return,
    };
    if repo.dismissed.as_deref() == Some(&message) {
        return;
    }
    let rect = ui.max_rect().shrink2(vec2(24.0, 4.0));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Max)),
        |ui| {
            egui::Frame::NONE
                .fill(palette().tooltip_bg)
                .stroke(egui::Stroke::new(1.0, palette().control_border))
                .inner_margin(egui::Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    // One line, from its right end: the frame hugs what is in it, in the corner.
                    let line = vec2(ui.available_width(), ui.spacing().interact_size.y);
                    ui.allocate_ui_with_layout(line, Layout::right_to_left(Align::Center), |ui| {
                        let close = ui.button("✖").on_hover_text(tr("Hide this message"));
                        close.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                tr("Hide the build server message"),
                            )
                        });
                        if close.clicked() {
                            actions.push(crate::Action::Build(BuildCommand::Dismiss));
                        }
                        if repo.refused && ui.button(tr("Credentials...")).clicked() {
                            actions.push(crate::Action::Build(BuildCommand::Credentials));
                        }
                        let text = RichText::new(&message).color(palette().tooltip_text);
                        // What is left beside the icon.
                        let width = (ui.available_width() - 24.0).max(60.0);
                        ui.scope(|ui| {
                            ui.set_max_width(width);
                            ui.add(egui::Label::new(text).truncate())
                                .on_hover_text(&message);
                        });
                        ui.add(icons::image(ui.ctx(), Icon::Warning));
                    });
                });
        },
    );
}

impl GitExtApp {
    /// Ask this server instead of GitHub and AppVeyor. For the headless tests.
    #[doc(hidden)]
    pub fn set_build_server_api(&mut self, url: &str) {
        self.builds.api = Some(url.to_owned());
    }

    /// How long a second of the pauses between questions lasts. For the headless tests.
    #[doc(hidden)]
    pub fn set_build_server_second(&mut self, second: Duration) {
        self.builds.second = Some(second);
    }

    /// Save these settings for the repository shown, integration on, as the settings page
    /// does: `kind` is the server's name there. For the headless tests.
    #[doc(hidden)]
    pub fn set_up_build_server(&mut self, kind: &str, values: &[(&str, &str)]) {
        let kind = ServerKind::from_name(kind).expect("a server");
        let dir = self.options.config_dir.clone().expect("a folder");
        let common_dir = self
            .repo
            .as_ref()
            .expect("a repository")
            .info
            .common_dir
            .clone();
        let before = BuildSettings::of(&dir, &common_dir).expect("readable");
        let mut settings = before.clone();
        settings.kind = Some(kind);
        settings.enabled = true;
        settings.show_report = true;
        for &(field, value) in values {
            let key = kind.keys().iter().find(|k| **k == field);
            settings.set(key.expect("a field of the server"), value);
        }
        settings.store(&before, &dir, &common_dir).expect("saved");
        self.builds.close();
    }

    /// Whether a build server is being asked. For the headless tests.
    #[doc(hidden)]
    pub fn is_watching_builds(&self) -> bool {
        self.builds
            .repo
            .as_ref()
            .is_some_and(|r| r.watcher.is_some())
    }

    /// How many commits have a build status. For the headless tests.
    #[doc(hidden)]
    pub fn commits_with_builds(&self) -> usize {
        self.grid.builds.len()
    }

    /// git for the logins, which are asked for outside of any repository.
    pub(crate) fn build_git(&self) -> GitRunner {
        let mut git = match &self.repo {
            Some(r) => r.info.runner(),
            None => GitRunner::new("/"),
        };
        for (key, value) in &self.options.git_env {
            git = git.with_env(key, value);
        }
        git
    }

    /// Once a frame: start and stop asking the server, and take what it said.
    pub(crate) fn poll_builds(&mut self, ctx: &Context) {
        self.builds.storing.retain(|rx| match rx.try_recv() {
            Ok(note) => {
                if let (Some(repo), Some(note)) = (&mut self.builds.repo, note) {
                    repo.note = Some(note);
                }
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        // Nothing is copied while nothing changes: this runs every frame.
        let Some(view) = &self.repo else {
            self.builds.close();
            self.grid.builds.clear();
            self.grid.build_column = None;
            return;
        };
        let known = self.builds.repo.as_ref().map(|r| &r.common_dir);
        if known != Some(&view.info.common_dir) {
            let common_dir = view.info.common_dir.clone();
            // Only a file is read: with integration off, nothing else happens.
            let settings = self
                .options
                .config_dir
                .as_ref()
                .and_then(|dir| BuildSettings::of(dir, &common_dir).ok())
                .unwrap_or_default();
            self.grid.builds.clear();
            self.builds.dialog = None;
            self.builds.repo = Some(Repository {
                common_dir,
                settings,
                watcher: None,
                started: false,
                error: None,
                refused: false,
                dismissed: None,
                note: None,
            });
        }
        let Some(repo) = &self.builds.repo else {
            return;
        };
        let active = repo.settings.active();
        if let Some(kind) = active
            && !repo.started
        {
            let (address, place) = self.builds.server(kind, &repo.settings);
            let login = place
                .as_ref()
                .and_then(|p| self.builds.logins.get(p))
                .cloned();
            let folder = self
                .repo
                .as_ref()
                .and_then(|r| r.info.root().file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let spec = Spec {
                kind,
                settings: repo.settings.clone(),
                address,
                place,
                login,
                git: self.build_git(),
                folder,
                second: self.builds.second.unwrap_or(Duration::from_secs(1)),
            };
            let wake = ctx.clone();
            let started = Watcher::start(
                spec,
                Arc::new(move || wake.request_repaint_of(ViewportId::ROOT)),
            );
            if let Some(repo) = &mut self.builds.repo {
                repo.started = true;
                match started {
                    Ok(watcher) => repo.watcher = Some(watcher),
                    Err(e) => repo.error = Some(e),
                }
            }
        }

        let free = self.free_to_manage();
        let prefs = self.grid_prefs;
        let Some(repo) = &mut self.builds.repo else {
            return;
        };
        let mut changed = false;
        if let Some(watcher) = &repo.watcher {
            for news in watcher.news() {
                changed = true;
                match news {
                    News::Build(build) => {
                        self.grid.builds.add(*build);
                    }
                    News::Fine => repo.error = None,
                    News::Failed(error) => repo.error = Some(error),
                    News::Refused(error) => {
                        repo.error = Some(error);
                        repo.refused = true;
                    }
                }
            }
        }
        if repo.refused {
            repo.watcher = None;
        }
        if changed {
            ctx.request_repaint();
        }
        let shown = active.is_some() && (prefs.show_build_icon || prefs.show_build_text);
        self.grid.build_column = shown.then_some(BuildColumn {
            icon: prefs.show_build_icon,
            text: prefs.show_build_text,
        });
        // Asked for when nothing else is open.
        if repo.refused && free && self.builds.dialog.is_none() {
            self.ask_build_login();
        }
    }

    /// The server of the repository shown, and where its login is.
    fn build_place(&self) -> Option<(ServerKind, Place)> {
        let settings = &self.builds.repo.as_ref()?.settings;
        let kind = settings.kind?;
        Some((kind, self.builds.server(kind, settings).1?))
    }

    /// Ask for a refused server's login by itself, if that was not done before.
    fn ask_build_login(&mut self) {
        if let Some((kind, place)) = self.build_place()
            && self.builds.asked.insert(place.clone())
        {
            self.builds.dialog = Some(Box::new(LoginDialog::new(kind, place)));
        }
    }

    fn open_build_login(&mut self) {
        if let Some((kind, place)) = self.build_place() {
            self.builds.dialog = Some(Box::new(LoginDialog::new(kind, place)));
        }
    }

    pub(crate) fn build_command(&mut self, command: BuildCommand) {
        match command {
            BuildCommand::Credentials => self.open_build_login(),
            BuildCommand::Dismiss => {
                if let Some(repo) = &mut self.builds.repo {
                    repo.dismissed = match (&repo.error, &repo.note) {
                        (Some(error), _) => Some(trf("Build status: {0}", &[&error])),
                        (None, note) => note.clone(),
                    };
                }
            }
        }
    }

    /// The dialog that asks for a login.
    pub(crate) fn show_build_login(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.builds.dialog.take() else {
            return;
        };
        match dialog.show(ctx) {
            Answer::Open => self.builds.dialog = Some(dialog),
            Answer::Cancel => ctx.request_repaint(),
            Answer::Ok(login) => {
                self.use_build_login(ctx, dialog.place, login);
                ctx.request_repaint();
            }
        }
    }

    fn use_build_login(&mut self, ctx: &Context, place: Place, login: Login) {
        let used = login != Login::Guest;
        self.builds.logins.insert(place.clone(), login.clone());
        if used {
            let git = self.build_git();
            self.builds.store_login(ctx, git, place, login);
        }
        let dir = self.options.config_dir.clone();
        let Some(repo) = &mut self.builds.repo else {
            return;
        };
        let before = repo.settings.clone();
        repo.settings.use_login = used;
        if let Some(dir) = dir
            && let Err(e) = repo.settings.store(&before, &dir, &repo.common_dir)
        {
            repo.note = Some(trf("The build server settings cannot be saved: {0}", &[&e]));
        }
        // Start over with it.
        repo.watcher = None;
        repo.started = false;
        repo.refused = false;
        repo.error = None;
        repo.dismissed = None;
    }

    /// The settings page saved `settings` for the repository shown, with `login` if one was
    /// typed there.
    pub(crate) fn build_settings_saved(&mut self, ctx: &Context, saved: page::Saved) {
        let place = saved
            .settings
            .kind
            .and_then(|kind| self.builds.server(kind, &saved.settings).1);
        if saved.forgot {
            // Of whichever server: what is stored for this one goes too.
            self.builds.logins.clear();
        }
        if let Some(login) = saved.login
            && let Some(place) = place
        {
            self.builds.logins.insert(place.clone(), login.clone());
            let git = self.build_git();
            self.builds.store_login(ctx, git, place, login);
        }
        if let Some(repo) = &mut self.builds.repo
            && repo.common_dir == saved.common_dir
        {
            self.grid.builds.clear();
            *repo = Repository {
                common_dir: saved.common_dir,
                settings: saved.settings,
                watcher: None,
                started: false,
                error: None,
                refused: false,
                dismissed: None,
                note: repo.note.take(),
            };
        }
    }
}
