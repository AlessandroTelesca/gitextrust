//! The Start menu.

use egui::Ui;
use gitext_ui::Icon;

use crate::ui_chrome::menu_widgets::{menu_item, menu_row, menu_separator, submenu};
use crate::{Action, GitExtApp};

pub(super) fn start_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    // `StartToolStripMenuItem.axaml`: Create, Open, Favorite, Recent, -, Clone, -, Exit.
    menu_item(ui, None, "Create new repository...", None, false);
    if menu_item(ui, Some(Icon::OpenRepo), "Open...", Some("Ctrl+O"), true).clicked() {
        actions.push(Action::OpenDialog);
        ui.close();
    }
    menu_row(
        ui,
        Some(Icon::Star),
        "Favorite repositories",
        None,
        false,
        true,
        false,
    );
    submenu(ui, Some(Icon::RecentRepos), "Recent repositories", |ui| {
        if app.recent.paths().is_empty() {
            menu_item(ui, None, "(none)", None, false);
        }
        for path in app.recent.paths() {
            if menu_item(ui, None, &path.display().to_string(), None, true).clicked() {
                actions.push(Action::OpenPath(path.clone()));
                ui.close();
            }
        }
        if !app.recent.paths().is_empty() {
            menu_separator(ui);
            if menu_item(ui, None, "Clear list", None, true).clicked() {
                actions.push(Action::ClearRecent);
                ui.close();
            }
        }
    });
    menu_separator(ui);
    if menu_item(
        ui,
        Some(Icon::CloneRepoGit),
        "Clone repository...",
        None,
        true,
    )
    .clicked()
    {
        actions.push(Action::Clone);
        ui.close();
    }
    menu_separator(ui);
    if menu_item(ui, None, "Exit", Some("Ctrl+Q"), true).clicked() {
        actions.push(Action::Exit);
        ui.close();
    }
}
