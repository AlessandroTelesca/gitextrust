//! Where the tag actions are reached from: the Commands menu, the grid's menu, the side panel and
//! the hotkeys, and what runs them.

use egui::{Context, InputState, Key, Modifiers, Ui};
use gitext_git::{GitRef, ObjectId};
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::artificial::is_artificial;
use crate::branch_ops::BranchCommand;
use crate::filter_ops;
use crate::ops::{self, OpCommand};
use crate::rebase_dialog;
use crate::tag_ops::{Outcome, TagCommand};
use crate::ui_chrome::{menu_item, menu_separator, submenu};
use crate::{Action, Dialog, GitExtApp, bare};

fn entry(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    action: Action,
    actions: &mut Vec<Action>,
) {
    if bare::menu_item(ui, icon, text, shortcut, true, action.needs_work_tree()).clicked() {
        actions.push(action);
        ui.close();
    }
}

/// "Create tag..." and "Delete tag..." of the Commands menu; `selected` is the selected commit.
pub(crate) fn commands_items(
    ui: &mut Ui,
    has_repo: bool,
    selected: Option<ObjectId>,
    actions: &mut Vec<Action>,
) {
    let create = menu_item(
        ui,
        Some(Icon::TagCreate),
        tr("Create tag..."),
        Some("Ctrl+T"),
        has_repo,
    );
    if create.clicked() {
        actions.push(Action::Tag(TagCommand::Create { target: selected }));
        ui.close();
    }
    let delete = menu_item(
        ui,
        Some(Icon::TagDelete),
        tr("Delete tag..."),
        None,
        has_repo,
    );
    if delete.clicked() {
        actions.push(Action::Tag(TagCommand::Delete { names: Vec::new() }));
        ui.close();
    }
}

/// GE's hotkey for "Create tag".
pub(crate) fn hotkeys(i: &mut InputState, selected: Option<ObjectId>, actions: &mut Vec<Action>) {
    if i.consume_key(Modifiers::COMMAND, Key::T) {
        let target = selected.filter(|&id| !is_artificial(id));
        actions.push(Action::Tag(TagCommand::Create { target }));
    }
}

/// The grid menu's "Create new tag here...".
pub(crate) fn create_here(ui: &mut Ui, commit: ObjectId, actions: &mut Vec<Action>) {
    let action = Action::Tag(TagCommand::Create {
        target: Some(commit),
    });
    let text = tr("Create new tag here...");
    entry(
        ui,
        Some(Icon::TagCreate),
        text,
        Some("Ctrl+T"),
        action,
        actions,
    );
}

/// The grid menu's "Delete tag" with the tags of the commit; nothing if it has none.
pub(crate) fn delete_submenu(ui: &mut Ui, names: &[&str], actions: &mut Vec<Action>) {
    if names.is_empty() {
        return;
    }
    submenu(ui, Some(Icon::TagDelete), tr("Delete tag..."), |ui| {
        for name in names {
            let action = Action::Tag(TagCommand::Delete {
                names: vec![(*name).to_owned()],
            });
            entry(ui, Some(Icon::Tag), name, None, action, actions);
        }
    });
}

/// The menu of a tag in the side panel (`TagMenuItemsStrings`, plus push and details).
pub(crate) fn node_menu(ui: &mut Ui, tag: &GitRef, actions: &mut Vec<Action>) {
    filter_ops::filter_for_item(ui, tag, actions);
    let name = tag.short_name().to_owned();
    let checkout = Action::Branch(BranchCommand::CheckoutRevision {
        rev: Some(tag.target),
    });
    let text = tr("Checkout tag revision...");
    entry(
        ui,
        Some(Icon::BranchCheckout),
        text,
        None,
        checkout,
        actions,
    );
    // `name` is the tag's among the tags; a revision has to say "tag" where a branch is
    // called the same.
    let merge = OpCommand::Merge {
        branch: Some(tag.git_name().to_owned()),
    };
    let text = tr("Merge into current branch...");
    ops::menu_entry(ui, Some(Icon::Merge), text, None, actions, Some(merge));
    let rebase = tr("Rebase current branch on this tag revision...");
    let onto = rebase_dialog::dialog_on(tag.git_name().to_owned(), tag.target);
    ops::menu_entry(ui, Some(Icon::Rebase), rebase, None, actions, Some(onto));
    let branch = Action::Branch(BranchCommand::Create {
        start: Some(tag.target),
    });
    let text = tr("Create branch...");
    entry(ui, Some(Icon::BranchCreate), text, None, branch, actions);
    let reset = OpCommand::ResetCurrent { commit: tag.target };
    let text = tr("Reset current branch to here...");
    ops::menu_entry(ui, None, text, None, actions, Some(reset));
    menu_separator(ui);
    let push = Action::Tag(TagCommand::Push { name: name.clone() });
    entry(ui, Some(Icon::Push), tr("Push tag..."), None, push, actions);
    let details = Action::Tag(TagCommand::Details { name: name.clone() });
    let text = tr("Show tag details...");
    entry(ui, Some(Icon::Information), text, None, details, actions);
    menu_separator(ui);
    let delete = Action::Tag(TagCommand::Delete { names: vec![name] });
    entry(
        ui,
        Some(Icon::TagDelete),
        tr("Delete tag..."),
        None,
        delete,
        actions,
    );
}

impl GitExtApp {
    /// Whether a tag command, or the reading before its dialog, is running.
    pub fn is_tag_busy(&self) -> bool {
        self.tags.is_busy()
    }

    pub(crate) fn tag_command(&mut self, ctx: &Context, command: TagCommand) {
        let Some(r) = &self.repo else { return };
        if self.branches.is_active()
            || self.remotes.is_active()
            || self.reset.is_active()
            || self.stash.is_active()
            || self.ops.is_active()
        {
            return;
        }
        let outcome = self.tags.run(ctx, r, command);
        self.after_tag(ctx, outcome);
    }

    pub(crate) fn after_tag(&mut self, ctx: &Context, outcome: Outcome) {
        if outcome.changed {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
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
    }
}
