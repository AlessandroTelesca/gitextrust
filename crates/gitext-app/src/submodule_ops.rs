//! The submodule actions: the "Submodules" window and what it, the toolbar, the side panel and
//! the file lists start. The main window reaches them through [`crate::manage`], the commit
//! window has its own.
//!
//! What runs git for long or may ask for a password has the process window; reset, stash and
//! pull of a submodule are the ones of the repository, pointed at the submodule.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use egui::{Context, Id};
use gitext_git::{
    AddSubmodule, GitError, ObjectId, RemoteContext, RemoteResult, ResetScope, SaveStash,
    SubmoduleUpdate, add_submodule, list_remote_branches, remove_submodule, sync_submodules,
    update_submodules,
};
use gitext_ui::Icon;

use crate::config::{ConfigDir, Prefs, remember};
use crate::desktop::{self, Launch};
use crate::dialogs;
use crate::discard_ops::{DiscardCommand, DiscardOps};
use crate::ops::Target;
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Window};
use crate::remote_ops::{self, RemoteCommand, RemoteOps};
use crate::stash_ops::{self, StashOps, StashRequest, error_text};
use crate::submodule_dialogs::{ManageRequest, ManageWindow};
use crate::submodule_tree::has_gitmodules;

/// What a menu, the toolbar, the side panel or a file list asks for. Work trees are absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubmoduleCommand {
    /// "Manage submodules...".
    Manage,
    UpdateAll,
    SynchronizeAll,
    /// `git submodule update --init --recursive` of `path` in `superproject`.
    Update {
        superproject: PathBuf,
        path: PathBuf,
    },
    /// "Reset", "Stash" and "Commit" of the submodule in this work tree.
    Reset(PathBuf),
    Stash(PathBuf),
    Commit(PathBuf),
    /// Show that project in this window, with `select` selected.
    Open {
        work_tree: PathBuf,
        select: Option<ObjectId>,
    },
    /// Show it in a new instance of the program.
    OpenNew(PathBuf),
}

/// What the owner has to do after a call of [`SubmoduleOps`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// Something changed: read the repository again.
    pub(crate) changed: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Open the commit dialog of this work tree.
    pub(crate) commit: Option<PathBuf>,
    /// Show this project instead of the one shown.
    pub(crate) open: Option<(PathBuf, Option<ObjectId>)>,
}

impl Outcome {
    fn tell(&mut self, title: &'static str, text: impl Into<String>) {
        self.message = Some((title, dialogs::sentence(&text.into()), Icon::Warning));
    }
}

/// The settings of the submodule actions (`submodules.txt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SubmodulePrefs {
    /// GE's `UpdateSubmodulesOnCheckout`: `None` asks.
    pub(crate) update_on_checkout: Option<bool>,
    /// GE's `StageInSuperprojectAfterCommit`.
    pub(crate) stage_in_superproject: bool,
}

impl Default for SubmodulePrefs {
    fn default() -> Self {
        Self {
            update_on_checkout: None,
            stage_in_superproject: true,
        }
    }
}

impl Prefs for SubmodulePrefs {
    const FILE: &'static str = "submodules.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            match line.trim() {
                "update_on_checkout=yes" => prefs.update_on_checkout = Some(true),
                "update_on_checkout=no" => prefs.update_on_checkout = Some(false),
                "stage_in_superproject=no" => prefs.stage_in_superproject = false,
                "stage_in_superproject=yes" => prefs.stage_in_superproject = true,
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<(&'static str, Vec<String>)> {
        let yes_no = |on: bool| if on { "yes" } else { "no" }.to_owned();
        vec![
            (
                "update_on_checkout",
                self.update_on_checkout.map(yes_no).into_iter().collect(),
            ),
            (
                "stage_in_superproject",
                vec![yes_no(self.stage_in_superproject)],
            ),
        ]
    }
}

/// What a window other than the main one asks of it.
#[derive(Clone, Debug)]
pub(crate) enum Ask {
    /// Open the commit dialog of this work tree.
    Commit(PathBuf),
    /// A submodule was staged in the superproject of this work tree, or why not.
    Staged(PathBuf, Option<String>),
    /// A second instance of the program did not come up.
    NotStarted(String),
}

fn asks_key() -> Id {
    Id::unique("submodule_asks")
}

/// Leave `ask` for the main window, which gets a frame for it.
pub(crate) fn ask(ctx: &Context, ask: Ask) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Ask>>(asks_key()).push(ask);
    });
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

pub(crate) fn take_asks(ctx: &Context) -> Vec<Ask> {
    ctx.data_mut(|d| d.remove_temp::<Vec<Ask>>(asks_key()))
        .unwrap_or_default()
}

/// GE's "Open with Git Extensions": a new instance on `dir`, started like every other program.
pub(crate) fn launch(ctx: &Context, dir: &Path) -> Result<(), String> {
    let program =
        gitext_git::askpass::current_program().ok_or(tr("this program's file cannot be found"))?;
    let launch = Launch {
        program,
        args: vec![dir.into()],
        dir: dir.to_owned(),
    };
    let asking = ctx.clone();
    let failed = Box::new(move |why| ask(&asking, Ask::NotStarted(why)));
    desktop::installed(ctx)
        .start(&launch, failed)
        .map_err(|e| trf("Cannot start {0}: {1}", &[&launch.program.display(), &e]))
}

/// Why `work_tree` cannot be opened or worked in.
pub(crate) fn missing(work_tree: &Path) -> Option<String> {
    let dir = work_tree.display();
    if !work_tree.is_dir() {
        Some(trf(
            "The directory \"{0}\" does not exist. Update the submodule first.",
            &[&dir],
        ))
    } else if work_tree.join(".git").symlink_metadata().is_err() {
        // git would take the superproject for it.
        Some(trf(
            "The submodule in \"{0}\" is not initialised. Update it first.",
            &[&dir],
        ))
    } else {
        None
    }
}

/// What a command made.
pub(crate) enum Done {
    Ran {
        add: bool,
        success: bool,
        cancelled: bool,
        error: Option<String>,
    },
    Removed(Result<(), String>),
    /// The branches of the source of the "Add submodule" dialog; `None` if aborted.
    Branches(String, Option<Result<Vec<String>, String>>),
}

impl CommandResult for Done {
    fn end(&self) -> End {
        match self {
            Self::Ran { success: true, .. } | Self::Removed(Ok(())) => End::Succeeded,
            Self::Ran {
                cancelled: true, ..
            }
            | Self::Branches(_, None) => End::Aborted,
            Self::Branches(_, Some(Ok(_))) => End::Succeeded,
            _ => End::Failed,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Self::Ran { error, .. } => error.as_deref(),
            _ => None,
        }
    }
}

fn ran(add: bool, result: Result<RemoteResult, GitError>) -> Done {
    let (success, cancelled, error) = match result {
        Ok(result) => (result.success(), false, None),
        Err(GitError::Cancelled) => (false, true, None),
        Err(e) => (false, false, Some(error_text(e))),
    };
    Done::Ran {
        add,
        success,
        cancelled,
        error,
    }
}

/// The question after a checkout or a pull.
struct AskUpdate {
    target: Target,
    remember: bool,
    /// The box is on screen: until then nothing waits for it.
    shown: bool,
    /// The setting says to update without asking, once nothing else is in the way.
    unasked: bool,
}

pub(crate) struct SubmoduleOps {
    config_dir: Option<ConfigDir>,
    pub(crate) runner: CommandRunner<Done>,
    /// The work tree of the repository that what follows belongs to.
    owner: Option<PathBuf>,
    target: Option<Target>,
    window: Option<Box<ManageWindow>>,
    discard: DiscardOps,
    stash: StashOps,
    pub(crate) pull: RemoteOps,
    ask: Option<AskUpdate>,
}

impl SubmoduleOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        Self {
            runner: CommandRunner::new(),
            owner: None,
            target: None,
            window: None,
            discard: DiscardOps::new(config_dir.clone()),
            stash: StashOps::new(config_dir.clone()),
            pull: RemoteOps::new(config_dir.clone()),
            ask: None,
            config_dir,
        }
    }

    pub(crate) fn set_askpass(&mut self, program: PathBuf) {
        self.pull.runner.askpass = Some(program.clone());
        self.runner.askpass = Some(program);
    }

    pub(crate) fn prefs(&self) -> SubmodulePrefs {
        self.config_dir
            .as_ref()
            .map_or_else(SubmodulePrefs::default, SubmodulePrefs::load)
    }

    /// Whether a window, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.window.is_some()
            || self.runner.has_window()
            || self.runner.is_running()
            || self.discard.is_active()
            || self.stash.is_active()
            || self.pull.is_active()
            || self.ask.as_ref().is_some_and(|a| a.shown)
    }

    /// Whether git is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.runner.is_running()
            || self.window.as_ref().is_some_and(|w| w.is_loading())
            || self.discard.is_busy()
            || self.stash.is_busy()
            || self.pull.is_busy()
    }

    /// The output of the command in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        self.runner.log().or_else(|| self.pull.log())
    }

    /// Stop every running command and wait for it.
    pub(crate) fn shutdown(&mut self) {
        self.runner.shutdown();
        self.pull.shutdown();
    }

    /// Something else lies over the windows: they appear anew afterwards.
    pub(crate) fn hidden(&mut self) {
        self.runner.hidden();
        self.pull.hidden();
    }

    /// Drop what belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if self.owner.is_none() || self.owner.as_deref() == work_tree {
            return;
        }
        self.owner = None;
        self.target = None;
        self.window = None;
        self.ask = None;
        self.runner.cancel();
        self.runner.close_window();
        self.discard.retain(None);
        self.stash.retain(None);
        self.pull.retain(None);
    }

    /// Carry out `command`; `target` is the repository it was asked in.
    pub(crate) fn run(
        &mut self,
        ctx: &Context,
        target: Target,
        command: SubmoduleCommand,
    ) -> Outcome {
        let mut out = Outcome::default();
        // The work tree of a submodule, to work in.
        let inside = |work_tree: &Path| Target {
            runner: target.runner.in_dir(work_tree),
            work_tree: work_tree.to_owned(),
            wake: target.wake.clone(),
        };
        match &command {
            SubmoduleCommand::Reset(dir)
            | SubmoduleCommand::Stash(dir)
            | SubmoduleCommand::Commit(dir)
            | SubmoduleCommand::Open { work_tree: dir, .. }
            | SubmoduleCommand::OpenNew(dir) => {
                if let Some(why) = missing(dir) {
                    out.message = Some((tr("Submodules"), why, Icon::Warning));
                    return out;
                }
            }
            _ => {}
        }
        match command {
            SubmoduleCommand::Commit(dir) => out.commit = Some(dir),
            SubmoduleCommand::Open { work_tree, select } => out.open = Some((work_tree, select)),
            SubmoduleCommand::OpenNew(dir) => {
                if let Err(e) = launch(ctx, &dir) {
                    out.tell(tr("Submodules"), e);
                }
            }
            _ if self.is_active() => {}
            command => {
                self.owner = Some(target.work_tree.clone());
                self.target = Some(target.clone());
                match command {
                    SubmoduleCommand::Manage => {
                        self.window = Some(Box::new(ManageWindow::new(
                            &target,
                            self.config_dir.as_ref(),
                        )));
                    }
                    SubmoduleCommand::UpdateAll => self.update(&target, Vec::new(), &mut out),
                    SubmoduleCommand::SynchronizeAll => self.sync(&target, Vec::new(), &mut out),
                    SubmoduleCommand::Update { superproject, path } => {
                        self.update(&inside(&superproject), vec![path], &mut out);
                    }
                    SubmoduleCommand::Reset(dir) => {
                        let scope = DiscardCommand::Reset(ResetScope::All);
                        let done = self.discard.run(inside(&dir), scope);
                        after_discard(done, &mut out);
                    }
                    SubmoduleCommand::Stash(dir) => {
                        let request = StashRequest::Save(SaveStash {
                            include_untracked: self.stash.reload_prefs().include_untracked,
                            ..SaveStash::default()
                        });
                        let sub = inside(&dir);
                        let done = self.stash.run(sub.runner, sub.work_tree, sub.wake, request);
                        after_stash(done, &mut out);
                    }
                    SubmoduleCommand::Commit(_)
                    | SubmoduleCommand::Open { .. }
                    | SubmoduleCommand::OpenNew(_) => {}
                }
            }
        }
        ctx.request_repaint();
        out
    }

    /// The repository was checked out or pulled: update its submodules, ask, or leave them.
    pub(crate) fn after_checkout(&mut self, target: Target) -> Outcome {
        let out = Outcome::default();
        if !has_gitmodules(&target.work_tree) || self.runner.is_running() {
            return out;
        }
        self.owner = Some(target.work_tree.clone());
        self.target = Some(target.clone());
        let choice = self.prefs().update_on_checkout;
        if choice != Some(false) {
            (target.wake)();
            self.ask = Some(AskUpdate {
                target,
                remember: false,
                shown: false,
                unasked: choice == Some(true),
            });
        }
        out
    }

    fn start(
        &mut self,
        target: &Target,
        title: &str,
        command: String,
        job: impl FnOnce(
            &gitext_git::GitRunner,
            RemoteContext,
            &mut dyn FnMut(gitext_git::ProgressEvent),
        ) -> Done
        + Send
        + 'static,
        out: &mut Outcome,
    ) {
        let window = Window {
            title: title.to_owned(),
            command,
            aborted_text: tr("Aborted"),
        };
        let runner = target.runner.clone();
        let started = self.runner.start(
            "git-submodule",
            Some(window),
            target.wake.clone(),
            move |context, emit| job(&runner, context, emit),
        );
        if let Err(e) = started {
            out.tell(tr("Submodules"), e);
        }
    }

    fn update(&mut self, target: &Target, paths: Vec<PathBuf>, out: &mut Outcome) {
        let command = command_line("git submodule update --init --recursive", &paths);
        let title = tr("Update submodules");
        self.start(
            target,
            title,
            command,
            move |runner, context, emit| {
                let options = SubmoduleUpdate {
                    paths,
                    ..SubmoduleUpdate::default()
                };
                ran(false, update_submodules(runner, &options, &context, emit))
            },
            out,
        );
    }

    fn sync(&mut self, target: &Target, paths: Vec<PathBuf>, out: &mut Outcome) {
        let command = command_line("git submodule sync", &paths);
        let title = tr("Synchronize submodules");
        self.start(
            target,
            title,
            command,
            move |runner, context, emit| {
                // As GE: not recursive.
                ran(
                    false,
                    sync_submodules(runner, &paths, false, &context, emit),
                )
            },
            out,
        );
    }

    fn add(&mut self, target: &Target, options: AddSubmodule, out: &mut Outcome) {
        let url = options.url.to_string_lossy();
        let command = format!(
            "git submodule add {}{} -- {} {}",
            if options.force { "-f " } else { "" },
            options
                .branch
                .as_ref()
                .map(|b| format!("-b {b}"))
                .unwrap_or_default(),
            gitext_git::redact_passwords(&url),
            options.path.display()
        );
        self.start(
            target,
            tr("Add submodule"),
            command,
            move |runner, context, emit| ran(true, add_submodule(runner, &options, &context, emit)),
            out,
        );
    }

    fn remove(&mut self, target: &Target, path: PathBuf, out: &mut Outcome) {
        let runner = target.runner.clone();
        let started = self.runner.start(
            "git-submodule-remove",
            None,
            target.wake.clone(),
            move |_, _| Done::Removed(remove_submodule(&runner, &path).map_err(error_text)),
        );
        if let Err(e) = started {
            out.tell(tr("Remove submodule"), e);
        }
    }

    fn load_branches(&mut self, target: &Target, source: String, out: &mut Outcome) {
        let runner = target.runner.clone();
        let started = self.runner.start(
            "git-submodule-branches",
            None,
            target.wake.clone(),
            move |context, emit| {
                let listed = match list_remote_branches(&runner, &source, &context, emit) {
                    Ok(branches) => Some(Ok(branches)),
                    Err(GitError::Cancelled) => None,
                    Err(e) => Some(Err(error_text(e))),
                };
                Done::Branches(source, listed)
            },
        );
        if let Err(e) = started {
            out.tell(tr("Add submodule"), e);
        }
    }

    /// Take over finished background work.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        if let Some(window) = &mut self.window {
            window.poll();
        }
        if let Some(done) = self.runner.poll() {
            match done {
                Done::Ran { add, success, .. } => {
                    out.changed = true;
                    if let Some(window) = &mut self.window {
                        if add && success {
                            window.added();
                        }
                        if let Some(target) = &self.target {
                            window.read(target);
                        }
                    }
                }
                Done::Removed(result) => {
                    out.changed = true;
                    if let Err(e) = result {
                        out.tell(tr("Remove submodule"), e);
                    }
                    if let (Some(window), Some(target)) = (&mut self.window, &self.target) {
                        window.read(target);
                    }
                }
                Done::Branches(source, listed) => {
                    let branches = match listed {
                        Some(Ok(branches)) => branches,
                        Some(Err(e)) => {
                            out.tell(tr("Add submodule"), e);
                            Vec::new()
                        }
                        None => Vec::new(),
                    };
                    if let Some(window) = &mut self.window {
                        window.set_branches(source, branches);
                    }
                }
            }
        }
        let done = self.discard.poll();
        after_discard(done, &mut out);
        let done = self.stash.poll();
        after_stash(done, &mut out);
        let done = self.pull.poll();
        self.after_pull(done, &mut out);
        out
    }

    fn after_pull(&mut self, done: remote_ops::Outcome, out: &mut Outcome) {
        if done.reload {
            out.changed = true;
            if let (Some(window), Some(target)) = (&mut self.window, &self.target) {
                window.read(target);
            }
        }
        if done.message.is_some() {
            out.message = done.message;
        }
        if done.resolve {
            out.tell(
                tr("Submodules"),
                tr("The pull left conflicts in the submodule. Open it to solve them."),
            );
        }
    }

    /// Draw the windows. `keep_open` is "Keep dialog open" of the process window, and the
    /// second value the new one if its box was clicked. The question after a checkout waits
    /// until the owner is `free`.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        keep_open: bool,
        free: bool,
    ) -> (Outcome, Option<bool>) {
        let mut out = Outcome::default();
        let covered = self.runner.has_window()
            || self.discard.is_active()
            || self.stash.is_active()
            || self.pull.is_active();
        let mut hold = false;
        let mut request = None;
        if let Some(window) = &mut self.window {
            let busy = self.runner.is_running();
            request = window.show(ctx, covered, busy, &mut hold);
        }
        let keep = self.runner.show_window(ctx, keep_open, false, &mut hold);
        if !keep.unwrap_or(keep_open) && self.runner.window_succeeded() {
            self.runner.close_window();
            ctx.request_repaint();
        }
        let done = self.discard.show(ctx);
        after_discard(done, &mut out);
        let done = self.stash.show(ctx);
        after_stash(done, &mut out);
        let done = self.pull.show(ctx);
        self.after_pull(done, &mut out);
        self.show_question(ctx, free, &mut out);
        if hold {
            ctx.request_repaint();
        } else {
            self.runner.show_prompt(ctx);
        }
        if let Some(request) = request {
            self.submit(ctx, request, &mut out);
            ctx.request_repaint();
        }
        (out, keep)
    }

    fn show_question(&mut self, ctx: &Context, free: bool, out: &mut Outcome) {
        let Some(ask) = &mut self.ask else {
            return;
        };
        if !ask.shown && !free {
            return;
        }
        if ask.unasked {
            if let Some(ask) = self.ask.take() {
                self.update(&ask.target, Vec::new(), out);
                ctx.request_repaint();
            }
            return;
        }
        ask.shown = true;
        let answer = dialogs::choose(
            ctx,
            tr("Update submodules"),
            tr(
                "Update submodules on checkout?\n\nSince this repository has submodules, it's \
             necessary to update them on every checkout.\n\nThis will just checkout on the \
             submodule the commit determined by the superproject.",
            ),
            Icon::Information,
            Some((tr("Remember choice"), &mut ask.remember)),
            &[(tr("Yes"), true), (tr("No"), true)],
            0,
        );
        let Some(answer) = answer else {
            return;
        };
        let Some(ask) = self.ask.take() else {
            return;
        };
        // Closing the box is not an answer to remember.
        if let Some(index) = answer {
            if ask.remember {
                let mut prefs = self.prefs();
                let choice = Some(index == 0);
                remember(&mut prefs, self.config_dir.as_ref(), |p| {
                    p.update_on_checkout = choice;
                });
            }
            if index == 0 {
                self.update(&ask.target, Vec::new(), out);
            }
        }
        ctx.request_repaint();
    }

    fn submit(&mut self, ctx: &Context, request: ManageRequest, out: &mut Outcome) {
        let Some(target) = self.target.clone() else {
            return;
        };
        match request {
            ManageRequest::Close => {
                self.window = None;
                // A listing of branches for the dialog that goes with it.
                if !self.runner.has_window() {
                    self.runner.cancel();
                }
            }
            ManageRequest::Add(options) => self.add(&target, options, out),
            ManageRequest::Update(path) => self.update(&target, vec![path], out),
            ManageRequest::Synchronize(path) => self.sync(&target, vec![path], out),
            ManageRequest::Remove(path) => self.remove(&target, path, out),
            ManageRequest::Branches(source) => self.load_branches(&target, source, out),
            ManageRequest::Pull(path) => {
                let work_tree = target.work_tree.join(path);
                if let Some(why) = missing(&work_tree) {
                    out.message = Some((tr("Pull"), why, Icon::Warning));
                    return;
                }
                self.pull.reload_prefs();
                let runner = target.runner.in_dir(&work_tree);
                let done = self.pull.run_on(
                    runner,
                    work_tree,
                    target.wake.clone(),
                    RemoteCommand::PullDialog,
                );
                self.after_pull(done, out);
                ctx.request_repaint();
            }
        }
    }
}

/// `command` with the paths it is limited to.
fn command_line(command: &str, paths: &[PathBuf]) -> String {
    let mut line = command.to_owned();
    if !paths.is_empty() {
        line += " --";
    }
    for path in paths {
        line += " ";
        line += &path.display().to_string();
    }
    line
}

fn after_discard(done: crate::discard_ops::Outcome, out: &mut Outcome) {
    out.changed |= done.changed;
    if done.message.is_some() {
        out.message = done.message;
    }
}

fn after_stash(done: stash_ops::Outcome, out: &mut Outcome) {
    out.changed |= done.finished.is_some();
    if done.message.is_some() {
        out.message = done.message;
    }
}
