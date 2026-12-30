//! The Commands menu.

use egui::Ui;
use gitext_git::ResetScope;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::artificial::is_artificial;
use crate::bare;
use crate::branch_ops::BranchCommand;
use crate::discard_ops::DiscardCommand;
use crate::history_tools::ToolCommand;
use crate::ops::{self, OpCommand};
use crate::remote_ops::RemoteCommand;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator};
use crate::{Action, GitExtApp, rebase_dialog, stash_menu, tag_menu};

pub(super) fn commands_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    // The artificial rows cannot be branched from or checked out.
    let selected = app.repo.as_ref().and_then(|r| r.selected);
    let selected = selected.filter(|&id| !is_artificial(id));
    let current = app
        .repo
        .as_ref()
        .and_then(|r| r.refs.as_ref()?.head.branch_short_name().map(str::to_owned));
    let commit = bare::menu_item(
        ui,
        Some(Icon::CommitClean),
        tr("Commit..."),
        Some("Ctrl+Space"),
        has_repo,
        Action::OpenCommit.needs_work_tree(),
    );
    if commit.clicked() {
        actions.push(Action::OpenCommit);
        ui.close();
    }
    let undo = OpCommand::Discard(DiscardCommand::UndoLastCommit);
    let text = tr("Undo last commit...");
    if bare::menu_item(ui, None, text, None, has_repo, undo.needs_work_tree()).clicked() {
        actions.push(Action::Operation(undo));
        ui.close();
    }
    let pull = menu_item(
        ui,
        Some(Icon::Pull),
        tr("Pull/Fetch..."),
        Some("Ctrl+Down"),
        has_repo,
    );
    if pull.clicked() {
        actions.push(Action::Remote(RemoteCommand::PullDialog));
        ui.close();
    }
    let push = menu_item(
        ui,
        Some(Icon::Push),
        tr("Push..."),
        Some("Ctrl+Up"),
        has_repo,
    );
    if push.clicked() {
        // As GE: with Shift, push at once.
        let now = ui.input(|i| i.modifiers.shift);
        actions.push(Action::Remote(RemoteCommand::Push { now }));
        ui.close();
    }
    menu_separator(ui);
    stash_menu::commands_item(ui, has_repo, actions);
    for (text, command) in [
        (
            tr("Reset changes..."),
            DiscardCommand::Reset(ResetScope::All),
        ),
        (tr("Clean working directory..."), DiscardCommand::Clean),
    ] {
        let command = OpCommand::Discard(command);
        if bare::menu_item(ui, None, text, None, has_repo, command.needs_work_tree()).clicked() {
            actions.push(Action::Operation(command));
            ui.close();
        }
    }
    menu_separator(ui);
    let mut branch = |ui: &mut Ui, icon, text, shortcut, command: Option<BranchCommand>| {
        let enabled = has_repo && command.is_some();
        let needs = command.as_ref().is_some_and(BranchCommand::needs_work_tree);
        if bare::menu_item(ui, icon, text, shortcut, enabled, needs).clicked()
            && let Some(command) = command
        {
            actions.push(Action::Branch(command));
            ui.close();
        }
    };
    branch(
        ui,
        Some(Icon::BranchCreate),
        tr("Create branch..."),
        Some("Ctrl+B"),
        Some(BranchCommand::Create { start: selected }),
    );
    branch(
        ui,
        Some(Icon::BranchDelete),
        tr("Delete branch..."),
        None,
        Some(BranchCommand::Delete { names: Vec::new() }),
    );
    branch(
        ui,
        Some(Icon::Renamed),
        tr("Rename branch..."),
        None,
        current.map(|name| BranchCommand::Rename { name }),
    );
    branch(
        ui,
        Some(Icon::BranchCheckout),
        tr("Checkout branch..."),
        Some("Ctrl+."),
        Some(BranchCommand::Checkout {
            branch: None,
            remote: false,
        }),
    );
    // `branch` holds `actions`: the operation entries are added at the end.
    let mut picked = Vec::new();
    let merge = has_repo.then_some(OpCommand::Merge { branch: None });
    ops::menu_entry(
        ui,
        Some(Icon::Merge),
        tr("Merge branches..."),
        Some("Ctrl+M"),
        &mut picked,
        merge,
    );
    let rebase = has_repo.then(|| rebase_dialog::dialog_for(selected));
    let (text, keys) = (tr("Rebase..."), Some("Ctrl+Shift+E"));
    ops::menu_entry(ui, Some(Icon::Rebase), text, keys, &mut picked, rebase);
    let resolve = has_repo.then_some(OpCommand::ResolveConflicts);
    let text = tr("Solve merge conflicts...");
    ops::menu_entry(ui, Some(Icon::SolveMerge), text, None, &mut picked, resolve);
    menu_separator(ui);
    tag_menu::commands_items(ui, has_repo, selected, &mut picked);
    menu_separator(ui);
    let pick = selected.map(|commit| OpCommand::CherryPick { commit });
    let text = tr("Cherry pick...");
    ops::menu_entry(ui, Some(Icon::CherryPick), text, None, &mut picked, pick);
    // With several revisions picked in the grid; the artificial rows are none.
    let selection = app.repo.as_ref().map_or_else(Vec::new, |r| {
        let mut ids = app.grid.selection(r.selected);
        ids.retain(|&id| !is_artificial(id));
        ids
    });
    let tool = |command| has_repo.then_some(OpCommand::Tool(command));
    let archive = tool(ToolCommand::Archive {
        revision: selected,
        base: match (selected, selection.as_slice()) {
            (Some(id), &[a, b]) => Some(if a == id { b } else { a }),
            _ => None,
        },
    });
    let text = tr("Archive revision...");
    let icon = Some(Icon::ArchiveRevision);
    ops::menu_entry(ui, icon, text, None, &mut picked, archive);
    branch(
        ui,
        None,
        tr("Checkout revision..."),
        None,
        Some(BranchCommand::CheckoutRevision { rev: selected }),
    );
    let bisect = tool(ToolCommand::Bisect {
        selected: selection.clone(),
    });
    let text = tr("Bisect...");
    ops::menu_entry(ui, Some(Icon::Bisect), text, None, &mut picked, bisect);
    let reflog = tool(ToolCommand::Reflog);
    let text = tr("Show reflog...");
    ops::menu_entry(ui, Some(Icon::Book), text, None, &mut picked, reflog);
    menu_separator(ui);
    let format = tool(ToolCommand::FormatPatch {
        selected: selection,
    });
    for (icon, text, command) in [
        (Icon::PatchFormat, tr("Format patch..."), format),
        (
            Icon::PatchApply,
            tr("Apply patch..."),
            tool(ToolCommand::ApplyPatch),
        ),
        (
            Icon::PatchView,
            tr("View patch file..."),
            tool(ToolCommand::ViewPatch),
        ),
    ] {
        ops::menu_entry(ui, Some(icon), text, None, &mut picked, command);
    }
    actions.append(&mut picked);
}
