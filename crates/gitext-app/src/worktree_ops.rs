//! Linked work trees (GE's `GitUICommands.Worktree{Create,Delete,Switch}` and the toolbar's
//! list): the dialogs of [`crate::worktree_dialogs`], the questions and the git commands on a
//! background thread.
//!
//! One action runs at a time. Removing a work tree deletes its folder, so it is asked about
//! first, and again, naming the files, before anything is forced.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, ViewportId};
use gitext_git::{
    GitError, GitRunner, RemoveForce, StatusOptions, Worktree, WorktreeRemoval, WorktreeTarget,
    add_worktree, branch_checked_out_in, list_worktrees, operation_state, prune_worktrees,
    remove_worktree, status,
};
use gitext_ui::Icon;

use crate::dialogs;
use crate::process_runner::Wake;
use crate::repo::RepoView;
use crate::stash_ops::error_text;
use crate::worktree_dialogs::{
    CreateData, CreateDialog, CreateRequest, ManageDialog, ManageRequest,
};

const TITLE: &str = "Worktrees";
/// The most file names a question lists.
const NAMED_FILES: usize = 15;

/// What a menu or a button asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorktreeCommand {
    /// "Manage worktrees...".
    Manage,
    /// "Create worktree...".
    Create,
    /// "Prune worktrees".
    Prune,
    /// The toolbar's list is being opened.
    ReadList,
    /// Switch to this work tree.
    Open(PathBuf),
}

/// What the owner has to do after a call of [`WorktreeOps`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// Branches may have changed: read the repository again.
    pub(crate) changed: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Show this work tree in the browse window.
    pub(crate) open: Option<PathBuf>,
}

/// What a removal did.
enum Removal {
    Removed,
    /// Nothing happened: the question whether to force it.
    Ask(RemoveForce, String),
}

enum Event {
    Listed(Result<Vec<Worktree>, String>),
    ForCreate(Result<CreateData, String>),
    /// The work trees whose folder is gone.
    ToPrune(Result<Vec<PathBuf>, String>),
    /// What has to be said before a removal.
    Inspected(PathBuf, Result<String, String>),
    Removed(PathBuf, Result<Removal, String>),
    Pruned(Result<(), String>),
    Added(PathBuf, Result<(), String>),
}

enum Question {
    Delete(PathBuf, String),
    Force(PathBuf, RemoveForce, String),
    Prune(String),
    Switch(PathBuf, String),
}

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Wake,
    manage: Option<ManageDialog>,
    create: Option<Box<CreateDialog>>,
    /// What is being done.
    busy: Option<&'static str>,
    question: Option<Question>,
}

/// The work trees as the toolbar's list shows them.
struct List {
    work_tree: PathBuf,
    worktrees: Option<Result<Vec<Worktree>, String>>,
    rx: Option<Receiver<Result<Vec<Worktree>, String>>>,
}

pub(crate) struct WorktreeOps {
    session: Option<Session>,
    list: Option<List>,
    tx: Sender<(u64, Event)>,
    rx: Receiver<(u64, Event)>,
    opened: u64,
}

impl Default for WorktreeOps {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            session: None,
            list: None,
            tx,
            rx,
            opened: 0,
        }
    }
}

fn warning(text: impl Into<String>) -> Option<(&'static str, String, Icon)> {
    Some((TITLE, text.into(), Icon::Warning))
}

fn read_list(runner: &GitRunner) -> Result<Vec<Worktree>, String> {
    list_worktrees(runner).map_err(error_text)
}

fn read_for_create(runner: &GitRunner) -> Result<CreateData, GitError> {
    let branches = runner.run_ok(["for-each-ref", "--format=%(refname)", "refs/heads"])?;
    Ok(CreateData {
        worktrees: list_worktrees(runner)?,
        branches: branches
            .stdout_lossy()
            .lines()
            .filter_map(|l| l.strip_prefix("refs/heads/"))
            .map(str::to_owned)
            .collect(),
    })
}

fn find<'a>(worktrees: &'a [Worktree], path: &Path) -> Option<&'a Worktree> {
    worktrees.iter().find(|w| w.path == path)
}

/// The first question before `path` is removed, or why it cannot be.
fn inspect(runner: &GitRunner, path: &Path) -> Result<String, String> {
    let worktrees = read_list(runner)?;
    let worktree = find(&worktrees, path)
        .ok_or_else(|| format!("{} is not a worktree any more.", path.display()))?;
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    if let Some(target) = canonical(path)
        && let Some(inner) = worktrees
            .iter()
            .find(|w| canonical(&w.path).is_some_and(|p| p != target && p.starts_with(&target)))
    {
        return Err(format!(
            "{} holds the worktree {}. Delete or move that one first.",
            path.display(),
            inner.path.display()
        ));
    }
    let mut text = format!(
        "Are you sure you want to delete the worktree\n{}?\n\nThe whole folder is deleted, \
         ignored files included (build output, .env and the like). This cannot be undone.",
        path.display()
    );
    if let Some(branch) = &worktree.branch {
        text += &format!(" The branch '{branch}' stays.");
    }
    if path.is_dir() {
        let inside = runner.in_dir(path);
        if let Ok(Some(state)) = operation_state(&inside) {
            text += &format!(
                "\n\nA {} is in progress there: it is given up with the worktree.",
                state.operation.name()
            );
        }
    }
    if worktree.detached
        && let Some(head) = worktree.head
    {
        let hex = head.to_hex();
        let holders = [
            "for-each-ref",
            "--count=1",
            "--contains",
            &hex,
            "--format=%(refname)",
        ];
        let out = runner.run_ok(holders).map_err(error_text)?;
        if out.stdout.is_empty() {
            text += &format!(
                "\n\nIts HEAD is detached at {}: commits made there that no branch or tag holds \
                 will be hard to find again.",
                head.short(10)
            );
        }
    }
    Ok(text)
}

/// The files of the work tree at `path` that a forced removal would lose.
fn changed_files(runner: &GitRunner, path: &Path) -> String {
    let inside = runner.in_dir(path);
    match status(&inside, &StatusOptions::default()) {
        Ok(status) => {
            let mut text = String::new();
            for entry in status.entries.iter().take(NAMED_FILES) {
                text += &format!("\n    {}", entry.path.display());
            }
            if status.entries.len() > NAMED_FILES {
                let more = status.entries.len() - NAMED_FILES;
                text += &format!("\n    and {more} more");
            }
            text
        }
        Err(e) => format!("\n    (they could not be listed: {})", error_text(e)),
    }
}

fn remove(runner: &GitRunner, path: &Path, force: RemoveForce) -> Result<Removal, GitError> {
    let shown = path.display();
    Ok(match remove_worktree(runner, path, force)? {
        WorktreeRemoval::Removed => Removal::Removed,
        WorktreeRemoval::Dirty(message) => {
            let files = changed_files(runner, path);
            let mut text = if message.contains("told to overlook") {
                format!("{message}{files}")
            } else if files.is_empty() {
                format!("{shown}:\n{}", message.trim())
            } else {
                format!("{shown} has changes that are nowhere else:{files}")
            };
            if message.contains("submodules") {
                text += "\n\nIt holds submodules: commits made in them and not pushed are lost \
                         too.";
            }
            text += "\n\nDelete it anyway? They cannot be recovered.";
            Removal::Ask(RemoveForce::Dirty, text)
        }
        WorktreeRemoval::Locked(_) => {
            let reason = list_worktrees(runner)?
                .into_iter()
                .find(|w| w.path == path)
                .and_then(|w| w.locked)
                .filter(|reason| !reason.is_empty())
                .map(|reason| format!(": {reason}"))
                .unwrap_or_default();
            let mut text = format!("{shown} is locked{reason}.");
            let files = if path.is_dir() {
                changed_files(runner, path)
            } else {
                String::new()
            };
            if !files.is_empty() {
                text += &format!("\n\nIt has changes that are nowhere else:{files}");
            }
            text += "\n\nDelete it anyway? This cannot be undone.";
            Removal::Ask(RemoveForce::Locked, text)
        }
    })
}

fn add(runner: &GitRunner, directory: &Path, target: &WorktreeTarget) -> Result<(), GitError> {
    // git says the same, but less clearly where a rebase or bisect holds the branch.
    if let WorktreeTarget::Branch(branch) = target
        && let Some(holder) = branch_checked_out_in(runner, branch)?
    {
        return Err(GitError::Io(std::io::Error::other(format!(
            "The branch '{branch}' is checked out in {}.",
            holder.display()
        ))));
    }
    add_worktree(runner, directory, target)?;
    Ok(())
}

fn thread(name: &str, job: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(job)
        .map(|_| ())
        .map_err(|e| format!("Cannot start a thread: {e}"))
}

impl WorktreeOps {
    /// Whether a dialog, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a git command is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.busy.is_some())
    }

    /// Drop a session that belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        self.session
            .take_if(|s| Some(s.work_tree.as_path()) != work_tree);
        self.list
            .take_if(|l| Some(l.work_tree.as_path()) != work_tree);
    }

    /// The work trees of `work_tree` for the toolbar's list; `None` while they are first read.
    pub(crate) fn list(&self, work_tree: &Path) -> Option<&Result<Vec<Worktree>, String>> {
        let list = self.list.as_ref().filter(|l| l.work_tree == work_tree)?;
        list.worktrees.as_ref()
    }

    fn read_toolbar_list(&mut self, ctx: &Context, repo: &RepoView) {
        let work_tree = repo.info.work_tree.clone();
        let (tx, rx) = mpsc::channel();
        let (runner, ctx) = (repo.info.runner(), ctx.clone());
        let started = thread("git-worktree-list", move || {
            let _ = tx.send(read_list(&runner));
            ctx.request_repaint_of(ViewportId::ROOT);
        });
        let kept = self
            .list
            .take()
            .filter(|l| l.work_tree == work_tree)
            .and_then(|l| l.worktrees);
        let (worktrees, rx) = match started {
            Ok(()) => (kept, Some(rx)),
            Err(e) => (Some(Err(e)), None),
        };
        self.list = Some(List {
            work_tree,
            worktrees,
            rx,
        });
    }

    /// Run `job` for the current session.
    fn start(
        &mut self,
        busy: &'static str,
        job: impl FnOnce(&GitRunner) -> Event + Send + 'static,
        out: &mut Outcome,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let (id, runner, tx, wake) = (
            session.id,
            session.runner.clone(),
            self.tx.clone(),
            Arc::clone(&session.wake),
        );
        match thread("git-worktree", move || {
            let _ = tx.send((id, job(&runner)));
            wake();
        }) {
            Ok(()) => session.busy = Some(busy),
            Err(e) => out.message = warning(e),
        }
    }

    fn list_again(&mut self, out: &mut Outcome) {
        if self.session.as_ref().is_some_and(|s| s.manage.is_some()) {
            self.start("Reading…", |runner| Event::Listed(read_list(runner)), out);
        }
    }

    fn create(&mut self, out: &mut Outcome) {
        self.start(
            "Reading…",
            |runner| Event::ForCreate(read_for_create(runner).map_err(error_text)),
            out,
        );
    }

    fn prune(&mut self, out: &mut Outcome) {
        let job = |runner: &GitRunner| {
            Event::ToPrune(read_list(runner).map(|all| {
                all.into_iter()
                    .filter(|w| !w.main && w.prunable.is_some())
                    .map(|w| w.path)
                    .collect()
            }))
        };
        self.start("Reading…", job, out);
    }

    /// Start an action on the repository `repo`; ignored while another one is in progress.
    pub(crate) fn run(
        &mut self,
        ctx: &Context,
        repo: &RepoView,
        command: WorktreeCommand,
    ) -> Outcome {
        let mut out = Outcome::default();
        if matches!(command, WorktreeCommand::ReadList) {
            self.read_toolbar_list(ctx, repo);
            return out;
        }
        if self.session.is_some() {
            return out;
        }
        let wake_ctx = ctx.clone();
        self.opened += 1;
        self.session = Some(Session {
            id: self.opened,
            runner: repo.info.runner(),
            work_tree: repo.info.work_tree.clone(),
            wake: Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT)),
            manage: (command == WorktreeCommand::Manage).then(ManageDialog::default),
            create: None,
            busy: None,
            question: None,
        });
        match command {
            WorktreeCommand::Manage => self.list_again(&mut out),
            WorktreeCommand::Create => self.create(&mut out),
            WorktreeCommand::Prune => self.prune(&mut out),
            WorktreeCommand::ReadList | WorktreeCommand::Open(_) => {}
        }
        self.drop_finished();
        ctx.request_repaint();
        out
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        if let Some(list) = &mut self.list
            && let Some(read) = list.rx.as_ref().and_then(|rx| rx.try_recv().ok())
        {
            list.worktrees = Some(read);
            list.rx = None;
        }
        while out.message.is_none()
            && let Ok((id, event)) = self.rx.try_recv()
        {
            if self.session.as_ref().is_some_and(|s| s.id == id) {
                self.event(event, &mut out);
            }
        }
        self.drop_finished();
        out
    }

    fn drop_finished(&mut self) {
        self.session.take_if(|s| {
            s.busy.is_none() && s.manage.is_none() && s.create.is_none() && s.question.is_none()
        });
    }

    fn event(&mut self, event: Event, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.busy = None;
        (session.wake)();
        match event {
            Event::Listed(read) => match read {
                Ok(worktrees) => {
                    if let Some(manage) = &mut session.manage {
                        manage.set_worktrees(worktrees);
                    }
                }
                Err(e) => {
                    out.message = warning(e);
                    session.manage = None;
                }
            },
            Event::ForCreate(read) => match read {
                Ok(data) => {
                    let dialog = CreateDialog::new(data, &session.work_tree);
                    session.create = Some(Box::new(dialog));
                }
                Err(e) => out.message = warning(e),
            },
            Event::ToPrune(read) => match read {
                Ok(paths) if paths.is_empty() => {
                    let text = "There are no deleted worktrees to prune.".to_owned();
                    out.message = Some((TITLE, text, Icon::Information));
                }
                Ok(paths) => {
                    let mut text = "Forget the worktrees whose folder is gone?\n".to_owned();
                    for path in paths {
                        text += &format!("\n    {}", path.display());
                    }
                    session.question = Some(Question::Prune(text));
                }
                Err(e) => out.message = warning(e),
            },
            Event::Inspected(path, read) => match read {
                Ok(text) => session.question = Some(Question::Delete(path, text)),
                Err(e) => {
                    out.message = warning(e);
                    self.list_again(out);
                }
            },
            Event::Removed(path, result) => match result {
                Ok(Removal::Removed) => self.list_again(out),
                Ok(Removal::Ask(force, text)) => {
                    session.question = Some(Question::Force(path, force, text));
                }
                Err(e) => {
                    out.message = warning(e);
                    self.list_again(out);
                }
            },
            Event::Pruned(result) => {
                if let Err(e) = result {
                    out.message = warning(e);
                }
                self.list_again(out);
            }
            Event::Added(path, result) => {
                // git may have made the branch and failed later.
                out.changed = true;
                match result {
                    Ok(()) => {
                        session.create = None;
                        let text = format!(
                            "The worktree was created.\nDo you want to switch to it?\n\n{}",
                            path.display()
                        );
                        session.question = Some(Question::Switch(path, text));
                        self.list_again(out);
                    }
                    // The dialog stays, to try again.
                    Err(e) => out.message = warning(e),
                }
            }
        }
    }

    /// Draw the dialogs and the question.
    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        let busy = session.busy;
        let asking = session.question.is_some();
        let mut manage = None;
        let mut create = None;
        if let Some(dialog) = &mut session.manage {
            let covered = busy.is_some() || asking || session.create.is_some();
            manage = dialog.show(ctx, covered);
        }
        if let Some(dialog) = &mut session.create {
            create = dialog.show(ctx, busy.is_some(), asking);
        }
        // Without a dialog under it, say that something happens.
        if session.manage.is_none()
            && session.create.is_none()
            && let Some(text) = busy
        {
            dialogs::progress(ctx, text);
        }
        self.ask(ctx, &mut out);
        match manage {
            Some(ManageRequest::Close) => {
                if let Some(session) = &mut self.session {
                    session.manage = None;
                }
            }
            Some(ManageRequest::Create) => self.create(&mut out),
            Some(ManageRequest::Prune) => self.prune(&mut out),
            Some(ManageRequest::Open(path)) => {
                if let Some(session) = &mut self.session {
                    let text = format!(
                        "Do you want to switch to the worktree?\n\n{}",
                        path.display()
                    );
                    session.question = Some(Question::Switch(path, text));
                }
            }
            Some(ManageRequest::Delete(path)) => self.start(
                "Checking…",
                move |runner| {
                    let read = inspect(runner, &path);
                    Event::Inspected(path, read)
                },
                &mut out,
            ),
            None => {}
        }
        match create {
            Some(CreateRequest::Close) => {
                if let Some(session) = &mut self.session {
                    session.create = None;
                }
            }
            Some(CreateRequest::Create { directory, target }) => self.start(
                "Creating the worktree…",
                move |runner| {
                    let result = add(runner, &directory, &target).map_err(error_text);
                    Event::Added(directory, result)
                },
                &mut out,
            ),
            None => {}
        }
        self.drop_finished();
        out
    }

    fn ask(&mut self, ctx: &Context, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let (title, text, icon, yes, default) = match &session.question {
            None => return,
            Some(Question::Delete(_, text)) => {
                ("Delete worktree", text, Icon::Warning, "Delete", 1)
            }
            Some(Question::Force(_, _, text)) => {
                ("Delete worktree", text, Icon::Warning, "Delete anyway", 1)
            }
            Some(Question::Prune(text)) => ("Prune worktrees", text, Icon::Warning, "Prune", 1),
            Some(Question::Switch(_, text)) => {
                ("Switch worktree", text, Icon::Information, "Yes", 0)
            }
        };
        let no = if default == 0 { "No" } else { "Cancel" };
        let buttons = [(yes, true), (no, true)];
        let answer = dialogs::choose(ctx, title, text, icon, None, &buttons, default);
        let Some(answer) = answer else {
            return;
        };
        ctx.request_repaint();
        let question = session.question.take();
        if answer != Some(0) {
            return;
        }
        match question {
            Some(Question::Delete(path, _)) => self.delete(path, RemoveForce::No, out),
            Some(Question::Force(path, force, _)) => self.delete(path, force, out),
            Some(Question::Prune(_)) => self.start(
                "Pruning…",
                |runner| Event::Pruned(prune_worktrees(runner).map(drop).map_err(error_text)),
                out,
            ),
            Some(Question::Switch(path, _)) => {
                session.manage = None;
                session.create = None;
                out.open = Some(path);
            }
            None => {}
        }
    }

    fn delete(&mut self, path: PathBuf, force: RemoveForce, out: &mut Outcome) {
        self.start(
            "Deleting the worktree…",
            move |runner| {
                let result = remove(runner, &path, force).map_err(error_text);
                Event::Removed(path, result)
            },
            out,
        );
    }
}
