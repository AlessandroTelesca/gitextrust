//! Merge, cherry-pick, revert, reset and conflict solving: what the menus ask for and the one
//! place the app talks to. [`Ops`] holds the three controllers, only one of which is at work at
//! a time:
//!
//! * [`crate::sequencer_ops`]: the merge, cherry-pick and revert dialogs
//!   ([`crate::sequencer_dialogs`]), and continue, skip, abort and "end and keep everything" of
//!   the operation in progress (also a rebase started elsewhere);
//! * [`crate::reset_branch`]: "Reset current branch" and "Reset another branch";
//! * [`crate::conflicts_dialog`]: GE's `FormResolveConflicts`, which the commit dialog embeds too.
//!
//! What is in progress is read with the status of the work tree
//! ([`crate::repo::RepoView::operation`]) and shown by [`crate::operation_notice`].
//!
//! # Adding the rebase dialog
//!
//! Running, stopping and finishing a rebase need nothing new here: the notice, the questions of
//! continue, skip and abort and the conflicts dialog work for it already. What is left:
//!
//! 1. an [`OpCommand`] variant, pushed by the "Rebase..." entries that are greyed now (Commands
//!    menu, `branch_menu`) and by Ctrl+Shift+E; hand it to the sequencer in [`Ops::run`];
//! 2. in `sequencer_ops`, a `Load` for what the dialog reads off the UI thread and a `Job`
//!    variant whose `run` calls `gitext_git::rebase`; it returns the same `OperationResult` as
//!    the others, so conflicts, stops, empty commits, a waiting autostash and the process window
//!    are dealt with by `SequencerOps::finished`;
//! 3. in `sequencer_dialogs`, an `OpDialog` variant for the layout and the todo editor.
//!
//! At an `edit` stop (`OperationState::editing`) the commit dialog offers "Amend commit", which
//! it does in no other state of an operation; the bar then continues the rebase.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, Ui, ViewportId};
use gitext_git::{GitRunner, ObjectId, Operation};
use gitext_ui::Icon;

use crate::Action;
use crate::conflicts_dialog::ConflictsDialog;
use crate::op_prefs::OperationPrefs;
use crate::process_runner::Wake;
use crate::repo::RepoView;
use crate::reset_branch::ResetBranchOps;
use crate::sequencer_ops::SequencerOps;
use crate::ui_chrome::menu_item;
use crate::{ConfigDir, branch_ops::BranchCommand};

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
    if menu_item(ui, icon, text, shortcut, command.is_some()).clicked()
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
            .map_err(|e| format!("Cannot start a thread: {e}"))
    }
}

/// What the app has to do after a frame of [`Ops`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// git changed something: read the repository again.
    pub(crate) reload: bool,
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
}

impl Outcome {
    fn merge(&mut self, other: Outcome) {
        self.reload |= other.reload;
        self.open_commit |= other.open_commit;
        self.resolve |= other.resolve;
        self.message = other.message.or(self.message.take());
        self.branch = other.branch.or(self.branch.take());
        self.then = other.then.or(self.then.take());
        self.keep_dialog_open = other.keep_dialog_open.or(self.keep_dialog_open);
    }
}

/// The merge, cherry-pick, revert, reset or conflict solving in progress.
pub(crate) struct Ops {
    sequencer: SequencerOps,
    reset: ResetBranchOps,
    conflicts: Option<ConflictsDialog>,
    /// The repository of the last command.
    target: Option<Target>,
}

impl Ops {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        let prefs = config_dir
            .as_ref()
            .map_or_else(OperationPrefs::default, OperationPrefs::load);
        Self {
            sequencer: SequencerOps::new(config_dir.clone(), prefs),
            reset: ResetBranchOps::new(config_dir, prefs),
            conflicts: None,
            target: None,
        }
    }

    /// Whether a dialog, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.sequencer.is_active() || self.reset.is_active() || self.conflicts.is_some()
    }

    /// Whether git (or a merge tool) is running or being asked.
    pub(crate) fn is_busy(&self) -> bool {
        self.sequencer.is_busy()
            || self.reset.is_busy()
            || self
                .conflicts
                .as_ref()
                .is_some_and(ConflictsDialog::is_busy)
    }

    /// The output in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        self.sequencer.log()
    }

    /// Stop the running commands: the application ends.
    pub(crate) fn shutdown(&mut self) {
        self.sequencer.shutdown();
    }

    /// Something lies over the process window.
    pub(crate) fn hidden(&mut self) {
        self.sequencer.hidden();
    }

    /// Forget what belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        self.sequencer.retain(work_tree);
        self.reset.retain(work_tree);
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
        self.target = Some(Target {
            runner: repo.info.runner(),
            work_tree: repo.work_tree(),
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
        if let Some(conflicts) = &mut self.conflicts {
            conflicts.poll();
        }
        self.handle(out)
    }

    /// Draw the dialog, question or process window. `keep_open` is "Keep dialog open".
    pub(crate) fn show(&mut self, ctx: &Context, keep_open: bool) -> Outcome {
        let mut out = self.sequencer.show(ctx, keep_open);
        out.merge(self.reset.show(ctx));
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
