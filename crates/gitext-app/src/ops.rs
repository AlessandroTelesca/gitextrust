//! Merge, cherry-pick, revert, reset and conflict solving: what the menus ask for and the one
//! place the app talks to. [`Ops`] holds the controllers, only one of which is at work at a
//! time (a dialog of [`crate::history_tools`] may have another one open above it):
//!
//! * [`crate::sequencer_ops`]: the merge, cherry-pick and revert dialogs
//!   ([`crate::sequencer_dialogs`]), the rebase dialog ([`crate::rebase_dialog`]) with its todo
//!   list ([`crate::todo_editor`]), and continue, skip, abort and "end and keep everything" of
//!   the operation in progress (also a rebase started elsewhere);
//! * [`crate::reset_branch`]: "Reset current branch" and "Reset another branch";
//! * [`crate::conflicts_dialog`]: GE's `FormResolveConflicts`, which the commit dialog embeds too;
//! * [`crate::history_tools`]: bisect, reflog, archive and patches.
//!
//! What is in progress is read with the status of the work tree
//! ([`crate::repo::RepoView::operation`]) and shown by [`crate::operation_notice`].
//!
//! At an `edit` stop (`OperationState::editing`) the commit dialog offers "Amend commit", which
//! it does in no other state of an operation; the bar then continues the rebase.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, Ui, ViewportId};
use gitext_git::{GitRunner, ObjectId, Operation};
use gitext_ui::Icon;

use crate::Action;
use crate::config::Prefs;
use crate::conflicts_dialog::ConflictsDialog;
use crate::discard_ops::{self, DiscardCommand, DiscardOps};
use crate::history_tools::{ToolCommand, Tools};
use crate::op_prefs::OperationPrefs;
use crate::process_runner::Wake;
use crate::rebase_dialog::{OwnCut, RebaseStart};
use crate::repo::RepoView;
use crate::reset_branch::ResetBranchOps;
use crate::sequencer_ops::SequencerOps;
use crate::{ConfigDir, bare, branch_ops::BranchCommand};

/// An operation the menus, keys and the notice ask for.
#[derive(Clone, Debug)]
pub(crate) enum OpCommand {
    /// The merge dialog, with `branch` filled in.
    Merge {
        branch: Option<String>,
    },
    CherryPick {
        commit: ObjectId,
    },
    Revert {
        commit: ObjectId,
    },
    ResetCurrent {
        commit: ObjectId,
    },
    ResetAnother {
        commit: ObjectId,
    },
    ResolveConflicts,
    /// "Reset changes", "Clean working directory" and "Undo last commit".
    Discard(DiscardCommand),
    /// Bisect, reflog, archive and patches.
    Tool(ToolCommand),
    /// The rebase dialog, or what "Selected commit" of the grid's menu does.
    Rebase(RebaseStart),
    /// The steps left of the stopped rebase.
    RebaseTodo,
    /// Put the autostash nothing will apply into the stash list.
    SaveAutostash,
    /// Ask whether to solve the conflicts another command ran into.
    OfferResolve {
        title: &'static str,
        text: String,
    },
    /// The four of the operation in progress, which the user saw to be `0`.
    Continue(Operation),
    Skip(Operation),
    Abort(Operation),
    EndAndKeep(Operation),
}

/// GE's name of an operation, as a title.
pub(crate) fn operation_title(operation: Operation) -> &'static str {
    tr(operation_name(operation))
}

/// [`operation_title`] in English.
pub(crate) fn operation_name(operation: Operation) -> &'static str {
    match operation {
        Operation::Merge => "Merge",
        Operation::Rebase => "Rebase",
        Operation::CherryPick => "Cherry pick",
        Operation::Revert => "Revert",
        Operation::Am => "Patch",
    }
}

/// A menu entry that asks for `command`; greyed without one.
pub(crate) fn menu_entry(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    actions: &mut Vec<Action>,
    command: Option<OpCommand>,
) {
    // All of them want the working directory, also where there is nothing to act on.
    let needs = command.as_ref().is_none_or(OpCommand::needs_work_tree);
    if bare::menu_item(ui, icon, text, shortcut, command.is_some(), needs).clicked()
        && let Some(command) = command
    {
        actions.push(Action::Operation(command));
        ui.close();
    }
}

/// The repository a controller works on.
#[derive(Clone)]
pub(crate) struct Target {
    /// Rooted at the work tree.
    pub(crate) runner: GitRunner,
    pub(crate) work_tree: PathBuf,
    /// Repaints the window the controller draws in.
    pub(crate) wake: Wake,
}

impl Target {
    /// Run `job` on a thread and send what it returns to `tx`.
    pub(crate) fn spawn<T: Send + 'static>(
        &self,
        tx: std::sync::mpsc::Sender<T>,
        job: impl FnOnce(&GitRunner) -> T + Send + 'static,
    ) -> Result<(), String> {
        let (runner, wake) = (self.runner.clone(), Arc::clone(&self.wake));
        std::thread::Builder::new()
            .name("git-operation".into())
            .spawn(move || {
                // Nobody listens any more once the dialog is closed.
                let _ = tx.send(job(&runner));
                wake();
            })
            .map(drop)
            .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))
    }
}

/// What the app has to do after a frame of [`Ops`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// git changed something: read the repository again.
    pub(crate) reload: bool,
    /// Read the state of the work tree again.
    pub(crate) refresh: bool,
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Open the commit dialog.
    pub(crate) open_commit: bool,
    /// Another action: the checkout of a branch that was reset.
    pub(crate) branch: Option<BranchCommand>,
    /// "Keep dialog open" of the process window was changed.
    pub(crate) keep_dialog_open: Option<bool>,
    /// Open the conflicts dialog. Handled by [`Ops`] itself.
    pub(crate) resolve: bool,
    /// A command to run next. Handled by [`Ops`] itself.
    pub(crate) then: Option<OpCommand>,
    /// Select and reveal this commit in the grid.
    pub(crate) go_to: Option<ObjectId>,
    /// Open a "View patch file" window, with the file if one is given.
    pub(crate) view_patch: Option<Option<PathBuf>>,
}

impl Outcome {
    pub(crate) fn merge(&mut self, other: Outcome) {
        self.reload |= other.reload;
        self.refresh |= other.refresh;
        self.open_commit |= other.open_commit;
        self.resolve |= other.resolve;
        self.message = other.message.or(self.message.take());
        self.branch = other.branch.or(self.branch.take());
        self.then = other.then.or(self.then.take());
        self.go_to = other.go_to.or(self.go_to);
        self.view_patch = other.view_patch.or(self.view_patch.take());
        self.keep_dialog_open = other.keep_dialog_open.or(self.keep_dialog_open);
    }
}

/// What [`DiscardOps`] says, as an [`Outcome`]: the windows read everything again.
fn discarded(out: discard_ops::Outcome) -> Outcome {
    Outcome {
        reload: out.changed,
        message: out.message,
        ..Outcome::default()
    }
}

/// The merge, cherry-pick, revert, reset or conflict solving in progress.
pub(crate) struct Ops {
    sequencer: SequencerOps,
    reset: ResetBranchOps,
    discard: DiscardOps,
    conflicts: Option<ConflictsDialog>,
    tools: Tools,
    /// The repository of the last command.
    target: Option<Target>,
    /// `AppOptions::git_env`.
    pub(crate) git_env: Vec<(String, std::ffi::OsString)>,
}

impl Ops {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        let prefs = config_dir
            .as_ref()
            .map_or_else(OperationPrefs::default, OperationPrefs::load);
        Self {
            sequencer: SequencerOps::new(config_dir.clone(), prefs),
            reset: ResetBranchOps::new(config_dir.clone(), prefs),
            discard: DiscardOps::new(config_dir.clone()),
            tools: Tools::new(config_dir),
            conflicts: None,
            target: None,
            git_env: Vec::new(),
        }
    }

    /// The choices the dialogs open with.
    pub(crate) fn prefs(&self) -> OperationPrefs {
        self.sequencer.prefs()
    }

    /// The choices the settings dialog saved.
    pub(crate) fn set_prefs(&mut self, prefs: OperationPrefs) {
        self.sequencer.set_prefs(prefs);
        self.reset.set_prefs(prefs);
    }

    /// Whether a dialog, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.tools.is_active() || self.operating()
    }

    /// [`Ops::is_active`] without [`Tools`].
    fn operating(&self) -> bool {
        self.sequencer.is_active()
            || self.reset.is_active()
            || self.discard.is_active()
            || self.conflicts.is_some()
    }

    /// Whether git (or a merge tool) is running or being asked.
    pub(crate) fn is_busy(&self) -> bool {
        self.sequencer.is_busy()
            || self.reset.is_busy()
            || self.discard.is_busy()
            || self.tools.is_busy()
            || self
                .conflicts
                .as_ref()
                .is_some_and(ConflictsDialog::is_busy)
    }

    /// Whether a todo list is being read, which looks like a rebase in the git directory.
    /// A cancel outside [`Ops`] (of a pull) cut off a step of a rebase.
    pub(crate) fn cut_off(&mut self, cut: OwnCut) {
        self.sequencer.cut_off(cut);
    }

    pub(crate) fn is_previewing(&self) -> bool {
        self.sequencer.is_previewing()
    }

    /// The output in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        self.sequencer.log().or_else(|| self.tools.log())
    }

    /// Stop the running commands: the application ends.
    pub(crate) fn shutdown(&mut self) {
        self.sequencer.shutdown();
        self.tools.shutdown();
    }

    /// Something lies over the process window.
    pub(crate) fn hidden(&mut self) {
        self.sequencer.hidden();
        self.tools.hidden();
    }

    /// Forget what belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        self.sequencer.retain(work_tree);
        self.reset.retain(work_tree);
        self.discard.retain(work_tree);
        self.tools.retain(work_tree);
        if self
            .conflicts
            .as_ref()
            .is_some_and(|c| Some(c.work_tree()) != work_tree)
        {
            self.conflicts = None;
        }
    }

    /// Start `command` on the repository `repo`; ignored while something else is at work.
    pub(crate) fn run(&mut self, ctx: &Context, repo: &RepoView, command: OpCommand) -> Outcome {
        if self.is_active() {
            return Outcome::default();
        }
        let wake_ctx = ctx.clone();
        let env = self.git_env.iter();
        let runner = env.fold(repo.info.runner(), |git, (key, value)| {
            git.with_env(key, value)
        });
        self.target = Some(Target {
            runner,
            work_tree: repo.root(),
            wake: Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT)),
        });
        ctx.request_repaint();
        let out = self.dispatch(command);
        self.handle(out)
    }

    fn dispatch(&mut self, command: OpCommand) -> Outcome {
        let Some(target) = self.target.clone() else {
            return Outcome::default();
        };
        match command {
            OpCommand::ResolveConflicts => {
                self.conflicts = Some(ConflictsDialog::new(target, false));
                Outcome::default()
            }
            OpCommand::ResetCurrent { commit } => self.reset.current(target, commit),
            OpCommand::ResetAnother { commit } => self.reset.another(target, commit),
            OpCommand::Discard(command) => discarded(self.discard.run(target, command)),
            OpCommand::Tool(command) => self.tools.run(target, command),
            command => self.sequencer.run(target, command),
        }
    }

    /// Do what concerns [`Ops`] itself and hand on the rest.
    fn handle(&mut self, mut out: Outcome) -> Outcome {
        if std::mem::take(&mut out.resolve)
            && let Some(target) = self.target.clone()
        {
            self.conflicts = Some(ConflictsDialog::new(target, false));
        }
        if let Some(command) = out.then.take() {
            let next = self.dispatch(command);
            out.merge(next);
        }
        out
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = self.sequencer.poll();
        out.merge(self.reset.poll());
        out.merge(discarded(self.discard.poll()));
        out.merge(self.tools.poll());
        if let Some(conflicts) = &mut self.conflicts {
            conflicts.poll();
        }
        self.handle(out)
    }

    /// Draw the dialog, question or process window. `keep_open` is "Keep dialog open".
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        keep_open: bool,
        repo: Option<&RepoView>,
    ) -> Outcome {
        // First, so that what it asks for opens above it.
        let covered = self.operating();
        let mut out = self.tools.show(ctx, keep_open, repo, covered);
        out.merge(self.sequencer.show(ctx, keep_open));
        out.merge(self.reset.show(ctx));
        out.merge(discarded(self.discard.show(ctx)));
        if let Some(conflicts) = &mut self.conflicts {
            let result = conflicts.show(ctx);
            out.reload |= result.changed;
            if result.close {
                self.conflicts = None;
                out.open_commit |= result.commit;
                out.then = result.then;
                ctx.request_repaint();
            }
        }
        self.handle(out)
    }
}
