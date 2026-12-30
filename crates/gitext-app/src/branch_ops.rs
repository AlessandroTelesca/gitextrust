//! The branch actions: what menus and hotkeys ask for, the git commands behind the dialogs and
//! the questions in between (GE's `GitUICommands.Start*BranchDialog` and the `ProcessDialog`s).
//!
//! One action runs at a time, as a *session*: a dialog, a question, a running command, or a
//! dialog with one of the other two on top of it. Every git command runs on a background thread.
//! A dialog reads the refs itself before it opens, as the window's may be still loading or older
//! than a branch made outside the app, and again after a failed command.
//! Failures are handed to the app as message boxes; the dialog that asked stays open, as GE's do.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, ViewportId};
use gitext_git::{
    CheckoutTarget, GitError, GitRunner, LocalChanges, ObjectId, Operation, Orphan, RefFilter,
    RefsSnapshot, RemoteCheckoutNames, StatusOptions, checkout, create_branch, delete_branches,
    is_merged, merge_base, operation_state, remote_checkout_names, rename_branch, stash_pop,
    status, validate_branch_name, validate_rename,
};
use gitext_ui::Icon;

use crate::branch_dialogs::{Dialog, DialogResult};
use crate::config::{CheckoutPrefs, ConfigDir};
use crate::config::{Prefs, remember};
use crate::dialogs;
use crate::process_runner::Wake;
use crate::repo::RepoView;

/// What a menu, a double click or a hotkey asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BranchCommand {
    /// "Create branch..." at `start` (`None`: HEAD).
    Create { start: Option<ObjectId> },
    /// "Checkout branch..." with `branch` preselected. A local branch is checked out without the
    /// dialog if the work tree is clean (`FormCheckoutBranch.DoDefaultActionOrShow`).
    Checkout {
        branch: Option<String>,
        remote: bool,
    },
    /// "Checkout revision..." (detached).
    CheckoutRevision { rev: Option<ObjectId> },
    /// "Delete branch..." with `names` preselected.
    Delete { names: Vec<String> },
    /// "Rename branch..." of the local branch `name`.
    Rename { name: String },
}

impl BranchCommand {
    /// The caption of the message box about a failure to open the dialog.
    fn title(&self) -> &'static str {
        match self {
            Self::Create { .. } => tr("Create branch"),
            Self::Checkout { .. } => tr("Checkout branch"),
            Self::CheckoutRevision { .. } => tr("Checkout revision"),
            Self::Delete { .. } => tr("Delete branch"),
            Self::Rename { .. } => tr("Rename branch"),
        }
    }
}

/// A checkout that was asked for.
#[derive(Clone, Debug)]
pub(crate) struct CheckoutRequest {
    pub(crate) target: CheckoutTarget,
    pub(crate) changes: LocalChanges,
    /// The user agreed to drop the commits that only the local branch has.
    pub(crate) confirmed: bool,
}

/// A command a dialog or a question asks for.
#[derive(Clone, Debug)]
pub(crate) enum Request {
    Checkout(CheckoutRequest),
    Create {
        name: String,
        start: String,
        checkout: bool,
        orphan: Orphan,
    },
    Rename {
        old: String,
        new: String,
    },
    Delete {
        names: Vec<String>,
        /// The user agreed to delete branches that are not merged into HEAD.
        confirmed: bool,
    },
    PopStash,
}

impl Request {
    fn progress(&self) -> &'static str {
        match self {
            Self::Checkout(_) => tr("Checking out…"),
            Self::Create { .. } => tr("Creating the branch…"),
            Self::Rename { .. } => tr("Renaming the branch…"),
            Self::Delete { .. } => tr("Deleting…"),
            Self::PopStash => tr("Applying the stash…"),
        }
    }

    /// The caption of the message box about its failure.
    fn title(&self) -> &'static str {
        match self {
            Self::Checkout(_) => tr("Checkout branch"),
            Self::Create { .. } => tr("Create branch"),
            Self::Rename { .. } => tr("Rename branch"),
            Self::Delete { .. } => tr("Delete branch"),
            Self::PopStash => tr("Auto stash"),
        }
    }
}

/// How a command ended.
enum Event {
    /// The refs are read: show the dialog of the command.
    Open(BranchCommand, Arc<RefsSnapshot>),
    /// Show the checkout dialog; `dirty` decides whether it offers "Local changes".
    OpenCheckout {
        branch: Option<String>,
        remote: bool,
        dirty: bool,
        refs: Arc<RefsSnapshot>,
    },
    Names(String, Result<RemoteCheckoutNames, String>),
    Validated(String, Result<(), String>),
    /// The command did not start: the name cannot be used.
    NameRefused(String, String),
    ConfirmReset(CheckoutRequest, String),
    ConfirmDelete(Vec<String>),
    /// The stash was applied with conflicts and is kept.
    PopConflicts(String),
    CheckedOut {
        stashed: bool,
        conflicts: bool,
    },
    /// A branch was created, renamed or deleted, or the stash applied.
    Changed,
    /// git may have changed something before it failed: the refs as they are now, for the dialog.
    Failed(&'static str, String, Option<Arc<RefsSnapshot>>),
}

/// A question asked between or after commands.
enum Prompt {
    Reset(CheckoutRequest, String),
    DeleteUnmerged(Vec<String>),
    PopStash { dont_ask: bool },
}

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    /// No working directory.
    bare: bool,
    dialog: Option<Dialog>,
    prompt: Option<Prompt>,
    /// The progress text of the command that is running.
    busy: Option<&'static str>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// What the app has to do after [`BranchOps::poll`] or [`BranchOps::show`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// Read the repository again.
    pub(crate) reload: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Conflicts were left behind: the title and text of the question whether to solve them.
    pub(crate) resolve: Option<(&'static str, String)>,
    /// Another commit was checked out, without conflicts.
    pub(crate) checked_out: bool,
}

/// The state of the branch actions.
pub(crate) struct BranchOps {
    session: Option<Session>,
    tx: Sender<(u64, Event)>,
    rx: Receiver<(u64, Event)>,
    opened: u64,
    config_dir: Option<ConfigDir>,
    prefs: CheckoutPrefs,
}

/// What a failed command says.
fn error_text(error: GitError) -> String {
    match error {
        GitError::Failed { stderr, .. } if !stderr.is_empty() => stderr,
        GitError::Io(e) if e.kind() == std::io::ErrorKind::InvalidInput => e.to_string(),
        other => other.to_string(),
    }
}

/// `GitModule.IsDirtyDir`: any change, untracked files included, submodules not.
fn is_dirty(runner: &GitRunner) -> bool {
    status(runner, &StatusOptions::default())
        .map_or(true, |s| s.entries.iter().any(|e| e.submodule.is_none()))
}

fn read_refs(runner: &GitRunner) -> Result<Arc<RefsSnapshot>, GitError> {
    RefsSnapshot::load(runner, &RefFilter::default()).map(Arc::new)
}

/// GE's question before `-B` drops commits of the local branch, if it has to be asked.
fn reset_warning(
    runner: &GitRunner,
    request: &CheckoutRequest,
) -> Result<Option<String>, GitError> {
    let CheckoutTarget::Remote {
        remote_branch,
        new_local: Some(local),
        reset: true,
        ..
    } = &request.target
    else {
        return Ok(None);
    };
    let local_ref = format!("refs/heads/{local}");
    let exists = runner
        .run(["show-ref", "--verify", "--quiet", &local_ref])?
        .success();
    let remote_ref = format!("refs/remotes/{remote_branch}");
    if !exists || is_merged(runner, local, &remote_ref)? {
        return Ok(None);
    }
    let base = merge_base(runner, &local_ref, &remote_ref)?
        .map_or_else(|| tr("merge base").to_owned(), |id| id.short(10));
    Ok(Some(trf(
        "You are going to reset the “{0}” branch to a new location discarding ALL the \
         commited changes since the {1} revision.\n\nAre you sure?",
        &[&local, &base],
    )))
}

/// git lets a checkout through in the middle of most operations, which then go on wherever it
/// led, or are gone. Why nothing else is checked out now, if one is in progress, also one started
/// in a terminal. Asked on the worker thread, right before the checkout.
fn checkout_refusal(runner: &GitRunner) -> Result<Option<String>, GitError> {
    Ok(operation_state(runner)?.map(|state| {
        let name = state.operation.name();
        let way = if state.unstarted {
            tr("Forget it first, with Abort in the bar above the history.")
        } else {
            tr("Finish it first, with Continue or Abort in the bar above the history.")
        };
        let article = if state.operation == Operation::Am {
            tr("An")
        } else {
            "A"
        };
        trf(
            "{0} {1} is in progress: checking out something else now would disturb it. \
             {2}",
            &[&article, &name, &way],
        )
    }))
}

fn run_checkout(runner: &GitRunner, request: CheckoutRequest) -> Result<Event, GitError> {
    if let Some(why) = checkout_refusal(runner)? {
        return Ok(Event::Failed(tr("Checkout branch"), why, None));
    }
    if let CheckoutTarget::Remote {
        new_local: Some(local),
        reset: false,
        ..
    } = &request.target
        && let Err(reason) = validate_branch_name(runner, local)
    {
        return Ok(Event::NameRefused(local.clone(), reason));
    }
    if !request.confirmed
        && let Some(warning) = reset_warning(runner, &request)?
    {
        return Ok(Event::ConfirmReset(request, warning));
    }
    // GE's default: an auto-stash leaves untracked files alone.
    let done = checkout(runner, &request.target, request.changes, false)?;
    // A merging checkout succeeds with conflicts too.
    let conflicts = request.changes == LocalChanges::Merge
        && status(runner, &StatusOptions::default())?.has_conflicts();
    Ok(Event::CheckedOut {
        stashed: done.stashed,
        conflicts,
    })
}

/// git's refusal to switch to an empty branch over uncommitted changes, asked before
/// `create_branch` runs `git switch --orphan`. Stricter than git, which lets newly added and
/// deleted files through.
fn changes_an_orphan_would_drop(runner: &GitRunner) -> Result<Option<String>, GitError> {
    let options = StatusOptions {
        untracked: false,
        ..Default::default()
    };
    let changed: Vec<String> = status(runner, &options)?
        .entries
        .iter()
        .filter(|e| e.submodule.is_none())
        .map(|e| format!("\t{}", e.path.display()))
        .collect();
    Ok((!changed.is_empty()).then(|| {
        trf(
            "Your local changes to the following files would be overwritten by checkout:\n{0}\n\
             Please commit your changes or stash them before you switch branches.",
            &[&changed.join("\n")],
        )
    }))
}

fn perform(runner: &GitRunner, request: Request) -> Event {
    let title = request.title();
    let result = match request {
        Request::Checkout(request) => run_checkout(runner, request),
        Request::Create {
            name,
            start,
            checkout,
            orphan,
        } => match validate_branch_name(runner, &name) {
            Err(reason) => Ok(Event::NameRefused(name, reason)),
            Ok(_) => {
                // An orphan branch is always checked out.
                let busy = if checkout || orphan != Orphan::No {
                    checkout_refusal(runner)
                } else {
                    Ok(None)
                };
                let refused = busy.and_then(|busy| match (busy, orphan) {
                    (Some(why), _) => Ok(Some(why)),
                    (None, Orphan::ClearFiles) => changes_an_orphan_would_drop(runner),
                    (None, Orphan::No | Orphan::KeepFiles) => Ok(None),
                });
                refused.and_then(|refused| match refused {
                    Some(text) => Ok(Event::Failed(title, text, None)),
                    None => create_branch(runner, &name, &start, checkout, orphan).map(|()| {
                        if checkout {
                            Event::CheckedOut {
                                stashed: false,
                                conflicts: false,
                            }
                        } else {
                            Event::Changed
                        }
                    }),
                })
            }
        },
        Request::Rename { old, new } => match validate_rename(runner, &old, &new) {
            Err(reason) => Ok(Event::NameRefused(new, reason)),
            Ok(_) => rename_branch(runner, &old, &new, false).map(|()| Event::Changed),
        },
        Request::Delete { names, confirmed } => delete(runner, names, confirmed),
        Request::PopStash => match stash_pop(runner) {
            Ok(_) => Ok(Event::Changed),
            Err(e)
                if status(runner, &StatusOptions::default()).is_ok_and(|s| s.has_conflicts()) =>
            {
                Ok(Event::PopConflicts(error_text(e)))
            }
            Err(e) => Err(e),
        },
    };
    let mut event = result.unwrap_or_else(|e| Event::Failed(title, error_text(e), None));
    if let Event::Failed(_, _, refs) = &mut event {
        *refs = read_refs(runner).ok();
    }
    event
}

/// GE's `FormDeleteBranch`: ask about branches that are not merged into HEAD (all of them on a
/// detached head), then delete with force.
fn delete(runner: &GitRunner, names: Vec<String>, confirmed: bool) -> Result<Event, GitError> {
    if !confirmed {
        let detached = !runner.run(["symbolic-ref", "--quiet", "HEAD"])?.success();
        let mut unmerged = detached;
        for name in &names {
            unmerged = unmerged || !is_merged(runner, name, "HEAD")?;
        }
        if unmerged {
            return Ok(Event::ConfirmDelete(names));
        }
    }
    let report = delete_branches(runner, &names, true)?;
    if report.refused.is_empty() {
        return Ok(Event::Changed);
    }
    let text: Vec<String> = report
        .refused
        .iter()
        .map(|(name, reason)| format!("{name}: {reason}"))
        .collect();
    Ok(Event::Failed(tr("Delete branch"), text.join("\n"), None))
}

/// Run `job` off the UI thread and send what it returns.
fn spawn(
    session: &Session,
    tx: &Sender<(u64, Event)>,
    job: impl FnOnce(&GitRunner) -> Event + Send + 'static,
) -> Result<(), String> {
    let (id, runner, tx, wake) = (
        session.id,
        session.runner.clone(),
        tx.clone(),
        Arc::clone(&session.wake),
    );
    std::thread::Builder::new()
        .name("git-branch".into())
        .spawn(move || {
            let _ = tx.send((id, job(&runner)));
            wake();
        })
        .map(drop)
        .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))
}

/// Start the command a dialog or question asked for.
fn start(session: &mut Session, tx: &Sender<(u64, Event)>, request: Request, out: &mut Outcome) {
    session.busy = Some(request.progress());
    let title = request.title();
    if let Err(e) = spawn(session, tx, move |runner| perform(runner, request)) {
        session.busy = None;
        out.message = Some((title, dialogs::sentence(&e), Icon::Warning));
    }
}

impl BranchOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        let (tx, rx) = mpsc::channel();
        let prefs = config_dir
            .as_ref()
            .map_or_else(CheckoutPrefs::default, CheckoutPrefs::load);
        Self {
            session: None,
            tx,
            rx,
            opened: 0,
            config_dir,
            prefs,
        }
    }

    pub(crate) fn prefs(&self) -> CheckoutPrefs {
        self.prefs
    }

    /// The preferences the settings dialog saved.
    pub(crate) fn set_prefs(&mut self, prefs: CheckoutPrefs) {
        self.prefs = prefs;
    }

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
        if self
            .session
            .as_ref()
            .is_some_and(|s| Some(s.work_tree.as_path()) != work_tree)
        {
            self.session = None;
        }
    }

    /// Start an action on the repository `repo`; ignored while another one is in progress.
    pub(crate) fn run(
        &mut self,
        ctx: &Context,
        repo: &RepoView,
        command: BranchCommand,
    ) -> Outcome {
        let wake_ctx = ctx.clone();
        let wake: Wake = Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT));
        let out = self.run_on(repo.info.runner(), repo.root(), wake, command);
        // `run_on` is for those with a work tree; this caller may have a bare repository.
        if let Some(session) = &mut self.session {
            session.bare = repo.is_bare();
        }
        ctx.request_repaint();
        out
    }

    /// [`BranchOps::run`] for another window than the main one, which `wake` repaints. `runner`
    /// is rooted at `work_tree`.
    pub(crate) fn run_on(
        &mut self,
        runner: GitRunner,
        work_tree: PathBuf,
        wake: Wake,
        command: BranchCommand,
    ) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        self.opened += 1;
        let mut session = Session {
            id: self.opened,
            runner,
            work_tree,
            bare: false,
            dialog: None,
            prompt: None,
            busy: None,
            wake,
        };
        match command {
            BranchCommand::Checkout { branch, remote } => {
                session.busy = Some(tr("Checking out…"));
                let spawned = spawn(&session, &self.tx, move |runner| {
                    let dirty = is_dirty(runner);
                    match branch {
                        Some(name) if !remote && !dirty => perform(
                            runner,
                            Request::Checkout(CheckoutRequest {
                                target: CheckoutTarget::Local(name),
                                changes: LocalChanges::Keep,
                                confirmed: false,
                            }),
                        ),
                        branch => match read_refs(runner) {
                            Ok(refs) => Event::OpenCheckout {
                                branch,
                                remote,
                                dirty,
                                refs,
                            },
                            Err(e) => Event::Failed(tr("Checkout branch"), error_text(e), None),
                        },
                    }
                });
                if let Err(e) = spawned {
                    out.message = Some((tr("Checkout branch"), e, Icon::Warning));
                    return out;
                }
            }
            // It lists nothing.
            command @ BranchCommand::Rename { .. } => session.dialog = Dialog::new(command, None),
            command => {
                session.busy = Some(tr("Loading…"));
                let title = command.title();
                let spawned = spawn(&session, &self.tx, move |runner| match read_refs(runner) {
                    Ok(refs) => Event::Open(command, refs),
                    Err(e) => Event::Failed(title, error_text(e), None),
                });
                if let Err(e) = spawned {
                    out.message = Some((title, e, Icon::Warning));
                    return out;
                }
            }
        }
        self.session = Some(session);
        out
    }

    /// Take over finished commands.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        while let Ok((id, event)) = self.rx.try_recv() {
            let Some(session) = self.session.as_mut().filter(|s| s.id == id) else {
                continue;
            };
            match event {
                Event::Names(branch, names) => {
                    if let Some(Dialog::Checkout(d)) = &mut session.dialog {
                        d.names_read(branch, names);
                    }
                    continue;
                }
                Event::Validated(name, result) => {
                    if let Some(d) = &mut session.dialog {
                        d.name_checked(name, result);
                    }
                    continue;
                }
                _ => {}
            }
            session.busy = None;
            match event {
                Event::Names(..) | Event::Validated(..) => {}
                Event::Open(command, refs) => {
                    session.dialog = Dialog::new(command, Some(&refs));
                    if session.bare
                        && let Some(dialog) = &mut session.dialog
                    {
                        dialog.without_work_tree();
                    }
                }
                Event::OpenCheckout {
                    branch,
                    remote,
                    dirty,
                    refs,
                } => {
                    session.dialog = Some(Dialog::checkout(
                        Some(&refs),
                        branch,
                        remote,
                        dirty,
                        self.prefs.local_changes,
                    ));
                }
                Event::NameRefused(name, reason) => {
                    if let Some(d) = &mut session.dialog {
                        d.name_checked(name, Err(reason));
                    }
                }
                Event::ConfirmReset(request, text) => {
                    session.prompt = Some(Prompt::Reset(request, text));
                }
                Event::ConfirmDelete(names) => {
                    session.prompt = Some(Prompt::DeleteUnmerged(names));
                }
                Event::CheckedOut { stashed, conflicts } => {
                    out.reload = true;
                    out.checked_out = !conflicts;
                    session.dialog = None;
                    if conflicts {
                        out.resolve = Some((
                            tr("Checkout branch"),
                            tr(
                                "The branch was checked out, but your local changes could not be \
                             merged into it.\n\nSolve the merge conflicts now?",
                            )
                            .to_owned(),
                        ));
                    }
                    if stashed {
                        match self.prefs.pop_stash {
                            Some(true) => start(session, &self.tx, Request::PopStash, &mut out),
                            Some(false) => {}
                            None => session.prompt = Some(Prompt::PopStash { dont_ask: false }),
                        }
                    }
                }
                Event::Changed => {
                    out.reload = true;
                    session.dialog = None;
                }
                Event::PopConflicts(text) => {
                    out.reload = true;
                    session.dialog = None;
                    let text = trf(
                        "{0}\n\nThe stash entry is kept.\n\nSolve the merge conflicts now?",
                        &[&text],
                    );
                    out.resolve = Some((tr("Auto stash"), text));
                }
                Event::Failed(title, text, refs) => {
                    out.reload = true;
                    if let (Some(dialog), Some(refs)) = (&mut session.dialog, refs) {
                        dialog.refresh(&refs);
                    }
                    out.message = Some((title, text, Icon::Warning));
                }
            }
        }
        self.drop_finished();
        out
    }

    fn drop_finished(&mut self) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.dialog.is_none() && s.prompt.is_none() && s.busy.is_none())
        {
            self.session = None;
        }
    }

    /// Draw the dialog, question or progress box of the session.
    pub(crate) fn show(&mut self, ctx: &Context, repo: Option<&RepoView>) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        if let Some(prompt) = &mut session.prompt {
            let answer = match prompt {
                Prompt::Reset(_, text) => dialogs::choose(
                    ctx,
                    tr("Reset branch"),
                    text,
                    Icon::Warning,
                    None,
                    &[(tr("Yes"), true), (tr("No"), true)],
                    0,
                ),
                Prompt::DeleteUnmerged(_) => dialogs::choose(
                    ctx,
                    tr("Delete Confirmation"),
                    tr(
                        "The selected branch(es) have not been merged into HEAD.\nProceed?\n\n\
                     Did you know you can use reflog to restore deleted branches?",
                    ),
                    Icon::Warning,
                    None,
                    &[(tr("Yes"), true), (tr("No"), true)],
                    1,
                ),
                Prompt::PopStash { dont_ask } => dialogs::choose(
                    ctx,
                    tr("Auto stash"),
                    tr("Apply stashed items to working directory again?"),
                    Icon::Information,
                    Some((tr("Don't show again"), dont_ask)),
                    &[(tr("Yes"), true), (tr("No"), true)],
                    0,
                ),
            };
            if let Some(answer) = answer {
                let yes = answer == Some(0);
                match session.prompt.take() {
                    Some(Prompt::Reset(mut request, _)) if yes => {
                        request.confirmed = true;
                        let request = Request::Checkout(request);
                        start(session, &self.tx, request, &mut out);
                    }
                    Some(Prompt::DeleteUnmerged(names)) if yes => {
                        let request = Request::Delete {
                            names,
                            confirmed: true,
                        };
                        start(session, &self.tx, request, &mut out);
                    }
                    Some(Prompt::PopStash { dont_ask }) => {
                        // Closing the question is not an answer to remember.
                        if dont_ask && answer.is_some() {
                            let dir = self.config_dir.as_ref();
                            remember(&mut self.prefs, dir, |p| p.pop_stash = Some(yes));
                        }
                        if yes {
                            start(session, &self.tx, Request::PopStash, &mut out);
                        }
                    }
                    _ => {}
                }
                ctx.request_repaint();
            }
        } else if let Some(dialog) = &mut session.dialog {
            match dialog.show(ctx, repo, session.busy) {
                DialogResult::Open => {}
                DialogResult::Close => {
                    session.dialog = None;
                    ctx.request_repaint();
                }
                DialogResult::Refuse(title, text) => {
                    out.message = Some((title, text, Icon::Warning));
                    ctx.request_repaint();
                }
                DialogResult::Submit(request) => {
                    if let Some((changes, true)) = dialog.default_changes()
                        && changes != LocalChanges::Reset
                    {
                        let dir = self.config_dir.as_ref();
                        remember(&mut self.prefs, dir, |p| p.local_changes = changes);
                    }
                    start(session, &self.tx, request, &mut out);
                }
            }
            // What the dialog wants to know meanwhile.
            if let Some(dialog) = &mut session.dialog {
                if let Some(name) = dialog.name_to_check() {
                    let job = name.clone();
                    let old = dialog.renamed_branch().map(str::to_owned);
                    let spawned = spawn(session, &self.tx, move |runner| {
                        let result = match &old {
                            Some(old) => validate_rename(runner, old, &job),
                            None => validate_branch_name(runner, &job),
                        }
                        .map(drop);
                        Event::Validated(job, result)
                    });
                    if let (Ok(()), Some(dialog)) = (spawned, &mut session.dialog) {
                        dialog.checking(name);
                    }
                }
                if let Some(Dialog::Checkout(d)) = &mut session.dialog
                    && let Some(branch) = d.names_to_read()
                {
                    d.reading_names(&branch);
                    // Without a thread there are no proposals and the choice stays disabled.
                    let _ = spawn(session, &self.tx, move |runner| {
                        let names = remote_checkout_names(runner, &branch).map_err(error_text);
                        Event::Names(branch, names)
                    });
                }
            }
        } else if let Some(text) = session.busy {
            dialogs::progress(ctx, text);
        }
        self.drop_finished();
        out
    }
}
