//! What ties "Remote repositories", the worktree and submodule actions and `upkeep` into the main
//! window: when they may start, what they keep from starting, and what follows them.

use gitext_i18n::{tr, trf};
use std::path::Path;
use std::sync::Arc;

use egui::{Context, ViewportId};
use gitext_git::{ObjectId, discover};
use gitext_ui::Icon;

use crate::config::ConfigDir;
use crate::ops::Target;
use crate::remotes_ops::{self, RemotesCommand, RemotesOps};
use crate::stash_ops::StashCommand;
use crate::submodule_ops::{self, Ask, SubmoduleCommand, SubmoduleOps};
use crate::upkeep::{Upkeep, UpkeepCommand};
use crate::worktree_ops::{self, WorktreeCommand, WorktreeOps};
use crate::{Action, Dialog, GitExtApp};

pub(crate) struct Manage {
    pub(crate) remotes: RemotesOps,
    pub(crate) worktrees: WorktreeOps,
    pub(crate) submodules: SubmoduleOps,
    pub(crate) upkeep: Upkeep,
}

impl Manage {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        Self {
            remotes: RemotesOps::default(),
            worktrees: WorktreeOps::default(),
            submodules: SubmoduleOps::new(config_dir),
            upkeep: Upkeep::default(),
        }
    }

    /// Whether a dialog, a question or a command of these is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.remotes.is_active()
            || self.worktrees.is_active()
            || self.submodules.is_active()
            || self.upkeep.is_active()
    }

    /// Stop every running command and wait for it.
    pub(crate) fn shutdown(&mut self) {
        self.remotes.shutdown();
        self.submodules.shutdown();
        self.upkeep.shutdown();
    }

    /// Something else lies over the windows: they appear anew afterwards.
    pub(crate) fn hidden(&mut self) {
        self.remotes.hidden();
        self.submodules.hidden();
        self.upkeep.hidden();
    }
}

impl GitExtApp {
    /// Whether a command of the remotes, worktree, submodule or maintenance dialogs is running.
    pub fn is_manage_busy(&self) -> bool {
        self.manage.remotes.is_busy()
            || self.manage.worktrees.is_busy()
            || self.manage.submodules.is_busy()
            || self.manage.upkeep.is_busy()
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
        changes
            && (self.manage.is_active()
                || self.plugins.is_active()
                || self.github.is_active()
                || self.builds.is_active()
                || self.settings.is_some())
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
            && !self.plugins.is_active()
            && !self.github.is_active()
            && !self.builds.is_active()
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

    fn submodule_target(&self, ctx: &Context) -> Option<Target> {
        let info = &self.repo.as_ref()?.info;
        let work_tree = info.work_tree.clone()?;
        let wake = ctx.clone();
        Some(Target {
            runner: info.runner(),
            work_tree,
            wake: Arc::new(move || wake.request_repaint_of(ViewportId::ROOT)),
        })
    }

    pub(crate) fn submodule_command(&mut self, ctx: &Context, command: SubmoduleCommand) {
        // Looking at another project changes nothing.
        let looks = matches!(
            command,
            SubmoduleCommand::Commit(_)
                | SubmoduleCommand::Open { .. }
                | SubmoduleCommand::OpenNew(_)
        );
        if (looks || self.free_to_manage())
            && let Some(target) = self.submodule_target(ctx)
        {
            let outcome = self.manage.submodules.run(ctx, target, command);
            self.after_submodules(ctx, outcome);
        }
    }

    /// The repository shown was checked out or pulled.
    pub(crate) fn update_submodules_after_checkout(&mut self, ctx: &Context) {
        if let Some(target) = self.submodule_target(ctx) {
            let outcome = self.manage.submodules.after_checkout(target);
            self.after_submodules(ctx, outcome);
        }
    }

    fn after_submodules(&mut self, ctx: &Context, outcome: submodule_ops::Outcome) {
        if outcome.changed {
            self.repository_changed(ctx);
        }
        if let Some(message) = outcome.message {
            self.show_message(ctx, message);
        }
        if let Some(work_tree) = outcome.commit {
            self.commit_in(ctx, &work_tree);
        }
        if let Some((work_tree, select)) = outcome.open {
            self.open_submodule(ctx, &work_tree, select);
        }
    }

    /// Open the commit dialog of the work tree at `dir`.
    fn commit_in(&mut self, ctx: &Context, dir: &Path) {
        match discover(dir) {
            Ok(info) => {
                let config_dir = self.options.config_dir.clone();
                self.windows.open_commit(ctx, &info, config_dir);
            }
            Err(e) => self.show_message(ctx, (tr("Commit"), e.to_string(), Icon::Warning)),
        }
    }

    /// Show the project at `dir` in this window, `select` selected.
    fn open_submodule(&mut self, ctx: &Context, dir: &Path, select: Option<ObjectId>) {
        self.apply(ctx, vec![Action::OpenPath(dir.to_owned())]);
        let same = |a: &Path| a.canonicalize().ok() == dir.canonicalize().ok();
        if let (Some(id), Some(r)) = (select, &mut self.repo)
            && same(r.info.root())
        {
            r.preselect(id);
        }
    }

    /// Switch the browse window to the work tree at `path`.
    fn open_worktree(&mut self, ctx: &Context, path: &Path) {
        if path.is_dir() {
            self.apply(ctx, vec![Action::OpenPath(path.to_owned())]);
        } else {
            self.dialog = Some(Dialog::Message {
                title: tr("Worktrees").to_owned(),
                text: trf("Worktree directory not found: {0}", &[&path.display()]),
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
        self.manage.submodules.retain(work_tree);
        self.manage.upkeep.retain(work_tree);
        let outcome = self.manage.remotes.poll();
        self.after_remotes(ctx, outcome);
        let outcome = self.manage.worktrees.poll();
        self.after_worktrees(ctx, outcome);
        let outcome = self.manage.submodules.poll();
        self.after_submodules(ctx, outcome);
        for ask in submodule_ops::take_asks(ctx) {
            match ask {
                Ask::Commit(dir) => self.commit_in(ctx, &dir),
                Ask::NotStarted(why) => {
                    self.show_message(ctx, (tr("Submodules"), why, Icon::Warning));
                }
                Ask::Staged(work_tree, error) => {
                    if let Some(r) = &mut self.repo
                        && r.info.root() == work_tree
                    {
                        r.refresh_status();
                    }
                    self.windows.reload();
                    if let Some(error) = error {
                        let text = trf("The submodule was not staged: {0}", &[&error]);
                        self.show_message(ctx, (tr("Stage in superproject"), text, Icon::Warning));
                    }
                }
            }
        }
        let outcome = self.manage.upkeep.poll();
        self.after_upkeep(ctx, outcome);
        // The tag or branch dialog opened from the lost objects is done with.
        if !self.tags.is_active() && !self.branches.is_active() && self.dialog.is_none() {
            self.manage.upkeep.take_back();
        }
        // "Add file to .gitignore" of the Diff tab.
        if let Some((file, path)) = self.repo.as_mut().and_then(|r| r.browse.diff.ignore.take()) {
            self.upkeep_command(ctx, UpkeepCommand::AddToIgnore(file, path));
        }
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
        // The question after a checkout waits for what the checkout still has to say.
        let free = self.dialog.is_none()
            && self.settings.is_none()
            && !self.branches.is_active()
            && !self.remotes.is_active()
            && !self.ops.is_active();
        let keep_open = self.remotes.prefs.keep_dialog_open;
        let (outcome, keep) = self.manage.submodules.show(ctx, keep_open, free);
        if let Some(keep) = keep {
            self.remotes.set_keep_dialog_open(keep);
        }
        self.after_submodules(ctx, outcome);
        let keep_open = self.remotes.prefs.keep_dialog_open;
        let (outcome, keep) = self.manage.upkeep.show(ctx, keep_open);
        if let Some(keep) = keep {
            self.remotes.set_keep_dialog_open(keep);
        }
        self.after_upkeep(ctx, outcome);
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
