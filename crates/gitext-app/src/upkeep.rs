//! The Repository menu's look after the repository: the editors of git's files, adding to the
//! ignore files, the sparse working copy, "Git maintenance" and "Repository settings". One of
//! them at a time, on the repository shown; the windows are in `file_editor`, `ignore_dialog`,
//! `sparse_window` and `lost_objects`, the git work in `gitext-git`.

use gitext_i18n::{tr, trf};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use egui::{Context, ViewportId};
use gitext_git::{
    GitRunner, GitTextFile, IndexLock, LostObject, LostOptions, ProgressEvent, RemoteContext,
    RemoteResult, SparseChange, SparseCheckout, delete_index_lock, delete_lost_found_tags, gc,
    index_locks, lost_objects, prune_lost_objects, save_lost_objects, save_sparse_checkout,
    tag_lost_objects,
};
use gitext_ui::Icon;

use crate::branch_ops::BranchCommand;
use crate::dialogs;
use crate::file_editor::{Edited, FileEditor};
use crate::ignore_dialog::{IgnoreDialog, ignore_patterns};
use crate::lost_objects::{LostRequest, LostWindow};
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Wake, Window};
use crate::repo::RepoView;
use crate::sparse_window::{SparseOutcome, SparseWindow};
use crate::tag_ops::TagCommand;
use crate::{Action, Dialog, GitExtApp};

/// What is asked for.
#[derive(Clone, Debug)]
pub(crate) enum UpkeepCommand {
    Edit(Edited),
    /// "Add file to .gitignore" (or to the exclude file): the file of the work tree.
    AddToIgnore(GitTextFile, PathBuf),
    Sparse,
    /// "Compress git database".
    Compress,
    LostObjects,
    DeleteIndexLock,
    RepositorySettings,
}

impl UpkeepCommand {
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            UpkeepCommand::Edit(Edited::File(file)) => *file != GitTextFile::InfoExclude,
            UpkeepCommand::Edit(Edited::Config)
            | UpkeepCommand::Compress
            | UpkeepCommand::LostObjects
            | UpkeepCommand::RepositorySettings => false,
            UpkeepCommand::AddToIgnore(..)
            | UpkeepCommand::Sparse
            | UpkeepCommand::DeleteIndexLock => true,
        }
    }
}

/// What the owner has to do after a call.
#[derive(Default)]
pub(crate) struct Outcome {
    /// Refs or what the history shows changed: read the repository again.
    pub(crate) reload: bool,
    /// The work tree's status changed.
    pub(crate) refresh: bool,
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// A dialog of the main window to open over the lost objects, which wait for it.
    pub(crate) hand_over: Option<Action>,
}

/// What a command made.
enum Made {
    Compressed,
    Sparse(Result<(), String>),
    Listed(Result<Vec<LostObject>, String>),
    /// Saved, pruned or tags deleted: list again.
    Removed(Result<(), String>),
    Tagged(Result<usize, String>),
    Locks(Result<Vec<IndexLock>, String>),
}

struct Done {
    end: End,
    error: Option<String>,
    made: Made,
}

impl CommandResult for Done {
    fn end(&self) -> End {
        self.end
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// How git's run of `result` ended.
fn ran(
    context: &RemoteContext,
    result: &gitext_git::Result<RemoteResult>,
) -> (End, Option<String>) {
    let end = match result {
        _ if context.cancel.is_cancelled() => End::Aborted,
        Ok(result) if result.success() => End::Succeeded,
        _ => End::Failed,
    };
    (end, result.as_ref().err().map(ToString::to_string))
}

/// The end of a command without a window of its own.
fn quiet<T>(result: Result<T, String>, made: impl FnOnce(Result<T, String>) -> Made) -> Done {
    let end = if result.is_ok() {
        End::Succeeded
    } else {
        End::Failed
    };
    Done {
        end,
        error: None,
        made: made(result),
    }
}

enum View {
    Editor(Box<FileEditor>),
    Ignore(Box<IgnoreDialog>),
    Sparse(Box<SparseWindow>),
    Lost(Box<LostWindow>),
    /// The index.lock files that are still to be asked about.
    Locks(VecDeque<IndexLock>),
    /// Only the process window of a command, or nothing yet.
    Process,
}

struct Session {
    /// The repository it is about.
    root: PathBuf,
    git: GitRunner,
    wake: Wake,
    view: View,
    /// The main window's tag or branch dialog is open over the lost objects, which are hidden.
    handed_over: bool,
    /// The window of `view` was drawn in the last frame.
    drawn: bool,
    /// List the lost objects again, once their window is there.
    stale: bool,
}

pub(crate) struct Upkeep {
    session: Option<Session>,
    runner: CommandRunner<Done>,
}

impl Default for Upkeep {
    fn default() -> Self {
        Self {
            session: None,
            runner: CommandRunner::new(),
        }
    }
}

type Job = Box<dyn FnOnce(RemoteContext, &mut dyn FnMut(ProgressEvent)) -> Done + Send>;

fn lost_title(command: &str) -> Window {
    Window {
        title: tr("Verify database").to_owned(),
        command: command.to_owned(),
        aborted_text: tr("Aborted."),
    }
}

impl Upkeep {
    /// Whether a window, a question or a command of these is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.as_ref().is_some_and(|s| !s.handed_over)
    }

    /// What an open editor holds that has not been saved.
    pub(crate) fn unsaved(&self) -> Option<&'static str> {
        match &self.session.as_ref()?.view {
            View::Editor(editor) => editor.unsaved(),
            View::Sparse(window) => window.dirty().then_some(tr("Sparse Working Copy")),
            _ => None,
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.runner.is_running()
    }

    pub(crate) fn log(&self) -> Option<&str> {
        self.runner.log()
    }

    pub(crate) fn set_askpass(&mut self, program: PathBuf) {
        self.runner.askpass = Some(program);
    }

    pub(crate) fn shutdown(&mut self) {
        self.runner.shutdown();
    }

    pub(crate) fn hidden(&mut self) {
        self.runner.hidden();
        if let Some(session) = &mut self.session {
            session.drawn = false;
        }
    }

    /// Drop a session that belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, root: Option<&Path>) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| Some(s.root.as_path()) != root)
        {
            self.runner.cancel();
            self.session = None;
        }
    }

    /// The dialog the lost objects were waiting for is gone.
    pub(crate) fn take_back(&mut self) {
        if let Some(session) = &mut self.session
            && session.handed_over
        {
            session.handed_over = false;
            session.drawn = false;
            session.stale = true;
            (session.wake)();
        }
    }

    fn start(&mut self, name: &str, window: Option<Window>, job: Job, out: &mut Outcome) {
        let Some(session) = &self.session else { return };
        let wake = Arc::clone(&session.wake);
        if let Err(e) = self.runner.start(name, window, wake, job) {
            out.message = Some((tr("Git Extensions"), e, Icon::Warning));
            self.session = None;
        }
    }

    /// Start on the repository `repo`; ignored while something else of these is open.
    fn run(&mut self, ctx: &Context, repo: &RepoView, command: UpkeepCommand) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        let git = repo.info.runner();
        let wake_ctx = ctx.clone();
        let wake: Wake = Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT));
        let view = match &command {
            &UpkeepCommand::Edit(what) => FileEditor::open(git.clone(), what, repo.is_bare())
                .map(|e| View::Editor(Box::new(e)))
                .map_err(|e| (tr("Cannot open"), e)),
            &UpkeepCommand::AddToIgnore(file, ref path) => {
                ignore_patterns(std::slice::from_ref(path))
                    .map(|patterns| {
                        let dialog = IgnoreDialog::new(git.clone(), file, patterns);
                        View::Ignore(Box::new(dialog))
                    })
                    .map_err(|e| (tr("Error"), e))
            }
            UpkeepCommand::Sparse => SparseWindow::open(git.clone())
                .map(|w| View::Sparse(Box::new(w)))
                .map_err(|e| (tr("Sparse Working Copy"), e)),
            UpkeepCommand::LostObjects => {
                let folder = repo.info.work_tree.clone().unwrap_or_else(|| {
                    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
                });
                Ok(View::Lost(Box::new(LostWindow::new(git.clone(), folder))))
            }
            UpkeepCommand::Compress | UpkeepCommand::DeleteIndexLock => Ok(View::Process),
            // The settings dialog is the application's.
            UpkeepCommand::RepositorySettings => return out,
        };
        let view = match view {
            Ok(view) => view,
            Err((title, text)) => {
                out.message = Some((title, text, Icon::Warning));
                return out;
            }
        };
        self.session = Some(Session {
            root: repo.root(),
            git: git.clone(),
            wake,
            view,
            handed_over: false,
            drawn: false,
            stale: false,
        });
        match command {
            UpkeepCommand::Compress => {
                let window = Window {
                    title: tr("Compress git database").to_owned(),
                    command: "git gc".to_owned(),
                    aborted_text: tr("Aborted."),
                };
                let job: Job = Box::new(move |context, on_event| {
                    let result = gc(&git, &context, on_event);
                    let (end, error) = ran(&context, &result);
                    Done {
                        end,
                        error,
                        made: Made::Compressed,
                    }
                });
                self.start("git-gc", Some(window), job, &mut out);
            }
            UpkeepCommand::LostObjects => self.list(LostOptions::default(), &mut out),
            UpkeepCommand::DeleteIndexLock => {
                let job: Job = Box::new(move |_, _| {
                    let locks = index_locks(&git, true).map_err(|e| e.to_string());
                    quiet(locks, Made::Locks)
                });
                self.start("git-index-lock", None, job, &mut out);
            }
            _ => {}
        }
        out
    }

    /// Run fsck for the lost objects.
    fn list(&mut self, options: LostOptions, out: &mut Outcome) {
        let Some(session) = &self.session else { return };
        let git = session.git.clone();
        let mut command = "git fsck --no-progress".to_owned();
        for (on, flag) in [
            (options.unreachable, " --unreachable"),
            (options.full, " --full"),
            (options.no_reflogs, " --no-reflogs"),
        ] {
            if on {
                command.push_str(flag);
            }
        }
        let job: Job = Box::new(move |context, on_event| {
            let found = lost_objects(&git, options, &context, on_event);
            let result = found
                .as_ref()
                .map(|f| f.result.clone())
                .map_err(|e| e.to_string());
            let end = match &result {
                _ if context.cancel.is_cancelled() => End::Aborted,
                Ok(result) if result.success() => End::Succeeded,
                _ => End::Failed,
            };
            Done {
                end,
                error: result.err(),
                made: Made::Listed(found.map(|f| f.objects).map_err(|e| e.to_string())),
            }
        });
        self.start("git-fsck", Some(lost_title(&command)), job, out);
    }

    fn save(&mut self, current: SparseCheckout, change: SparseChange, out: &mut Outcome) {
        let Some(session) = &self.session else { return };
        let git = session.git.clone();
        let window = change.refresh.then(|| Window {
            title: tr("Sparse Working Copy").to_owned(),
            command: "git sparse-checkout reapply".to_owned(),
            aborted_text: tr("Aborted."),
        });
        let job: Job = Box::new(move |context, on_event| {
            let result = save_sparse_checkout(&git, &current, &change, &context, on_event);
            let (end, error) = ran(&context, &result);
            Done {
                end,
                error,
                made: Made::Sparse(result.map(drop).map_err(|e| e.to_string())),
            }
        });
        self.start("git-sparse", window, job, out);
    }

    fn request(&mut self, request: LostRequest, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let git = session.git.clone();
        match request {
            LostRequest::Reload(options) => self.list(options, out),
            LostRequest::Close => session.view = View::Process,
            LostRequest::CreateTag(id) => {
                session.handed_over = true;
                let target = Some(id);
                out.hand_over = Some(Action::Tag(TagCommand::Create { target }));
            }
            LostRequest::CreateBranch(id) => {
                session.handed_over = true;
                let start = Some(id);
                out.hand_over = Some(Action::Branch(BranchCommand::Create { start }));
            }
            LostRequest::Recover(objects) => {
                let job: Job = Box::new(move |_, _| {
                    let chosen: Vec<&LostObject> = objects.iter().collect();
                    let made = tag_lost_objects(&git, &chosen).map(|names| names.len());
                    quiet(made.map_err(|e| e.to_string()), Made::Tagged)
                });
                self.start("git-tag-lost", None, job, out);
            }
            LostRequest::DeleteTags => {
                let job: Job = Box::new(move |_, _| {
                    let deleted = delete_lost_found_tags(&git).map(drop);
                    quiet(deleted.map_err(|e| e.to_string()), Made::Removed)
                });
                self.start("git-tag-lost", None, job, out);
            }
            LostRequest::SaveObjects => {
                let job: Job = Box::new(move |context, on_event| {
                    let saved = save_lost_objects(&git, &context, on_event).map(|s| s.0);
                    let (end, error) = ran(&context, &saved);
                    Done {
                        end,
                        error,
                        made: Made::Removed(Ok(())),
                    }
                });
                let window = lost_title("git fsck --lost-found --no-progress");
                self.start("git-fsck", Some(window), job, out);
            }
            LostRequest::Prune => {
                let job: Job = Box::new(move |context, on_event| {
                    let pruned = prune_lost_objects(&git, &context, on_event);
                    let (end, error) = ran(&context, &pruned);
                    Done {
                        end,
                        error,
                        made: Made::Removed(Ok(())),
                    }
                });
                self.start("git-prune", Some(lost_title("git prune")), job, out);
            }
        }
    }

    /// Take over what a command made.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        let Some(done) = self.runner.poll() else {
            return out;
        };
        let Some(session) = &mut self.session else {
            return out;
        };
        let aborted = done.end == End::Aborted;
        let warning = |title, text| Some((title, text, Icon::Warning));
        match done.made {
            Made::Compressed => out.reload = true,
            Made::Sparse(result) => {
                out.refresh = true;
                match (result, &mut session.view) {
                    // What could not be saved stays in the window.
                    (Err(e), View::Sparse(window)) => window.error = Some(e),
                    _ => session.view = View::Process,
                }
            }
            Made::Listed(found) => match (found, &mut session.view) {
                // As GE: aborting the listing closes the window.
                _ if aborted => session.view = View::Process,
                (Ok(objects), View::Lost(window)) => window.set_objects(objects),
                (Err(e), View::Lost(window)) => window.failed = Some(e),
                _ => {}
            },
            Made::Removed(result) => {
                out.reload = true;
                session.stale = true;
                if let Err(e) = result {
                    out.message = warning(tr("Verify database"), e);
                }
            }
            Made::Tagged(made) => {
                out.reload = true;
                // What has a tag now is not lost any more.
                session.stale = true;
                if let View::Lost(window) = &mut session.view {
                    window.tagged(made);
                }
            }
            Made::Locks(Ok(locks)) if !locks.is_empty() => {
                session.view = View::Locks(locks.into());
            }
            Made::Locks(found) => {
                self.session = None;
                out.message = match found {
                    Ok(_) => Some((
                        tr("Delete index.lock"),
                        tr("There is no index.lock file to delete.").to_owned(),
                        Icon::Information,
                    )),
                    Err(e) => warning(tr("Delete index.lock"), e),
                };
            }
        }
        out
    }

    /// Draw the window and the process window of its command. Returns what follows, and the new
    /// value of "Keep dialog open" if the box was clicked.
    pub(crate) fn show(&mut self, ctx: &Context, keep_open: bool) -> (Outcome, Option<bool>) {
        let mut out = Outcome::default();
        let covered = self.runner.has_window();
        let running = self.runner.is_running();
        let Some(session) = &mut self.session else {
            return (out, None);
        };
        if session.handed_over {
            return (out, None);
        }
        let mut request = None;
        let mut save = None;
        let mut hold = false;
        // A window that was not there yet waits for the process window to go, or it would lie
        // over it.
        let show = session.drawn || !covered;
        match &mut session.view {
            View::Editor(editor) => {
                let did = editor.show(ctx);
                if did.saved {
                    out.reload = true;
                }
                if did.close {
                    session.view = View::Process;
                }
            }
            View::Ignore(dialog) => {
                if let Some(added) = dialog.show(ctx) {
                    out.refresh |= added;
                    session.view = View::Process;
                }
            }
            // Hidden while it is being saved and while the output of that is up.
            View::Sparse(window) if !running && !covered => match window.show(ctx) {
                SparseOutcome::Open => {}
                SparseOutcome::Close => session.view = View::Process,
                SparseOutcome::Save(current, change) => save = Some((current, change)),
            },
            View::Lost(window) if show => {
                hold = !session.drawn;
                session.drawn = true;
                if session.stale && !running && !covered && !hold && !window.is_asking() {
                    session.stale = false;
                    request = Some(LostRequest::Reload(window.options));
                }
                let asked = window.show(ctx);
                request = asked.or(request);
                if hold {
                    ctx.request_repaint();
                }
            }
            View::Locks(locks) => {
                if let Some(lock) = locks.front()
                    && let Some(answer) = ask_about(ctx, lock)
                {
                    if answer {
                        delete(lock, &mut out);
                    }
                    locks.pop_front();
                    ctx.request_repaint();
                }
                if locks.is_empty() {
                    session.view = View::Process;
                }
            }
            View::Sparse(_) | View::Lost(_) | View::Process => {}
        }
        if let Some((current, change)) = save {
            self.save(current, change, &mut out);
        }
        if let Some(request) = request {
            self.request(request, &mut out);
            ctx.request_repaint();
        }
        let keep = self.runner.show_window(ctx, keep_open, false, &mut hold);
        if hold {
            ctx.request_repaint();
        } else {
            self.runner.show_prompt(ctx);
        }
        if !keep.unwrap_or(keep_open) && self.runner.window_succeeded() {
            self.runner.close_window();
            ctx.request_repaint();
        }
        // Nothing is left to show or to wait for.
        let idle = !self.runner.is_running() && !self.runner.has_window();
        if idle
            && self
                .session
                .as_ref()
                .is_some_and(|s| matches!(s.view, View::Process))
        {
            self.session = None;
            ctx.request_repaint();
        }
        (out, keep)
    }
}

/// GE deletes at once; here each lock is shown with its age and who may be using it. `None`
/// while the question is open, then whether to delete.
fn ask_about(ctx: &Context, lock: &IndexLock) -> Option<bool> {
    let mut text = trf(
        "Delete {0}?\n\nIt was written {1}.",
        &[
            &lock.path.display(),
            &lock.age.map_or_else(|| tr("just now").to_owned(), ago),
        ],
    );
    let in_use = !lock.users.is_empty();
    if in_use {
        text.push_str(tr("\n\ngit is running in this repository:"));
        for user in &lock.users {
            text.push_str(&trf("\n  process {0}: {1}", &[&user.pid, &user.command]));
        }
        text.push_str(tr(
            "\n\nDeleting the lock of a running git can corrupt the index.",
        ));
    } else {
        text.push_str(tr(
            "\n\nNo running git process seems to use it (only your own processes can be seen).",
        ));
    }
    let delete = if in_use {
        tr("Delete anyway")
    } else {
        tr("Delete")
    };
    let buttons = [(delete, true), (tr("Cancel"), true)];
    let icon = if in_use {
        Icon::Warning
    } else {
        Icon::Information
    };
    let answer = dialogs::choose(ctx, tr("Delete index.lock"), &text, icon, None, &buttons, 1)?;
    Some(answer == Some(0))
}

fn delete(lock: &IndexLock, out: &mut Outcome) {
    match delete_index_lock(lock, !lock.users.is_empty()) {
        Ok(_) => out.refresh = true,
        Err(e) => {
            out.message = Some((
                tr("Delete index.lock"),
                format!("{}.\n\n{e}", tr("Failed to delete index.lock")),
                Icon::Warning,
            ));
        }
    }
}

/// How long ago something `age` old was.
fn ago(age: Duration) -> String {
    let seconds = age.as_secs();
    let (count, template) = match seconds {
        0..60 => (seconds, "{0} {1:second|seconds} ago"),
        60..3600 => (seconds / 60, "{0} {1:minute|minutes} ago"),
        3600..86400 => (seconds / 3600, "{0} {1:hour|hours} ago"),
        _ => (seconds / 86400, "{0} {1:day|days} ago"),
    };
    crate::fmt::ago(count.try_into().unwrap_or(i64::MAX), template)
}

impl GitExtApp {
    pub(crate) fn upkeep_command(&mut self, ctx: &Context, command: UpkeepCommand) {
        if !self.free_to_manage() {
            return;
        }
        if matches!(command, UpkeepCommand::RepositorySettings) {
            self.open_settings(ctx);
            if let Some(settings) = &mut self.settings {
                settings.show_repository();
            }
            return;
        }
        if let Some(r) = &self.repo {
            let outcome = self.manage.upkeep.run(ctx, r, command);
            self.after_upkeep(ctx, outcome);
            ctx.request_repaint();
        }
    }

    pub(crate) fn after_upkeep(&mut self, ctx: &Context, outcome: Outcome) {
        if outcome.reload {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
            }
            self.windows.reload();
            ctx.request_repaint();
        } else if outcome.refresh {
            if let Some(r) = &mut self.repo {
                r.refresh_status();
            }
            self.windows.reload();
            ctx.request_repaint();
        }
        if let Some((title, text, icon)) = outcome.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
            ctx.request_repaint();
        }
        if let Some(action) = outcome.hand_over {
            self.apply(ctx, vec![action]);
        }
    }
}
