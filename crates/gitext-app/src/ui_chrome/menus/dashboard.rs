//! The Dashboard menu.

use egui::Ui;
use gitext_ui::Icon;

use crate::ui_chrome::menu_widgets::stub_entries;

pub(super) fn dashboard_menu(ui: &mut Ui) {
    stub_entries(ui, &[(Some(Icon::Refresh), "Refresh")]);
}
