//! The View menu.

use egui::Ui;

use crate::config::ThemeChoice;
use crate::ui_chrome::menu_widgets::menu_radio;
use crate::{Action, GitExtApp};

/// GE's View menu, so far only with the theme (which GE sets in its settings dialog).
pub(super) fn view_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    let chosen = app.appearance.choice();
    for (choice, text) in [
        (ThemeChoice::System, "System theme"),
        (ThemeChoice::Light, "Light theme"),
        (ThemeChoice::Dark, "Dark theme"),
    ] {
        if menu_radio(ui, text, choice == chosen).clicked() {
            actions.push(Action::Theme(choice));
            ui.close();
        }
    }
}
