//! The Repository menu.

use egui::Ui;
use gitext_git::GitTextFile;
use gitext_ui::Icon;

use crate::external_ops::ExternalCommand;
use crate::file_editor::Edited;
use crate::submodule_ops::SubmoduleCommand;
use crate::ui_chrome::menu_widgets::{
    SEP, disabled_submenu, menu_item, menu_separator, stub_entries, submenu,
};
use crate::upkeep::UpkeepCommand;
use crate::{Action, bare, remotes_menu, worktree_menu};

/// GE's three submodule entries, off without a working directory.
fn submodule_entries(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    let entries = [
        (
            Icon::Submodules,
            "Manage submodules...",
            SubmoduleCommand::Manage,
        ),
        (
            Icon::SubmodulesUpdate,
            "Update all submodules",
            SubmoduleCommand::UpdateAll,
        ),
        (
            Icon::SubmodulesSync,
            "Synchronize all submodules",
            SubmoduleCommand::SynchronizeAll,
        ),
    ];
    for (icon, text, command) in entries {
        if bare::menu_item(ui, Some(icon), text, None, has_repo, true).clicked() {
            actions.push(Action::Submodule(command));
            ui.close();
        }
    }
}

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
    menu_separator(ui);
    submodule_entries(ui, has_repo, actions);
    menu_separator(ui);
    worktree_menu::repository_item(ui, has_repo, actions);
    menu_separator(ui);
    let edit = |file| UpkeepCommand::Edit(Edited::File(file));
    let ignore = Some(Icon::EditGitIgnore);
    let entries = [
        (ignore, "Edit .gitignore", edit(GitTextFile::GitIgnore)),
        (
            None,
            "Edit .git/info/exclude",
            edit(GitTextFile::InfoExclude),
        ),
        (
            None,
            "Edit .gitattributes",
            edit(GitTextFile::GitAttributes),
        ),
        (None, "Edit .mailmap", edit(GitTextFile::MailMap)),
        (None, "Sparse Working Copy", UpkeepCommand::Sparse),
    ];
    for (icon, text, command) in entries {
        upkeep_item(ui, icon, text, has_repo, command, actions);
    }
    menu_separator(ui);
    maintenance(ui, has_repo, actions);
    let settings = UpkeepCommand::RepositorySettings;
    let icon = Some(Icon::Settings);
    upkeep_item(
        ui,
        icon,
        "Repository settings...",
        has_repo,
        settings,
        actions,
    );
    menu_separator(ui);
    if menu_item(ui, None, "Close (go to Dashboard)", None, has_repo).clicked() {
        actions.push(Action::CloseRepo);
        ui.close();
    }
}

fn upkeep_item(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    has_repo: bool,
    command: UpkeepCommand,
    actions: &mut Vec<Action>,
) {
    let needs = command.needs_work_tree();
    if bare::menu_item(ui, icon, text, None, has_repo, needs).clicked() {
        actions.push(Action::Upkeep(command));
        ui.close();
    }
}

/// GE's "Git maintenance".
fn maintenance(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    let icon = Some(Icon::Maintenance);
    if !has_repo {
        disabled_submenu(ui, icon, "Git maintenance");
        return;
    }
    submenu(ui, icon, "Git maintenance", |ui| {
        let entries = [
            (
                Icon::CompressGitDatabase,
                "Compress git database",
                UpkeepCommand::Compress,
            ),
            (
                Icon::RecoverLostObjects,
                "Recover lost objects...",
                UpkeepCommand::LostObjects,
            ),
            (
                Icon::DeleteIndexLock,
                "Delete index.lock",
                UpkeepCommand::DeleteIndexLock,
            ),
            (
                Icon::EditGitConfig,
                "Edit .git/config",
                UpkeepCommand::Edit(Edited::Config),
            ),
        ];
        for (icon, text, command) in entries {
            upkeep_item(ui, Some(icon), text, true, command, actions);
        }
    });
}
