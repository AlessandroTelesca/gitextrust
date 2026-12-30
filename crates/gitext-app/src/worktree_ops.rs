//! Linked work trees (GE's `GitUICommands.Worktree{Create,Delete,Switch}` and the toolbar's
//! list): the dialogs of [`crate::worktree_dialogs`], the questions and the git commands on a
//! background thread.
//!
//! One action runs at a time. Removing a work tree deletes its folder, so it is asked about
//! first, and again, naming the files, before anything is forced. What a question said is read
//! again once it is answered, and asked again if it changed.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, ViewportId};
use gitext_git::{
    GitError, GitRunner, ObjectId, RemoveForce, StatusEntry, StatusOptions, Worktree,
    WorktreeRecord, WorktreeRemoval, WorktreeTarget, add_worktree, branch_checked_out_in,
    list_worktrees, prune_worktrees, remove_worktree, status, worktree_record,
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

/// What goes with a work tree besides its files.
#[derive(Clone, PartialEq, Eq)]
struct Holds {
    branch: Option<String>,
    locked: Option<String>,
    /// The commit of a detached HEAD that no branch or tag holds.
    unheld: Option<ObjectId>,
    /// `None`: it could not be read.
    record: Option<WorktreeRecord>,
}

/// What a forced removal deletes, as its question listed it.
struct Lost {
    force: RemoveForce,
    files: Result<Vec<StatusEntry>, String>,
    /// git's message about changed files it was told to overlook.
    overlooked: Option<String>,
    submodules: bool,
}

/// What a question before a removal said.
struct Shown {
    holds: Holds,
    /// `None` for the first question, which forces nothing.
    lost: Option<Lost>,
}

/// What a removal did.
enum Removal {
    Removed,
    /// Nothing happened: the question to ask.
    Ask(Box<Shown>, String),
}

/// A work tree whose folder is gone, and what pruning it gives up.
#[derive(Clone, PartialEq, Eq)]
struct Gone {
    path: PathBuf,
    unheld: Option<ObjectId>,
    record: Option<WorktreeRecord>,
}

enum Event {
    Listed(Result<Vec<Worktree>, String>),
    ForCreate(Result<CreateData, String>),
    /// The work trees whose folder is gone; `true` if they changed since the question.
    ToPrune(Result<Vec<Gone>, String>, bool),
    Removed(PathBuf, Result<Removal, String>),
    Pruned(Result<(), String>),
    Added(PathBuf, Result<(), String>),
}

enum Question {
    Remove(PathBuf, Box<Shown>, String),
    Prune(Vec<Gone>, String),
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
    Some((tr(TITLE), dialogs::sentence(&text.into()), Icon::Warning))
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

/// `head` if no ref reaches it.
fn unheld(runner: &GitRunner, head: ObjectId) -> Result<Option<ObjectId>, String> {
    let hex = head.to_hex();
    let holders = [
        "for-each-ref",
        "--count=1",
        "--contains",
        &hex,
        "--format=%(refname)",
    ];
    let out = runner.run_ok(holders).map_err(error_text)?;
    Ok(out.stdout.is_empty().then_some(head))
}

fn unheld_head(runner: &GitRunner, worktree: &Worktree) -> Result<Option<ObjectId>, String> {
    match worktree.head.filter(|_| worktree.detached) {
        Some(head) => unheld(runner, head),
        None => Ok(None),
    }
}

/// What goes with the work tree at `path`, or why it cannot be removed.
fn holds(runner: &GitRunner, path: &Path) -> Result<Holds, String> {
    let worktrees = read_list(runner)?;
    let worktree = find(&worktrees, path)
        .ok_or_else(|| trf("{0} is not a worktree any more.", &[&path.display()]))?;
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    if let Some(target) = canonical(path)
        && let Some(inner) = worktrees
            .iter()
            .find(|w| canonical(&w.path).is_some_and(|p| p != target && p.starts_with(&target)))
    {
        return Err(trf(
            "{0} holds the worktree {1}. Delete or move that one first.",
            &[&path.display(), &inner.path.display()],
        ));
    }
    Ok(Holds {
        branch: worktree.branch.clone(),
        locked: worktree.locked.clone(),
        unheld: unheld_head(runner, worktree)?,
        record: worktree_record(runner, path).ok(),
    })
}

/// The first question before `path` is removed.
fn delete_text(path: &Path, holds: &Holds) -> String {
    let mut text = trf(
        "Are you sure you want to delete the worktree\n{0}?\n\nThe whole folder is deleted, \
         ignored files included (build output, .env and the like). This cannot be undone.",
        &[&path.display()],
    );
    if let Some(branch) = &holds.branch {
        text += &trf(" The branch '{0}' stays.", &[&branch]);
    }
    let Some(record) = &holds.record else {
        return text + tr("\n\nWhether an operation is in progress there could not be read.");
    };
    for operation in &record.operations {
        text += &trf(
            "\n\nA {0} is in progress there: it is given up with the worktree.",
            &[&operation],
        );
    }
    for stash in &record.autostashes {
        text += &trf(
            "\n\nChanges an autostash set aside are in commit {0}, which will be hard to find \
             again.",
            &[&stash.short(10)],
        );
    }
    if let Some(head) = holds.unheld {
        text += &trf(
            "\n\nIts HEAD is detached at {0}: commits made there that no branch or tag holds \
             will be hard to find again.",
            &[&head.short(10)],
        );
    }
    text
}

/// The files of the work tree at `path` that a forced removal would lose.
fn changed_files(runner: &GitRunner, path: &Path) -> Result<Vec<StatusEntry>, String> {
    if !path.is_dir() {
        return Ok(Vec::new());
    }
    let inside = runner.in_dir(path);
    status(&inside, &StatusOptions::default())
        .map(|status| status.entries)
        .map_err(error_text)
}

fn named(files: &Result<Vec<StatusEntry>, String>) -> String {
    match files {
        Ok(entries) => {
            let mut text = String::new();
            for entry in entries.iter().take(NAMED_FILES) {
                text += &format!("\n    {}", entry.path.display());
            }
            if entries.len() > NAMED_FILES {
                let more = entries.len() - NAMED_FILES;
                text += &format!(
                    "
    {}",
                    trf("and {0} more", &[&more])
                );
            }
            text
        }
        Err(e) => trf("\n    (they could not be listed: {0})", &[&e]),
    }
}

/// The question before a forced removal. `message`: what git refused with.
fn force_text(path: &Path, holds: &Holds, lost: &Lost, message: &str) -> String {
    let shown = path.display();
    let files = named(&lost.files);
    if lost.force == RemoveForce::Locked {
        let reason = holds
            .locked
            .as_deref()
            .filter(|reason| !reason.is_empty())
            .map(|reason| format!(": {reason}"))
            .unwrap_or_default();
        let mut text = trf("{0} is locked{1}.", &[&shown, &reason]);
        if !files.is_empty() {
            text += &trf("\n\nIt has changes that are nowhere else:{0}", &[&files]);
        }
        return text + tr("\n\nDelete it anyway? This cannot be undone.");
    }
    let mut text = if let Some(overlooked) = &lost.overlooked {
        format!("{overlooked}{files}")
    } else if files.is_empty() {
        format!("{shown}:\n{}", message.trim())
    } else {
        trf(
            "{0} has changes that are nowhere else:{1}",
            &[&shown, &files],
        )
    };
    if lost.submodules {
        text += tr("\n\nIt holds submodules: commits made in them and not pushed are lost too.");
    }
    text + tr("\n\nDelete it anyway? They cannot be recovered.")
}

const CHANGED: &str = "It has changed since you were asked.\n\n";

/// git refused with `message`: the question whether to force it.
fn ask_force(
    runner: &GitRunner,
    path: &Path,
    holds: Holds,
    force: RemoveForce,
    message: &str,
) -> Removal {
    let lost = Lost {
        force,
        files: changed_files(runner, path),
        overlooked: message
            .contains("told to overlook")
            .then(|| message.to_owned()),
        submodules: message.contains("submodules"),
    };
    let text = force_text(path, &holds, &lost, message);
    let shown = Shown {
        holds,
        lost: Some(lost),
    };
    Removal::Ask(Box::new(shown), text)
}

fn inspect(runner: &GitRunner, path: &Path) -> Result<Removal, String> {
    let holds = holds(runner, path)?;
    let text = delete_text(path, &holds);
    let shown = Shown { holds, lost: None };
    Ok(Removal::Ask(Box::new(shown), text))
}

/// The answer to the question `shown` was yes: remove the work tree, unless what it said is
/// no longer so.
fn remove(runner: &GitRunner, path: &Path, shown: Shown) -> Result<Removal, String> {
    let holds = holds(runner, path)?;
    if holds != shown.holds {
        let text = format!("{}{}", tr(CHANGED), delete_text(path, &holds));
        let shown = Shown { holds, lost: None };
        return Ok(Removal::Ask(Box::new(shown), text));
    }
    if let Some(lost) = &shown.lost {
        let files = changed_files(runner, path);
        if files != lost.files && files.as_ref().map_or(true, |f| !f.is_empty()) {
            let message = lost.overlooked.as_deref().unwrap_or_default();
            let lost = Lost {
                files,
                overlooked: lost.overlooked.clone(),
                ..*lost
            };
            let text = format!(
                "{}{}",
                tr(CHANGED),
                force_text(path, &holds, &lost, message)
            );
            let shown = Shown {
                holds,
                lost: Some(lost),
            };
            return Ok(Removal::Ask(Box::new(shown), text));
        }
    }
    let try_remove = |force| remove_worktree(runner, path, force).map_err(error_text);
    // Without force first: it says what git refuses now, the overlooked files included.
    let mut refused = try_remove(RemoveForce::No)?;
    if let Some(lost) = &shown.lost {
        let message = match &refused {
            WorktreeRemoval::Removed => return Ok(Removal::Removed),
            WorktreeRemoval::Dirty(message) | WorktreeRemoval::Locked(message) => message,
        };
        let new_overlooked = message.contains("told to overlook")
            && lost.overlooked.as_deref() != Some(message.as_str());
        if !new_overlooked {
            refused = try_remove(lost.force)?;
        }
    }
    Ok(match refused {
        WorktreeRemoval::Removed => Removal::Removed,
        WorktreeRemoval::Dirty(message) => {
            ask_force(runner, path, holds, RemoveForce::Dirty, &message)
        }
        WorktreeRemoval::Locked(message) => {
            ask_force(runner, path, holds, RemoveForce::Locked, &message)
        }
    })
}

/// The work trees pruning would forget.
fn read_gone(runner: &GitRunner) -> Result<Vec<Gone>, String> {
    read_list(runner)?
        .into_iter()
        .filter(|w| !w.main && w.prunable.is_some())
        .map(|w| {
            Ok(Gone {
                unheld: unheld_head(runner, &w)?,
                record: worktree_record(runner, &w.path).ok(),
                path: w.path,
            })
        })
        .collect()
}

fn prune_text(gone: &[Gone]) -> String {
    let mut text = tr("Forget the worktrees whose folder is gone?\n").to_owned();
    let mut commits = false;
    for worktree in gone {
        text += &format!("\n    {}", worktree.path.display());
        if let Some(head) = worktree.unheld {
            commits = true;
            text += &trf(
                "\n        Its HEAD is at commit {0}, which no branch or tag holds.",
                &[&head.short(10)],
            );
        }
        let Some(record) = &worktree.record else {
            text += tr("\n        What else its record holds could not be read.");
            continue;
        };
        for operation in &record.operations {
            text += &trf("\n        A {0} is in progress there.", &[&operation]);
        }
        for stash in &record.autostashes {
            commits = true;
            text += &trf(
                "\n        Changes an autostash set aside are in commit {0}.",
                &[&stash.short(10)],
            );
        }
    }
    if commits {
        text += tr("\n\nTo keep such a commit, cancel and create a branch at it first.");
    }
    text
}

fn add(runner: &GitRunner, directory: &Path, target: &WorktreeTarget) -> Result<(), GitError> {
    // git says the same, but less clearly where a rebase or bisect holds the branch.
    if let WorktreeTarget::Branch(branch) = target
        && let Some(holder) = branch_checked_out_in(runner, branch)?
    {
        return Err(GitError::Io(std::io::Error::other(trf(
            "The branch '{0}' is checked out in {1}.",
            &[&branch, &holder.display()],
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
        .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))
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
        let work_tree = repo.root();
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
            self.start(
                tr("Reading…"),
                |runner| Event::Listed(read_list(runner)),
                out,
            );
        }
    }

    fn create(&mut self, out: &mut Outcome) {
        self.start(
            tr("Reading…"),
            |runner| Event::ForCreate(read_for_create(runner).map_err(error_text)),
            out,
        );
    }

    fn prune(&mut self, out: &mut Outcome) {
        self.start(
            tr("Reading…"),
            |runner| Event::ToPrune(read_gone(runner), false),
            out,
        );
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
            work_tree: repo.root(),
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
            Event::ToPrune(read, changed) => match read {
                Ok(gone) if gone.is_empty() => {
                    let text = tr("There are no deleted worktrees to prune.").to_owned();
                    out.message = Some((tr(TITLE), text, Icon::Information));
                    self.list_again(out);
                }
                Ok(gone) => {
                    let mut text = prune_text(&gone);
                    if changed {
                        text.insert_str(0, tr(CHANGED));
                    }
                    session.question = Some(Question::Prune(gone, text));
                }
                Err(e) => out.message = warning(e),
            },
            Event::Removed(path, result) => match result {
                Ok(Removal::Removed) => self.list_again(out),
                Ok(Removal::Ask(shown, text)) => {
                    session.question = Some(Question::Remove(path, shown, text));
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
                        let text = trf(
                            "The worktree was created.\nDo you want to switch to it?\n\n{0}",
                            &[&path.display()],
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
                    let text = trf(
                        "Do you want to switch to the worktree?\n\n{0}",
                        &[&path.display()],
                    );
                    session.question = Some(Question::Switch(path, text));
                }
            }
            Some(ManageRequest::Delete(path)) => self.start(
                tr("Checking…"),
                move |runner| {
                    let read = inspect(runner, &path);
                    Event::Removed(path, read)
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
                tr("Creating the worktree…"),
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
            Some(Question::Remove(_, shown, text)) => {
                let yes = match shown.lost {
                    Some(_) => tr("Delete anyway"),
                    None => tr("Delete"),
                };
                (tr("Delete worktree"), text, Icon::Warning, yes, 1)
            }
            Some(Question::Prune(_, text)) => {
                (tr("Prune worktrees"), text, Icon::Warning, tr("Prune"), 1)
            }
            Some(Question::Switch(_, text)) => {
                (tr("Switch worktree"), text, Icon::Information, tr("Yes"), 0)
            }
        };
        let no = if default == 0 { tr("No") } else { tr("Cancel") };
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
            Some(Question::Remove(path, shown, _)) => self.start(
                tr("Deleting the worktree…"),
                move |runner| {
                    let result = remove(runner, &path, *shown);
                    Event::Removed(path, result)
                },
                out,
            ),
            Some(Question::Prune(gone, _)) => self.start(
                tr("Pruning…"),
                move |runner| match read_gone(runner) {
                    Ok(now) if now != gone => Event::ToPrune(Ok(now), true),
                    Ok(_) => Event::Pruned(prune_worktrees(runner).map(drop).map_err(error_text)),
                    Err(e) => Event::Pruned(Err(e)),
                },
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
}
