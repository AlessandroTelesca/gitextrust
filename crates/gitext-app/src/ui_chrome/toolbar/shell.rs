//! The file explorer and Git bash buttons, inert so far.

use egui::Ui;
use gitext_ui::{Icon, widgets};

use crate::ui_chrome::not_yet;
use crate::ui_chrome::split_button::split_button;

pub(super) fn shell_buttons(ui: &mut Ui) {
    widgets::toolbar_button(ui, Icon::FileExplorer, &not_yet("Browse in file explorer"));
    split_button(ui, Icon::Console, None, &not_yet("Git bash"));
}
