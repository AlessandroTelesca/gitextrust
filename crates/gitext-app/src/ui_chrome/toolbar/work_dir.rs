//! The working directory button and its drop-down.

use gitext_i18n::tr;
use std::path::PathBuf;

use egui::{Popup, Ui};
use gitext_ui::Icon;

use crate::Action;
use crate::config::Favourites;
use crate::repo_ops::RepoCommand;
use crate::ui_chrome::favourites_menu;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator, popup_style};
use crate::ui_chrome::split_button::split_button;

pub(super) fn work_dir_button(
    ui: &mut Ui,
    short: &str,
    full: &str,
    recent: &[PathBuf],
    favourites: &Favourites,
    actions: &mut Vec<Action>,
) {
    let button = split_button(ui, Icon::FolderOpen, Some(short), full);
    Popup::menu(&button)
        .style(popup_style)
        .show(|ui| work_dir_dropdown(ui, recent, favourites, actions));
}

/// The drop-down of the working directory button (GE's `WorkingDirectoryToolStripSplitButton`):
/// the favourite repositories, the recent ones and the open dialog.
fn work_dir_dropdown(
    ui: &mut Ui,
    recent: &[PathBuf],
    favourites: &Favourites,
    actions: &mut Vec<Action>,
) {
    if !favourites.entries().is_empty() {
        favourites_menu(ui, favourites, actions);
        menu_separator(ui);
    }
    for path in recent {
        let text = path.display().to_string();
        if menu_item(ui, Some(Icon::RecentRepos), &text, None, true).clicked() {
            actions.push(Action::Repos(RepoCommand::Open(path.clone())));
            ui.close();
        }
    }
    if !recent.is_empty() {
        menu_separator(ui);
    }
    if menu_item(ui, Some(Icon::FolderOpen), tr("Open..."), None, true).clicked() {
        actions.push(Action::OpenDialog);
        ui.close();
    }
}
