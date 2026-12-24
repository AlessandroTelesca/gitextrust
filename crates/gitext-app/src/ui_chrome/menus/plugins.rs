//! The Plugins menu.

use egui::Ui;
use gitext_ui::Icon;

use crate::ui_chrome::menu_widgets::stub_entries;

pub(super) fn plugins_menu(ui: &mut Ui) {
    stub_entries(ui, &[(Some(Icon::Settings), "Plugins settings...")]);
}
