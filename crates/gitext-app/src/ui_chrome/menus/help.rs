//! The Help menu.

use egui::Ui;
use gitext_ui::Icon;

use crate::Action;
use crate::ui_chrome::menu_widgets::{SEP, menu_item, stub_entries};

pub(super) fn help_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    stub_entries(
        ui,
        &[
            (None, "User manual"),
            (None, "Changelog"),
            SEP,
            (None, "Translate"),
            SEP,
            (None, "Donate"),
            (None, "Report an issue"),
            (None, "Check for updates"),
        ],
    );
    if menu_item(ui, Some(Icon::Information), "About", None, true).clicked() {
        actions.push(Action::About);
        ui.close();
    }
}
