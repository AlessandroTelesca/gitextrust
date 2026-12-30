//! What a bare repository cannot do: GE's `GitModule.IsBareRepository`.
//!
//! A bare repository has no working directory. Every command enum of the menus says here which of
//! its commands want one ([`Action::needs_work_tree`]). `GitExtApp::apply` drops those in a bare
//! repository, so no key, double click or menu entry gets through, and the menus grey them with
//! [`REASON`] ([`menu_item`]).
//!
//! A new action or command **opts in** here: the `match`es have no wildcard, so it does not
//! compile until it is sorted. A menu entry of its own uses [`menu_item`] with the answer, a
//! button of its own [`blocks`].

use egui::{Context, Id, Response, Ui};
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::Action;
use crate::branch_ops::BranchCommand;
use crate::config::PullAction;
use crate::ops::OpCommand;
use crate::remote_ops::RemoteCommand;
use crate::ui_chrome;

/// Why an entry is greyed.
pub(crate) const REASON: &str = "Not available in a bare repository: it has no working directory.";

impl Action {
    /// Whether this cannot be done without a working directory.
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            // GE has no submodules in a bare repository.
            Action::OpenCommit
            | Action::ResetChanges(_)
            | Action::Stash(_)
            | Action::Submodule(_) => true,
            Action::Branch(command) => command.needs_work_tree(),
            Action::External(command) => command.needs_work_tree(),
            Action::Remote(command) => command.needs_work_tree(),
            Action::Operation(command) => command.needs_work_tree(),
            Action::Upkeep(command) => command.needs_work_tree(),
            Action::Plugin(command) => command.needs_work_tree(),
            // Nothing of the plugin needs one: a bare repository fetches, and is not checked out.
            Action::GitHub(_) => false,
            // Tags, remotes and worktrees live in the repository itself, and the filters only
            // say what of it is listed.
            Action::Tag(_) | Action::Remotes(_) | Action::Worktree(_) | Action::Filter(_) => false,
            // What the window shows and where, and what is selected.
            Action::View(_) | Action::Layout(_) | Action::Navigate(_) => false,
            Action::CheckForUpdates | Action::FilterForRef(_) => false,
            Action::OpenDialog
            | Action::OpenPath(_)
            | Action::CloseRepo
            | Action::Refresh
            | Action::ClearRecent
            | Action::Exit
            | Action::About
            | Action::Settings
            | Action::ToggleLeftPanel
            | Action::GoTo(_)
            | Action::Clone
            | Action::Theme(_)
            | Action::Repos(_)
            | Action::Build(_) => false,
        }
    }
}

impl BranchCommand {
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            BranchCommand::Checkout { .. } | BranchCommand::CheckoutRevision { .. } => true,
            BranchCommand::Create { .. }
            | BranchCommand::Delete { .. }
            | BranchCommand::Rename { .. } => false,
        }
    }
}

impl RemoteCommand {
    /// A pull is a fetch only: the default action becomes one (see [`without_work_tree`]), the
    /// entries that merge or rebase are off.
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            RemoteCommand::Pull(action) => without_work_tree(*action) != *action,
            RemoteCommand::PullDialog
            | RemoteCommand::PullDefault
            | RemoteCommand::Push { .. }
            | RemoteCommand::Reopen { .. }
            | RemoteCommand::DeleteBranch { .. }
            | RemoteCommand::SetDefaultPull(_) => false,
            // "Commit & push" of the commit window, which a bare repository has not.
            RemoteCommand::CommitPush { .. } => true,
        }
    }
}

impl OpCommand {
    /// All of them: they merge into, rewrite or check out the working directory. "Reset another
    /// branch" only moves a ref, but GE offers none of its resets in a bare repository.
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            OpCommand::Merge { .. }
            | OpCommand::CherryPick { .. }
            | OpCommand::Revert { .. }
            | OpCommand::ResetCurrent { .. }
            | OpCommand::ResetAnother { .. }
            | OpCommand::ResolveConflicts
            | OpCommand::Rebase(_)
            | OpCommand::RebaseTodo
            | OpCommand::SaveAutostash
            | OpCommand::OfferResolve { .. }
            | OpCommand::Continue(_)
            | OpCommand::Skip(_)
            | OpCommand::Abort(_)
            | OpCommand::EndAndKeep(_)
            // "Reset changes", "Clean working directory" and "Undo last commit". The last one
            // would only move the branch, but GE greys it too.
            | OpCommand::Discard(_) => true,
            OpCommand::Tool(command) => command.needs_work_tree(),
        }
    }
}

/// The pull action a bare repository has in place of `action`: a fetch for a merge or rebase.
pub(crate) fn without_work_tree(action: PullAction) -> PullAction {
    match action {
        PullAction::Merge | PullAction::Rebase => PullAction::Fetch,
        other => other,
    }
}

fn key() -> Id {
    Id::unique("bare_repository")
}

/// Tell the menus, once a frame and before they are drawn, whether the repository shown is bare.
pub(crate) fn set_shown(ctx: &Context, bare: bool) {
    ctx.data_mut(|d| d.insert_temp(key(), bare));
}

/// Whether what `needs_work_tree` cannot be done with the repository shown.
pub(crate) fn blocks(ctx: &Context, needs_work_tree: bool) -> bool {
    needs_work_tree && ctx.data(|d| d.get_temp(key())).unwrap_or(false)
}

/// A dropdown item that is greyed, with the reason, where a bare repository cannot do it.
pub(crate) fn menu_item(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    enabled: bool,
    needs_work_tree: bool,
) -> Response {
    let blocked = blocks(ui.ctx(), needs_work_tree);
    let response = ui_chrome::menu_item(ui, icon, text, shortcut, enabled && !blocked);
    if blocked {
        response.on_hover_text(tr(REASON))
    } else {
        response
    }
}
