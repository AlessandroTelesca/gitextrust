//! The Tools menu.

use egui::Ui;
use gitext_ui::Icon;

use crate::Action;
use crate::ui_chrome::menu_widgets::{SEP, menu_item, stub_entries};

pub(super) fn tools_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    stub_entries(
        ui,
        &[
            (Some(Icon::Console), "Git bash"),
            (None, "Git GUI"),
            (None, "GitK"),
            SEP,
            (None, "Git command log"),
            SEP,
        ],
    );
    let icon = Some(Icon::Settings);
    if menu_item(ui, icon, "Settings...", Some("Ctrl+,"), true).clicked() {
        actions.push(Action::Settings);
        ui.close();
    }
}
