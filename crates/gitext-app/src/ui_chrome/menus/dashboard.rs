//! The Dashboard menu.

use egui::Ui;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::Action;
use crate::repo_ops::RepoCommand;
use crate::ui_chrome::menu_widgets::menu_item;

pub(super) fn dashboard_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    if menu_item(ui, Some(Icon::Refresh), tr("Refresh"), None, true).clicked() {
        actions.push(Action::Repos(RepoCommand::Reload));
        ui.close();
    }
}
