//! The Start menu.

use egui::Ui;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::config::Favourites;
use crate::repo_ops::RepoCommand;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator, submenu};
use crate::{Action, GitExtApp};

/// "Favorite repositories": a submenu per category.
pub(in crate::ui_chrome) fn favourites_menu(
    ui: &mut Ui,
    favourites: &Favourites,
    actions: &mut Vec<Action>,
) {
    submenu(ui, Some(Icon::Star), tr("Favorite repositories"), |ui| {
        let categories = favourites.categories();
        if categories.is_empty() {
            menu_item(ui, None, tr("(none)"), None, false);
        }
        for category in categories {
            submenu(ui, None, category, |ui| {
                for path in favourites.of(category) {
                    if menu_item(ui, None, &path.display().to_string(), None, true).clicked() {
                        actions.push(Action::Repos(RepoCommand::Open(path.to_owned())));
                        ui.close();
                    }
                }
            });
        }
    });
}

pub(super) fn start_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    // `StartToolStripMenuItem.axaml`: Create, Open, Favorite, Recent, -, Clone, -, Exit.
    let icon = Some(Icon::RepoCreate);
    if menu_item(ui, icon, tr("Create new repository..."), None, true).clicked() {
        actions.push(Action::Repos(RepoCommand::Create));
        ui.close();
    }
    if menu_item(
        ui,
        Some(Icon::OpenRepo),
        tr("Open..."),
        Some("Ctrl+O"),
        true,
    )
    .clicked()
    {
        actions.push(Action::OpenDialog);
        ui.close();
    }
    favourites_menu(ui, &app.repo_ops.favourites, actions);
    submenu(
        ui,
        Some(Icon::RecentRepos),
        tr("Recent repositories"),
        |ui| {
            if app.recent.paths().is_empty() {
                menu_item(ui, None, tr("(none)"), None, false);
            }
            for path in app.recent.paths() {
                if menu_item(ui, None, &path.display().to_string(), None, true).clicked() {
                    actions.push(Action::Repos(RepoCommand::Open(path.clone())));
                    ui.close();
                }
            }
            if !app.recent.paths().is_empty() {
                menu_separator(ui);
                if menu_item(ui, None, tr("Clear list"), None, true).clicked() {
                    actions.push(Action::ClearRecent);
                    ui.close();
                }
            }
        },
    );
    menu_separator(ui);
    if menu_item(
        ui,
        Some(Icon::CloneRepoGit),
        tr("Clone repository..."),
        None,
        true,
    )
    .clicked()
    {
        actions.push(Action::Clone);
        ui.close();
    }
    menu_separator(ui);
    if menu_item(ui, None, tr("Exit"), Some("Ctrl+Q"), true).clicked() {
        actions.push(Action::Exit);
        ui.close();
    }
}
