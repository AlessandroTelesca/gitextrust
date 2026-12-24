//! The Repository menu.

use egui::Ui;
use gitext_ui::Icon;

use crate::external_ops::ExternalCommand;
use crate::ui_chrome::menu_widgets::{SEP, menu_item, menu_row, menu_separator, stub_entries};
use crate::{Action, remotes_menu, worktree_menu};

pub(super) fn repository_menu(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    if menu_item(ui, Some(Icon::Refresh), "Refresh", Some("F5"), has_repo).clicked() {
        actions.push(Action::Refresh);
        ui.close();
    }
    let icon = Some(Icon::FileExplorer);
    if menu_item(ui, icon, "File Explorer", Some("Ctrl+Shift+O"), has_repo).clicked() {
        actions.push(Action::External(ExternalCommand::FileExplorer(None)));
        ui.close();
    }
    stub_entries(ui, &[SEP]);
    remotes_menu::repository_item(ui, has_repo, actions);
    stub_entries(
        ui,
        &[
            SEP,
            (Some(Icon::Submodules), "Manage submodules..."),
            (None, "Update all submodules"),
            (None, "Synchronize all submodules"),
            SEP,
        ],
    );
    worktree_menu::repository_item(ui, has_repo, actions);
    stub_entries(
        ui,
        &[
            SEP,
            (None, "Edit .gitignore"),
            (None, "Edit .git/info/exclude"),
            (None, "Edit .gitattributes"),
            (None, "Edit .mailmap"),
            (None, "Sparse Working Copy"),
            SEP,
        ],
    );
    menu_row(ui, None, "Git maintenance", None, false, true, false);
    stub_entries(ui, &[(Some(Icon::Settings), "Repository settings...")]);
    menu_separator(ui);
    if menu_item(ui, None, "Close (go to Dashboard)", None, has_repo).clicked() {
        actions.push(Action::CloseRepo);
        ui.close();
    }
}
