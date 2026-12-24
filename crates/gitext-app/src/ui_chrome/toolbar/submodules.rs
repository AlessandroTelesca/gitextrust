//! The submodules button (GE's `toolStripSplitButtonLevelUp`), inert so far.

use egui::Ui;
use gitext_ui::Icon;

use crate::ui_chrome::not_yet;
use crate::ui_chrome::split_button::split_button;

pub(super) fn submodules_button(ui: &mut Ui) {
    split_button(ui, Icon::Submodules, None, &not_yet("Submodules"));
}
