//! The GitHub menu (GE's menu of the repository hosts).

use egui::Ui;
use gitext_ui::Icon;

use crate::Action;
use crate::github::Command;
use crate::ui_chrome::menu_widgets::menu_item;

pub(super) fn github_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    // Cloning needs no repository.
    let text = "Fork/Clone repository...";
    if menu_item(ui, Some(Icon::CloneRepoGit), text, None, true).clicked() {
        actions.push(Action::GitHub(Command::ForkClone));
    }
}
