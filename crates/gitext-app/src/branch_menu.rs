//! The branch entries of the context menus (revision grid, left panel) and of the toolbar's
//! branch button.
//!
//! The grid menu follows `RevisionGridControl.PopulateRefMenus` and `ContextMenuOpening`, the
//! left panel's `LeftPanel/ContextMenu/*MenuItems`. What does not apply to the checked-out branch is
//! greyed.

use gitext_i18n::tr;
use std::sync::Arc;

use egui::{ScrollArea, Ui};
use gitext_git::{BisectMark, GitRef, ObjectId, RefKind, Revision};
use gitext_ui::{Icon, widgets};

use crate::Action;
use crate::bare;
use crate::branch_ops::BranchCommand;
use crate::copy_menu;
use crate::filter_ops;
use crate::history_tools::ToolCommand;
use crate::ops::{self, OpCommand};
use crate::rebase_dialog::{self, RebaseMode, RebaseStart};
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
    let command = command();
    let needs = command.needs_work_tree();
    if bare::menu_item(ui, Some(icon), text, shortcut, true, needs).clicked() {
        actions.push(Action::Branch(command));
        ui.close();
    }
}

/// The commit's "Merge into current branch...": its branches and tags but the current one, or
/// else the commit itself. git is handed their [`git_name`](GitRef::git_name), as a local
/// branch or a tag may have the name of the one picked.
fn merge_entry(ui: &mut Ui, id: ObjectId, targets: &[&Arc<GitRef>], actions: &mut Vec<Action>) {
    let text = tr("Merge into current branch...");
    let merge = |branch: &str| OpCommand::Merge {
        branch: Some(branch.to_owned()),
    };
    match targets {
        [] => {
            let command = Some(merge(&id.to_hex()));
            ops::menu_entry(ui, Some(Icon::Merge), text, None, actions, command);
        }
        [only] => {
            let command = Some(merge(only.git_name()));
            ops::menu_entry(ui, Some(Icon::Merge), text, None, actions, command);
        }
        several => submenu(ui, Some(Icon::Merge), text, |ui| {
            long_list(ui, several.len(), |ui| {
                for r in several {
                    let name = r.git_name();
                    let command = Some(merge(name));
                    ops::menu_entry(ui, Some(branch_icon(r)), name, None, actions, command);
                }
            });
        }),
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

/// The commit's "Rebase current branch on": right away, to the todo list, or with the dialog.
fn rebase_submenu(ui: &mut Ui, id: ObjectId, onto: Option<String>, actions: &mut Vec<Action>) {
    let text = tr("Rebase current branch on");
    let bare = bare::blocks(ui.ctx(), true);
    let Some(onto) = onto.filter(|_| !bare) else {
        let row = disabled_submenu(ui, Some(Icon::Rebase), text);
        if bare {
            row.on_hover_text(tr(bare::REASON));
        }
        return;
    };
    submenu(ui, Some(Icon::Rebase), text, |ui| {
        let start = |mode| {
            Some(OpCommand::Rebase(RebaseStart {
                onto: onto.clone(),
                at: Some(id),
                mode,
            }))
        };
        let now = start(RebaseMode::Now);
        ops::menu_entry(ui, None, tr("Selected commit"), None, actions, now);
        let edit = start(RebaseMode::Interactive);
        let text = tr("Selected commit interactively...");
        ops::menu_entry(ui, None, text, None, actions, edit);
        menu_separator(ui);
        let dialog = start(RebaseMode::Dialog);
        let text = tr("Selected commit with advanced options...");
        ops::menu_entry(ui, None, text, None, actions, dialog);
    });
}

/// The rows of a submenu, in a scroll area if there are many.
fn long_list(ui: &mut Ui, len: usize, add: impl FnOnce(&mut Ui)) {
    if len <= 20 {
        add(ui);
    } else {
        widgets::scroll_area(ui, ScrollArea::vertical().max_height(440.0), add);
    }
}

/// What the grid's menu needs to know besides the commit.
pub(crate) struct Picked<'a> {
    /// The revisions selected in the grid, the clicked one among them.
    pub(crate) selection: &'a [ObjectId],
    pub(crate) bisecting: bool,
}

/// GE's entries while a bisect runs, on top of the menu.
fn bisect_entries(ui: &mut Ui, commit: ObjectId, actions: &mut Vec<Action>) {
    for (icon, text, mark) in [
        (Icon::BisectBad, tr("Mark revision as bad"), BisectMark::Bad),
        (
            Icon::BisectGood,
            tr("Mark revision as good"),
            BisectMark::Good,
        ),
        (Icon::BisectSkip, tr("Skip revision"), BisectMark::Skip),
    ] {
        let command = Some(OpCommand::Tool(ToolCommand::BisectMark { mark, commit }));
        ops::menu_entry(ui, Some(icon), text, None, actions, command);
    }
    let stop = Some(OpCommand::Tool(ToolCommand::BisectStop));
    ops::menu_entry(ui, None, tr("Stop bisect"), None, actions, stop);
    menu_separator(ui);
}

/// The menu of the commit `rev` in the grid, whose full message is `message`. With `clicked` (the
/// full name of the ref whose label was right-clicked) the branch lists hold that ref only and the advanced entries move into
/// "Other actions".
pub(crate) fn revision_menu(
    ui: &mut Ui,
    rev: &Revision,
    message: &str,
    clicked: Option<&str>,
    picked: &Picked<'_>,
    actions: &mut Vec<Action>,
) {
    let (id, refs) = (rev.id, &rev.refs);
    let branch = |r: &&Arc<GitRef>| {
        matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
            && !r.is_remote_head()
            && clicked.is_none_or(|name| r.full_name == name)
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

    if picked.bisecting {
        bisect_entries(ui, id, actions);
    }
    copy_menu::revision_submenu(ui, rev, message);
    menu_separator(ui);
    // Submenus of nothing but what wants a working directory are greyed as a whole.
    let bare = bare::blocks(ui.ctx(), true);
    if bare {
        let checkout = (Icon::BranchCheckout, tr("Checkout branch..."));
        for (icon, text) in [checkout, (Icon::Merge, tr("Merge into current branch..."))] {
            disabled_submenu(ui, Some(icon), text).on_hover_text(tr(bare::REASON));
        }
    } else if !others.is_empty() || !remotes.is_empty() {
        submenu(
            ui,
            Some(Icon::BranchCheckout),
            tr("Checkout branch..."),
            |ui| {
                long_list(ui, others.len() + remotes.len(), |ui| {
                    for r in &others {
                        entry(ui, branch_icon(r), r.git_name(), None, actions, || {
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
                        entry(ui, branch_icon(r), r.git_name(), None, actions, || {
                            BranchCommand::Checkout {
                                branch: Some(r.short_name().to_owned()),
                                remote: true,
                            }
                        });
                    }
                });
            },
        );
    }
    let targets: Vec<&Arc<GitRef>> = refs
        .iter()
        .filter(|r| r.kind == RefKind::Tag && clicked.is_none_or(|name| r.full_name == name))
        .chain(others.iter().chain(&remotes).copied())
        .collect();
    if !bare && (!targets.is_empty() || !holds_current) {
        merge_entry(ui, id, &targets, actions);
    }
    // As GE: the first of its tags and other branches, else the commit unless HEAD is on it.
    let onto = targets
        .first()
        .map(|r| r.git_name().to_owned())
        .or_else(|| (!holds_current).then(|| id.to_hex().to_string()));
    rebase_submenu(ui, id, onto, actions);
    let reset = Some(OpCommand::ResetCurrent { commit: id });
    let text = tr("Reset current branch to here...");
    ops::menu_entry(ui, None, text, None, actions, reset);
    menu_separator(ui);
    entry(
        ui,
        Icon::BranchCreate,
        tr("Create new branch here..."),
        Some("Ctrl+B"),
        actions,
        || BranchCommand::Create { start: Some(id) },
    );
    if clicked.is_none() {
        let reset = Some(OpCommand::ResetAnother { commit: id });
        let text = tr("Reset another branch to here...");
        ops::menu_entry(ui, None, text, None, actions, reset);
    }
    if !locals.is_empty() {
        submenu(ui, Some(Icon::Renamed), tr("Rename branch..."), |ui| {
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
        submenu(ui, Some(Icon::BranchDelete), tr("Delete branch..."), |ui| {
            long_list(ui, others.len() + remotes.len(), |ui| {
                for r in &others {
                    entry(ui, branch_icon(r), r.git_name(), None, actions, || {
                        BranchCommand::Delete {
                            names: vec![r.short_name().to_owned()],
                        }
                    });
                }
                if !others.is_empty() && !remotes.is_empty() {
                    menu_separator(ui);
                }
                for r in &remotes {
                    if menu_item(ui, Some(branch_icon(r)), r.git_name(), None, true).clicked() {
                        actions.push(delete_remote(r));
                        ui.close();
                    }
                }
            });
        });
    } else if holds_current {
        disabled_submenu(ui, Some(Icon::BranchDelete), tr("Delete branch..."));
    }
    let tags: Vec<&str> = refs
        .iter()
        .filter(|r| r.kind == RefKind::Tag && clicked.is_none_or(|name| r.full_name == name))
        .map(|r| r.short_name())
        .collect();
    tag_menu::delete_submenu(ui, &tags, actions);
    menu_separator(ui);
    let mut advanced = |ui: &mut Ui| {
        tag_menu::create_here(ui, id, actions);
        entry(
            ui,
            Icon::BranchCheckout,
            tr("Checkout this commit..."),
            None,
            actions,
            || BranchCommand::CheckoutRevision { rev: Some(id) },
        );
        let revert = Some(OpCommand::Revert { commit: id });
        ops::menu_entry(ui, None, tr("Revert this commit..."), None, actions, revert);
        let pick = Some(OpCommand::CherryPick { commit: id });
        let text = tr("Cherry pick this commit...");
        ops::menu_entry(ui, Some(Icon::CherryPick), text, None, actions, pick);
        // With two revisions picked, the other one is what the archive's files changed since.
        let base = match picked.selection {
            [a, b] if *a == id => Some(*b),
            [a, b] if *b == id => Some(*a),
            _ => None,
        };
        let archive = ToolCommand::Archive {
            revision: Some(id),
            base,
        };
        let archive = Some(OpCommand::Tool(archive));
        let text = tr("Archive this commit...");
        ops::menu_entry(
            ui,
            Some(Icon::ArchiveRevision),
            text,
            None,
            actions,
            archive,
        );
    };
    if clicked.is_none() {
        advanced(ui);
    } else {
        submenu(ui, None, tr("Other actions"), advanced);
    }
}

/// The menu of a local or remote-tracking branch in the left panel.
pub(crate) fn tree_menu(ui: &mut Ui, r: &GitRef, actions: &mut Vec<Action>) {
    filter_ops::filter_for_item(ui, r, actions);
    let name = r.short_name();
    let remote = r.kind == RefKind::RemoteBranch;
    let checkout = if remote {
        tr("Checkout remote branch...")
    } else {
        tr("Checkout branch...")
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
    let merge = (!r.is_checked_out).then(|| OpCommand::Merge {
        branch: Some(r.git_name().to_owned()),
    });
    let text = tr("Merge into current branch...");
    ops::menu_entry(ui, Some(Icon::Merge), text, None, actions, merge);
    let rebase =
        (!r.is_checked_out).then(|| rebase_dialog::dialog_on(r.git_name().to_owned(), r.target));
    let text = if remote {
        tr("Rebase current branch on this remote branch...")
    } else {
        tr("Rebase current branch on this branch...")
    };
    ops::menu_entry(ui, Some(Icon::Rebase), text, None, actions, rebase);
    entry(
        ui,
        Icon::Branch,
        tr("Create branch..."),
        None,
        actions,
        || BranchCommand::Create {
            start: Some(r.target),
        },
    );
    let reset = Some(OpCommand::ResetCurrent { commit: r.target });
    let text = tr("Reset current branch to here...");
    ops::menu_entry(ui, None, text, None, actions, reset);
    menu_separator(ui);
    if remote {
        let delete = tr("Delete remote branch...");
        if menu_item(ui, Some(Icon::BranchDelete), delete, None, true).clicked() {
            actions.push(delete_remote(r));
            ui.close();
        }
        return;
    }
    entry(
        ui,
        Icon::Renamed,
        tr("Rename branch..."),
        None,
        actions,
        || BranchCommand::Rename {
            name: name.to_owned(),
        },
    );
    if r.is_checked_out {
        inert(ui, Some(Icon::BranchDelete), tr("Delete branch..."));
    } else {
        entry(
            ui,
            Icon::BranchDelete,
            tr("Delete branch..."),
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
        tr("Checkout branch..."),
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
