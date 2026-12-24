//! What ties "Remote repositories" and the worktree actions into the main window: when they may
//! start, what they keep from starting, and what follows them.

use std::path::Path;

use egui::Context;
use gitext_ui::Icon;

use crate::remotes_ops::{self, RemotesCommand, RemotesOps};
use crate::stash_ops::StashCommand;
use crate::worktree_ops::{self, WorktreeCommand, WorktreeOps};
use crate::{Action, Dialog, GitExtApp};

#[derive(Default)]
pub(crate) struct Manage {
    pub(crate) remotes: RemotesOps,
    pub(crate) worktrees: WorktreeOps,
}

impl Manage {
    /// Whether a dialog, a question or a command of these is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.remotes.is_active() || self.worktrees.is_active()
    }

    /// Stop every running command and wait for it.
    pub(crate) fn shutdown(&mut self) {
        self.remotes.shutdown();
    }

    /// Something else lies over the windows: they appear anew afterwards.
    pub(crate) fn hidden(&mut self) {
        self.remotes.hidden();
    }
}

impl GitExtApp {
    /// Whether a command of the remotes or worktree dialogs is running.
    pub fn is_manage_busy(&self) -> bool {
        self.manage.remotes.is_busy() || self.manage.worktrees.is_busy()
    }

    /// Whether `action` has to wait for the remotes or worktree action in progress.
    pub(crate) fn manage_blocks(&self, action: &Action) -> bool {
        let changes = matches!(
            action,
            Action::Branch(_)
                | Action::Remote(_)
                | Action::ResetChanges(_)
                | Action::Operation(_)
                | Action::Tag(_)
                | Action::Clone
        ) || matches!(action, Action::Stash(c) if !matches!(c, StashCommand::Window(_)));
        changes && (self.manage.is_active() || self.settings.is_some())
    }

    /// Whether nothing else is in progress.
    pub(crate) fn free_to_manage(&self) -> bool {
        self.dialog.is_none()
            && self.settings.is_none()
            && !self.manage.is_active()
            && !self.branches.is_active()
            && !self.remotes.is_active()
            && !self.reset.is_active()
            && !self.stash.is_active()
            && !self.tags.is_active()
            && !self.ops.is_active()
            && !self.clone.is_active()
            && !self.windows.is_stash_busy()
            && !self.repo_ops.is_active()
    }

    pub(crate) fn remotes_command(&mut self, ctx: &Context, command: RemotesCommand) {
        if !self.free_to_manage() {
            // "Manage remotes" closed its dialog already: bring that back.
            if let RemotesCommand::Manage {
                then: Some(command),
                ..
            } = command
            {
                self.apply(ctx, vec![Action::Remote(command)]);
            }
            return;
        }
        let confirm = self.remotes.prefs.confirm_fetch_prune;
        if let Some(r) = &self.repo {
            let outcome = self.manage.remotes.run(ctx, r, command, confirm);
            self.after_remotes(ctx, outcome);
        }
    }

    pub(crate) fn worktree_command(&mut self, ctx: &Context, command: WorktreeCommand) {
        match command {
            WorktreeCommand::Open(path) => self.open_worktree(ctx, &path),
            // Reading the list changes nothing.
            command if command == WorktreeCommand::ReadList || self.free_to_manage() => {
                if let Some(r) = &self.repo {
                    let outcome = self.manage.worktrees.run(ctx, r, command);
                    self.after_worktrees(ctx, outcome);
                }
            }
            _ => {}
        }
    }

    /// Switch the browse window to the work tree at `path`.
    fn open_worktree(&mut self, ctx: &Context, path: &Path) {
        if path.is_dir() {
            self.apply(ctx, vec![Action::OpenPath(path.to_owned())]);
        } else {
            self.dialog = Some(Dialog::Message {
                title: "Worktrees".to_owned(),
                text: format!("Worktree directory not found: {}", path.display()),
                icon: Icon::Warning,
            });
            ctx.request_repaint();
        }
    }

    /// Take over finished background work.
    pub(crate) fn poll_manage(&mut self, ctx: &Context) {
        let work_tree = self.repo.as_ref().map(|r| r.info.root());
        self.manage.remotes.retain(work_tree);
        self.manage.worktrees.retain(work_tree);
        let outcome = self.manage.remotes.poll();
        self.after_remotes(ctx, outcome);
        let outcome = self.manage.worktrees.poll();
        self.after_worktrees(ctx, outcome);
    }

    /// Draw their dialogs.
    pub(crate) fn show_manage(&mut self, ctx: &Context) {
        let keep_open = self.remotes.prefs.keep_dialog_open;
        let (outcome, keep) = self.manage.remotes.show(ctx, keep_open);
        if let Some(keep) = keep {
            self.remotes.set_keep_dialog_open(keep);
        }
        self.after_remotes(ctx, outcome);
        let outcome = self.manage.worktrees.show(ctx);
        self.after_worktrees(ctx, outcome);
    }

    /// Branches, remotes or their refs changed.
    fn repository_changed(&mut self, ctx: &Context) {
        if let Some(r) = &mut self.repo {
            r.reload_after_commit();
        }
        self.windows.reload();
        ctx.request_repaint();
    }

    fn show_message(&mut self, ctx: &Context, message: (&'static str, String, Icon)) {
        let (title, text, icon) = message;
        self.dialog = Some(Dialog::Message {
            title: title.to_owned(),
            text,
            icon,
        });
        ctx.request_repaint();
    }

    fn after_remotes(&mut self, ctx: &Context, outcome: remotes_ops::Outcome) {
        if outcome.changed {
            self.repository_changed(ctx);
        }
        if let Some(message) = outcome.message {
            self.show_message(ctx, message);
        }
        // Back to the pull or push dialog the remotes were managed from.
        if let Some(command) = outcome.then {
            self.apply(ctx, vec![Action::Remote(command)]);
        }
    }

    fn after_worktrees(&mut self, ctx: &Context, outcome: worktree_ops::Outcome) {
        if outcome.changed {
            self.repository_changed(ctx);
        }
        if let Some(message) = outcome.message {
            self.show_message(ctx, message);
        }
        if let Some(path) = outcome.open {
            self.open_worktree(ctx, &path);
        }
    }
}
