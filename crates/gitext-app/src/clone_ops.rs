//! Cloning: what the Clone dialog is filled with, its git commands and what follows them (GE's
//! `FormClone`, `GitUICommands.StartCloneDialog`).
//!
//! It needs no open repository. The clone and the listing of the branches of the source each
//! run on a [`CommandRunner`]: the clone with a process window, both with password questions.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use egui::{Context, Event, ViewportCommand, ViewportId};
use gitext_git::{
    CloneBranch, CloneOptions, CloneResult, GitError, GitRunner, PartialClone, RemoteContext,
    clone_repository, discover, list_remote_branches, list_remotes, redact_passwords,
};
use gitext_ui::Icon;

use crate::clone_dialog::{CloneDialog, DialogAction};
use crate::config::Prefs;
use crate::config::{ClonePrefs, ConfigDir, strip_password};
use crate::config::{keep_choice, remember};
use crate::dialogs;
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Wake, Window};
use crate::repo::RepoView;

/// How many frames the clipboard may take to arrive after it was asked for.
const CLIPBOARD_FRAMES: u64 = 10;

/// How a `git clone` ended.
#[derive(Debug, Default)]
struct Cloned {
    success: bool,
    cancelled: bool,
    /// git could not be run.
    error: Option<String>,
    partial: Option<PartialClone>,
}

enum Done {
    Cloned(Cloned),
    Branches {
        source: String,
        /// `None`: cancelled.
        result: Option<Result<Vec<String>, String>>,
    },
}

impl CommandResult for Done {
    fn end(&self) -> End {
        match self {
            Self::Cloned(c) if c.success => End::Succeeded,
            Self::Cloned(c) if c.cancelled => End::Aborted,
            _ => End::Failed,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Self::Cloned(c) => c.error.as_deref(),
            Self::Branches { .. } => None,
        }
    }
}

struct Session {
    dialog: CloneDialog,
    /// Whether the dialog was drawn in the last frame.
    /// What the settings held when the dialog opened.
    shown_destination: Option<String>,
    shown_submodules: bool,
    drawn: bool,
    /// The source and options of the clone that runs.
    cloning: Option<CloneOptions>,
    /// The clone succeeded: where it is, and whether it is bare. What is left is to say so
    /// once its window is closed.
    cloned: Option<(PathBuf, bool)>,
    /// The source whose branches are being read.
    listing: Option<String>,
    /// The URL of the open repository's remote, being read.
    suggestion: Option<Receiver<Option<String>>>,
    /// The frame until which the clipboard is waited for.
    clipboard_until: Option<u64>,
}

/// What the app has to do after [`CloneOps::poll`] or [`CloneOps::show`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// A repository was cloned here: remember it.
    pub(crate) cloned: Option<PathBuf>,
    /// Open this repository.
    pub(crate) open: Option<PathBuf>,
    /// "Keep dialog open" was changed in the process window.
    pub(crate) keep_dialog_open: Option<bool>,
}

/// The state of the clone action.
pub(crate) struct CloneOps {
    session: Option<Session>,
    runner: CommandRunner<Done>,
    config_dir: Option<ConfigDir>,
    prefs: ClonePrefs,
}

fn message(title: &'static str, text: impl AsRef<str>) -> Option<(&'static str, String, Icon)> {
    let text = redact_passwords(text.as_ref()).into_owned();
    Some((title, text, Icon::Warning))
}

fn wake(ctx: &Context) -> Wake {
    let ctx = ctx.clone();
    Arc::new(move || ctx.request_repaint_of(ViewportId::ROOT))
}

/// Whether `text` looks like something to clone (`PathUtil.CanBeGitURL`).
fn can_be_git_url(text: &str) -> bool {
    let url = text.split_once("://").is_some_and(|(scheme, rest)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            && !rest.is_empty()
            && !rest.contains(['?', '#'])
    });
    let lower = text.to_ascii_lowercase();
    let path = Path::new(text);
    !text.starts_with('-')
        && (url
            || lower.ends_with(".git")
            || lower.ends_with(".git/")
            || (path.is_absolute()
                && (path.join(".git").exists()
                    || (path.join("HEAD").is_file() && path.join("objects").is_dir()))))
}

/// The first word of the clipboard that can be a source (`TryExtractUrl`).
fn extract_url(text: &str) -> Option<&str> {
    text.split_whitespace()
        .take(100)
        .find(|word| can_be_git_url(word))
}

/// The URL of the remote of the checked-out branch, else of `origin` or the first remote: the
/// new repository is likely on the same server.
fn remote_url(runner: &GitRunner) -> Option<String> {
    let line = |args: &[&str]| {
        let out = runner.run(args).ok().filter(|o| o.success())?;
        let text = out.stdout_lossy().trim_end_matches('\n').to_owned();
        (!text.is_empty()).then_some(text)
    };
    let configured = line(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .and_then(|branch| line(&["config", "--get", &format!("branch.{branch}.remote")]));
    let remotes = list_remotes(runner).ok()?;
    let remote = configured
        .and_then(|name| remotes.iter().find(|r| r.name == name))
        .or_else(|| remotes.iter().find(|r| r.name == "origin"))
        .or_else(|| {
            remotes
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case("origin"))
        })
        .or_else(|| remotes.first())?;
    let url = if remote.push_url.is_empty() {
        &remote.fetch_url
    } else {
        &remote.push_url
    };
    (!url.is_empty()).then(|| url.clone())
}

/// Where git starts: the nearest folder of `destination` that exists. A relative source is
/// resolved against it.
fn start_folder(destination: &str) -> PathBuf {
    let destination = Path::new(destination);
    destination
        .ancestors()
        .find(|p| p.is_absolute() && p.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The command as the process window names it (it takes the passwords out).
fn command_line(options: &CloneOptions) -> String {
    let mut line = "git clone -v".to_owned();
    if options.bare {
        line += " --bare";
    }
    if options.recurse_submodules {
        line += " --recurse-submodules";
    }
    if let Some(depth) = options.depth {
        line += &format!(" --depth={depth}");
    }
    if options.single_branch == Some(false) {
        line += " --no-single-branch";
    }
    line += " --progress";
    match &options.branch {
        CloneBranch::Default => {}
        CloneBranch::NoCheckout => line += " --no-checkout",
        CloneBranch::Named(branch) => line += &format!(" --branch={branch}"),
    }
    format!(
        "{line} {} {}",
        options.source.to_string_lossy(),
        options.destination.display()
    )
}

fn run_clone(
    runner: &GitRunner,
    options: &CloneOptions,
    context: &RemoteContext,
    emit: &mut dyn FnMut(gitext_git::ProgressEvent),
) -> Cloned {
    let mut done = Cloned::default();
    let result = clone_repository(runner, options, context, emit).and_then(
        |CloneResult { result, partial }| {
            done.partial = partial;
            result
        },
    );
    match result {
        Ok(result) => done.success = result.success(),
        Err(GitError::Cancelled) => done.cancelled = true,
        Err(GitError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidInput => {
            done.error = Some(e.to_string());
        }
        Err(e) => done.error = Some(e.to_string()),
    }
    done
}

impl CloneOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        let prefs = config_dir
            .as_ref()
            .map_or_else(ClonePrefs::default, ClonePrefs::load);
        Self {
            session: None,
            runner: CommandRunner::new(),
            config_dir,
            prefs,
        }
    }

    /// Whether the dialog, its command or its question is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.runner.is_running()
    }

    /// The output of the clone in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        self.runner.log()
    }

    pub(crate) fn set_askpass(&mut self, program: PathBuf) {
        self.runner.askpass = Some(program);
    }

    /// Change what the dialog remembers and save the change.
    fn remember(&mut self, change: impl Fn(&mut ClonePrefs)) {
        remember(&mut self.prefs, self.config_dir.as_ref(), change);
    }

    pub(crate) fn prefs(&self) -> &ClonePrefs {
        &self.prefs
    }

    /// The settings the settings dialog saved.
    pub(crate) fn set_prefs(&mut self, prefs: ClonePrefs) {
        self.prefs = prefs;
    }

    /// Show the dialog. `repo` is the open repository, `recent` the recently opened ones.
    pub(crate) fn open(&mut self, ctx: &Context, repo: Option<&RepoView>, recent: &[PathBuf]) {
        if self.session.is_some() {
            return;
        }
        let parent = |path: &Path| path.parent().map(|p| p.display().to_string());
        let mut folders: Vec<String> = Vec::new();
        for folder in recent.iter().filter_map(|p| parent(p)) {
            if !folder.is_empty() && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        let destination = self
            .prefs
            .destination
            .clone()
            .or_else(|| repo.and_then(|r| parent(&r.work_tree())))
            .unwrap_or_default();
        let dialog = CloneDialog::new(
            self.prefs.sources.clone(),
            destination,
            folders,
            self.prefs.submodules,
        );
        let suggestion = repo.and_then(|repo| {
            let (tx, rx) = mpsc::channel();
            let runner = repo.info.runner();
            let wake = wake(ctx);
            std::thread::Builder::new()
                .name("git-clone-suggest".into())
                .spawn(move || {
                    let _ = tx.send(remote_url(&runner));
                    wake();
                })
                .ok()
                .map(|_| rx)
        });
        // The answer is a paste event, see `take_clipboard`.
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaste);
        ctx.request_repaint();
        self.session = Some(Session {
            dialog,
            shown_destination: self.prefs.destination.clone(),
            shown_submodules: self.prefs.submodules,
            drawn: false,
            cloning: None,
            cloned: None,
            listing: None,
            suggestion,
            clipboard_until: Some(ctx.cumulative_frame_nr() + CLIPBOARD_FRAMES),
        });
    }

    /// Take the clipboard the dialog asked for, if it is in this frame's input. Call it before
    /// anything is drawn.
    pub(crate) fn take_clipboard(&mut self, ctx: &Context) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(until) = session.clipboard_until else {
            return;
        };
        let pasted = ctx.input_mut(|i| {
            let at = i.events.iter().position(|e| matches!(e, Event::Paste(_)))?;
            match i.events.remove(at) {
                Event::Paste(text) => Some(text),
                _ => None,
            }
        });
        if let Some(text) = pasted {
            session.clipboard_until = None;
            if let Some(url) = extract_url(&text)
                && !session.dialog.source_edited
            {
                session.dialog.set_source(strip_password(url));
                // Over whatever the open repository suggests.
                session.suggestion = None;
            }
        } else if ctx.cumulative_frame_nr() > until {
            session.clipboard_until = None;
        }
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        if let Some(rx) = &session.suggestion
            && let Ok(url) = rx.try_recv()
        {
            session.suggestion = None;
            if let Some(url) = url
                && !session.dialog.source_edited
                && session.dialog.source().is_empty()
            {
                session.dialog.set_source(strip_password(&url));
            }
        }
        match self.runner.poll() {
            None => {}
            Some(Done::Branches { source, result }) => {
                session.listing = None;
                session.dialog.loading = false;
                match result {
                    Some(Ok(branches)) => session.dialog.set_branches(source, branches),
                    Some(Err(error)) => out.message = message("Clone", error),
                    None => {}
                }
            }
            Some(Done::Cloned(done)) => {
                let Some(options) = session.cloning.take() else {
                    return out;
                };
                if done.success {
                    let path = options.destination;
                    let source = options.source.to_string_lossy().into_owned();
                    let destination = session.dialog.destination().to_owned();
                    // As git names it, so that opening it does not list it a second time.
                    let listed = discover(&path).map_or_else(|_| path.clone(), |i| i.work_tree);
                    out.cloned = Some(listed);
                    session.cloned = Some((path, options.bare));
                    let destination = Some(destination);
                    let shown = session.shown_destination.clone();
                    self.remember(|p| {
                        p.add_source(&source);
                        keep_choice(&mut p.destination, destination.clone(), &shown);
                    });
                } else if let Some(partial) = done.partial {
                    let text = format!(
                        "A partial clone was left in {}. Delete it before you clone there again.",
                        partial.directory.display()
                    );
                    self.runner.note(&text);
                    session.dialog.note = Some((partial.directory, text));
                }
            }
        }
        out
    }

    /// Something else lies over the session: its windows appear anew afterwards.
    pub(crate) fn hidden(&mut self) {
        if let Some(session) = &mut self.session {
            session.drawn = false;
        }
        self.runner.hidden();
    }

    /// Stop every running command and wait for it.
    pub(crate) fn shutdown(&mut self) {
        self.session = None;
        self.runner.shutdown();
    }

    /// Draw the dialog, the process window, the password prompt and the question whether to
    /// open the clone. `keep_open` is "Keep dialog open" of the process window.
    pub(crate) fn show(&mut self, ctx: &Context, keep_open: bool) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        if session.cloned.is_some() {
            // GE's `CloseProcessDialog`: a successful command closes its window.
            if !keep_open && self.runner.window_succeeded() {
                self.runner.close_window();
            }
            if !self.runner.has_window()
                && let Some((path, true)) = &session.cloned
            {
                out.message = Some((
                    "Clone",
                    format!(
                        "The repository has been cloned successfully to {}.\n\nIt is a bare \
                         repository, which GitExtRust cannot open yet.",
                        path.display()
                    ),
                    Icon::Information,
                ));
                self.session = None;
                ctx.request_repaint();
                return out;
            }
        }
        if session
            .listing
            .as_ref()
            .is_some_and(|s| s != session.dialog.source())
        {
            self.runner.cancel();
            session.listing = None;
            session.dialog.loading = false;
        }
        if self.runner.has_prompt() {
            // The branch list would lie over the question.
            egui::Popup::close_all(ctx);
        }
        let question = session.cloned.is_some() && !self.runner.has_window();
        // What lies under another window takes no keys.
        let covered = self.runner.has_window() || self.runner.has_prompt() || question;
        let action = session.dialog.show(ctx, covered);
        // One new window per frame, the lowest first (see `RemoteOps::show`).
        let mut hold = !session.drawn;
        session.drawn = true;
        out.keep_dialog_open = self.runner.show_window(ctx, keep_open, false, &mut hold);
        let mut answer = None;
        if hold {
            ctx.request_repaint();
        } else if let Some((path, _)) = session.cloned.as_ref().filter(|_| question) {
            answer = dialogs::choose(
                ctx,
                "Open",
                &format!(
                    "The repository has been cloned successfully.\nDo you want to open the new \
                     repository \"{}\" now?",
                    path.display()
                ),
                Icon::Information,
                None,
                &[("Yes", true), ("No", true)],
                0,
            );
        } else {
            self.runner.show_prompt(ctx);
        }

        if let Some(answer) = answer {
            if answer == Some(0) {
                out.open = session.cloned.take().map(|(path, _)| path);
            }
            self.session = None;
            ctx.request_repaint();
            return out;
        }
        match action {
            DialogAction::Open => {}
            DialogAction::Close => {
                self.runner.cancel();
                self.session = None;
                ctx.request_repaint();
            }
            DialogAction::Submit => {
                self.submit(ctx, &mut out);
                ctx.request_repaint();
            }
            DialogAction::LoadBranches => {
                self.load_branches(ctx, &mut out);
                ctx.request_repaint();
            }
        }
        out
    }

    fn submit(&mut self, ctx: &Context, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let options = match session.dialog.options() {
            Ok(options) => options,
            Err(e) => {
                out.message = message("Clone Failed", e);
                return;
            }
        };
        let submodules = session.dialog.submodules;
        let shown_submodules = session.shown_submodules;
        // Gives up the listing of the branches.
        session.listing = None;
        session.dialog.loading = false;
        session.dialog.note = None;
        let runner = GitRunner::new(start_folder(session.dialog.destination()));
        let command = command_line(&options);
        let window = Window {
            title: "Clone".to_owned(),
            command,
            aborted_text: "Aborted",
        };
        session.cloning = Some(options.clone());
        let spawned = self.runner.start(
            "git-clone",
            Some(window),
            wake(ctx),
            move |context, emit| Done::Cloned(run_clone(&runner, &options, &context, emit)),
        );
        if let Err(e) = spawned {
            session.cloning = None;
            out.message = message("Clone Failed", e);
        }
        self.remember(|p| keep_choice(&mut p.submodules, submodules, &shown_submodules));
    }

    fn load_branches(&mut self, ctx: &Context, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let source = session.dialog.source().to_owned();
        let runner = GitRunner::new(start_folder(session.dialog.destination()));
        session.listing = Some(source.clone());
        session.dialog.loading = true;
        let spawned = self.runner.start(
            "git-clone-branches",
            None,
            wake(ctx),
            move |context, emit| {
                let result = match list_remote_branches(&runner, &source, &context, emit) {
                    Ok(branches) => Some(Ok(branches)),
                    Err(GitError::Cancelled) => None,
                    Err(GitError::Failed { stderr, .. }) => Some(Err(stderr)),
                    Err(e) => Some(Err(e.to_string())),
                };
                Done::Branches { source, result }
            },
        );
        if let Err(e) = spawned {
            session.listing = None;
            session.dialog.loading = false;
            out.message = message("Clone", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_gives_up_its_first_url() {
        for url in [
            "https://example.com/a/b",
            "ssh://git@example.com:22/a.git",
            "file:///srv/a",
            "git@example.com:a/b.git",
            "/srv/repos/a.git/",
        ] {
            assert_eq!(extract_url(url), Some(url), "{url}");
        }
        assert_eq!(
            extract_url("clone this:\n https://example.com/a now"),
            Some("https://example.com/a")
        );
        for text in [
            "",
            "hello world",
            "https://example.com/a?b=1",
            "https://",
            "git@example.com:a/b",
            "--upload-pack=x.git",
            "/definitely/not/there",
        ] {
            assert_eq!(extract_url(text), None, "{text}");
        }
    }
}
