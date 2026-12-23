//! The branch entries of the context menus (revision grid, left panel) and of the toolbar's
//! branch button.
//!
//! The grid menu follows `RevisionGridControl.PopulateRefMenus` and `ContextMenuOpening`, the
//! left panel's `LeftPanel/ContextMenu/*MenuItems`. Entries of later phases are shown greyed.

use std::sync::Arc;

use egui::{ScrollArea, Ui};
use gitext_git::{GitRef, RefKind, Revision};
use gitext_ui::{Icon, widgets};

use crate::Action;
use crate::branch_ops::BranchCommand;
use crate::copy_menu;
use crate::remote_ops::RemoteCommand;
use crate::tag_menu;
use crate::ui_chrome::{disabled_submenu, menu_item, menu_separator, submenu};

/// GE lists at most 100 branches under its toolbar button.
const DROPDOWN_LIMIT: usize = 100;

/// An entry that asks for `command` when clicked.
fn entry(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    shortcut: Option<&str>,
    actions: &mut Vec<Action>,
    command: impl FnOnce() -> BranchCommand,
) {
    if menu_item(ui, Some(icon), text, shortcut, true).clicked() {
        actions.push(Action::Branch(command()));
        ui.close();
    }
}

fn inert(ui: &mut Ui, icon: Option<Icon>, text: &str) {
    menu_item(ui, icon, text, None, false);
}

fn branch_icon(r: &GitRef) -> Icon {
    if r.kind == RefKind::RemoteBranch {
        Icon::BranchRemote
    } else {
        Icon::BranchLocal
    }
}

fn delete_remote(r: &GitRef) -> Action {
    Action::Remote(RemoteCommand::DeleteBranch {
        name: r.short_name().to_owned(),
    })
}

/// The rows of a submenu, in a scroll area if there are many.
fn long_list(ui: &mut Ui, len: usize, add: impl FnOnce(&mut Ui)) {
    if len <= 20 {
        add(ui);
    } else {
        widgets::scroll_area(ui, ScrollArea::vertical().max_height(440.0), add);
    }
}

/// The menu of the commit `rev` in the grid, whose full message is `message`. With `clicked` (the ref label that was
/// right-clicked) the branch lists hold that ref only and the advanced entries move into
/// "Other actions".
pub(crate) fn revision_menu(
    ui: &mut Ui,
    rev: &Revision,
    message: &str,
    clicked: Option<&str>,
    actions: &mut Vec<Action>,
) {
    let (id, refs) = (rev.id, &rev.refs);
    let branch = |r: &&Arc<GitRef>| {
        matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
            && !r.is_remote_head()
            && clicked.is_none_or(|name| r.short_name() == name)
    };
    let locals: Vec<&Arc<GitRef>> = refs
        .iter()
        .filter(branch)
        .filter(|r| r.kind == RefKind::LocalBranch)
        .collect();
    let remotes: Vec<&Arc<GitRef>> = refs
        .iter()
        .filter(branch)
        .filter(|r| r.kind == RefKind::RemoteBranch)
        .collect();
    let others: Vec<&Arc<GitRef>> = locals
        .iter()
        .copied()
        .filter(|r| !r.is_checked_out)
        .collect();
    let holds_current = refs.iter().any(|r| r.is_checked_out);

    copy_menu::revision_submenu(ui, rev, message);
    menu_separator(ui);
    if !others.is_empty() || !remotes.is_empty() {
        submenu(ui, Some(Icon::BranchCheckout), "Checkout branch...", |ui| {
            long_list(ui, others.len() + remotes.len(), |ui| {
                for r in &others {
                    entry(ui, branch_icon(r), r.short_name(), None, actions, || {
                        BranchCommand::Checkout {
                            branch: Some(r.short_name().to_owned()),
                            remote: false,
                        }
                    });
                }
                if !others.is_empty() && !remotes.is_empty() {
                    menu_separator(ui);
                }
                for r in &remotes {
                    entry(ui, branch_icon(r), r.short_name(), None, actions, || {
                        BranchCommand::Checkout {
                            branch: Some(r.short_name().to_owned()),
                            remote: true,
                        }
                    });
                }
            });
        });
    }
    inert(ui, Some(Icon::Merge), "Merge into current branch...");
    inert(ui, Some(Icon::Rebase), "Rebase current branch on");
    inert(ui, None, "Reset current branch to here...");
    menu_separator(ui);
    entry(
        ui,
        Icon::BranchCreate,
        "Create new branch here...",
        Some("Ctrl+B"),
        actions,
        || BranchCommand::Create { start: Some(id) },
    );
    if clicked.is_none() {
        inert(ui, None, "Reset another branch to here...");
    }
    if !locals.is_empty() {
        submenu(ui, Some(Icon::Renamed), "Rename branch...", |ui| {
            long_list(ui, locals.len(), |ui| {
                for r in &locals {
                    entry(ui, branch_icon(r), r.short_name(), None, actions, || {
                        BranchCommand::Rename {
                            name: r.short_name().to_owned(),
                        }
                    });
                }
            });
        });
    }
    if !others.is_empty() || !remotes.is_empty() {
        submenu(ui, Some(Icon::BranchDelete), "Delete branch...", |ui| {
            long_list(ui, others.len() + remotes.len(), |ui| {
                for r in &others {
                    entry(ui, branch_icon(r), r.short_name(), None, actions, || {
                        BranchCommand::Delete {
                            names: vec![r.short_name().to_owned()],
                        }
                    });
                }
                if !others.is_empty() && !remotes.is_empty() {
                    menu_separator(ui);
                }
                for r in &remotes {
                    if menu_item(ui, Some(branch_icon(r)), r.short_name(), None, true).clicked() {
                        actions.push(delete_remote(r));
                        ui.close();
                    }
                }
            });
        });
    } else if holds_current {
        disabled_submenu(ui, Some(Icon::BranchDelete), "Delete branch...");
    }
    let tags: Vec<&str> = refs
        .iter()
        .filter(|r| r.kind == RefKind::Tag && clicked.is_none_or(|name| r.short_name() == name))
        .map(|r| r.short_name())
        .collect();
    tag_menu::delete_submenu(ui, &tags, actions);
    menu_separator(ui);
    let mut advanced = |ui: &mut Ui| {
        tag_menu::create_here(ui, id, actions);
        entry(
            ui,
            Icon::BranchCheckout,
            "Checkout this commit...",
            None,
            actions,
            || BranchCommand::CheckoutRevision { rev: Some(id) },
        );
        inert(ui, None, "Revert this commit...");
        inert(ui, Some(Icon::CherryPick), "Cherry pick this commit...");
        inert(ui, None, "Archive this commit...");
    };
    if clicked.is_none() {
        advanced(ui);
    } else {
        submenu(ui, None, "Other actions", advanced);
    }
}

/// The menu of a local or remote-tracking branch in the left panel.
pub(crate) fn tree_menu(ui: &mut Ui, r: &GitRef, actions: &mut Vec<Action>) {
    let name = r.short_name();
    let remote = r.kind == RefKind::RemoteBranch;
    let checkout = if remote {
        "Checkout remote branch..."
    } else {
        "Checkout branch..."
    };
    if r.is_checked_out {
        inert(ui, Some(Icon::BranchCheckout), checkout);
    } else {
        entry(ui, Icon::BranchCheckout, checkout, None, actions, || {
            BranchCommand::Checkout {
                branch: Some(name.to_owned()),
                remote,
            }
        });
    }
    inert(ui, Some(Icon::Merge), "Merge into current branch...");
    inert(
        ui,
        Some(Icon::Rebase),
        if remote {
            "Rebase current branch on this remote branch..."
        } else {
            "Rebase current branch on this branch..."
        },
    );
    entry(ui, Icon::Branch, "Create branch...", None, actions, || {
        BranchCommand::Create {
            start: Some(r.target),
        }
    });
    inert(ui, None, "Reset current branch to here...");
    menu_separator(ui);
    if remote {
        let delete = "Delete remote branch...";
        if menu_item(ui, Some(Icon::BranchDelete), delete, None, true).clicked() {
            actions.push(delete_remote(r));
            ui.close();
        }
        return;
    }
    entry(ui, Icon::Renamed, "Rename branch...", None, actions, || {
        BranchCommand::Rename {
            name: name.to_owned(),
        }
    });
    if r.is_checked_out {
        inert(ui, Some(Icon::BranchDelete), "Delete branch...");
    } else {
        entry(
            ui,
            Icon::BranchDelete,
            "Delete branch...",
            None,
            actions,
            || BranchCommand::Delete {
                names: vec![name.to_owned()],
            },
        );
    }
}

/// The drop-down of the toolbar's branch button (`FormBrowse.CurrentBranchDropDownOpening`).
pub(crate) fn branch_dropdown(ui: &mut Ui, refs: &[Arc<GitRef>], actions: &mut Vec<Action>) {
    entry(
        ui,
        Icon::BranchCheckout,
        "Checkout branch...",
        Some("Ctrl+."),
        actions,
        || BranchCommand::Checkout {
            branch: None,
            remote: false,
        },
    );
    menu_separator(ui);
    let locals: Vec<&Arc<GitRef>> = refs
        .iter()
        .filter(|r| r.kind == RefKind::LocalBranch)
        .take(DROPDOWN_LIMIT)
        .collect();
    long_list(ui, locals.len(), |ui| {
        for r in &locals {
            entry(ui, Icon::Branch, r.short_name(), None, actions, || {
                BranchCommand::Checkout {
                    branch: Some(r.short_name().to_owned()),
                    remote: false,
                }
            });
        }
    });
}
