//! The Repository menu.

use egui::Ui;
use gitext_git::GitTextFile;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::external_ops::ExternalCommand;
use crate::file_editor::Edited;
use crate::submodule_ops::SubmoduleCommand;
use crate::ui_chrome::menu_widgets::{disabled_submenu, menu_item, menu_separator, submenu};
use crate::upkeep::UpkeepCommand;
use crate::{Action, bare, remotes_menu, worktree_menu};

/// GE's three submodule entries, off without a working directory.
fn submodule_entries(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    let entries = [
        (
            Icon::Submodules,
            tr("Manage submodules..."),
            SubmoduleCommand::Manage,
        ),
        (
            Icon::SubmodulesUpdate,
            tr("Update all submodules"),
            SubmoduleCommand::UpdateAll,
        ),
        (
            Icon::SubmodulesSync,
            tr("Synchronize all submodules"),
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
    if menu_item(ui, Some(Icon::Refresh), tr("Refresh"), Some("F5"), has_repo).clicked() {
        actions.push(Action::Refresh);
        ui.close();
    }
    let icon = Some(Icon::FileExplorer);
    if menu_item(
        ui,
        icon,
        tr("File Explorer"),
        Some("Ctrl+Shift+O"),
        has_repo,
    )
    .clicked()
    {
        actions.push(Action::External(ExternalCommand::FileExplorer(None)));
        ui.close();
    }
    menu_separator(ui);
    remotes_menu::repository_item(ui, has_repo, actions);
    menu_separator(ui);
    submodule_entries(ui, has_repo, actions);
    menu_separator(ui);
    worktree_menu::repository_item(ui, has_repo, actions);
    menu_separator(ui);
    let edit = |file| UpkeepCommand::Edit(Edited::File(file));
    let ignore = Some(Icon::EditGitIgnore);
    let entries = [
        (ignore, tr("Edit .gitignore"), edit(GitTextFile::GitIgnore)),
        (
            None,
            tr("Edit .git/info/exclude"),
            edit(GitTextFile::InfoExclude),
        ),
        (
            None,
            tr("Edit .gitattributes"),
            edit(GitTextFile::GitAttributes),
        ),
        (None, tr("Edit .mailmap"), edit(GitTextFile::MailMap)),
        (None, tr("Sparse Working Copy"), UpkeepCommand::Sparse),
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
        tr("Repository settings..."),
        has_repo,
        settings,
        actions,
    );
    menu_separator(ui);
    if menu_item(ui, None, tr("Close (go to Dashboard)"), None, has_repo).clicked() {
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
        disabled_submenu(ui, icon, tr("Git maintenance"));
        return;
    }
    submenu(ui, icon, tr("Git maintenance"), |ui| {
        let entries = [
            (
                Icon::CompressGitDatabase,
                tr("Compress git database"),
                UpkeepCommand::Compress,
            ),
            (
                Icon::RecoverLostObjects,
                tr("Recover lost objects..."),
                UpkeepCommand::LostObjects,
            ),
            (
                Icon::DeleteIndexLock,
                tr("Delete index.lock"),
                UpkeepCommand::DeleteIndexLock,
            ),
            (
                Icon::EditGitConfig,
                tr("Edit .git/config"),
                UpkeepCommand::Edit(Edited::Config),
            ),
        ];
        for (icon, text, command) in entries {
            upkeep_item(ui, Some(icon), text, true, command, actions);
        }
    });
}
