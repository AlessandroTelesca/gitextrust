//! The left panel toggle and the layout buttons.

use egui::Ui;
use gitext_ui::{Icon, widgets};

use crate::Action;
use crate::ui_chrome::not_yet;
use crate::ui_chrome::split_button::split_button;

pub(super) fn layout_buttons(
    ui: &mut Ui,
    has_repo: bool,
    show_left_panel: bool,
    actions: &mut Vec<Action>,
) {
    if widgets::toolbar_toggle_button(
        ui,
        Icon::FileTree,
        None,
        "Toggle left panel",
        show_left_panel,
    )
    .clicked()
    {
        actions.push(Action::ToggleLeftPanel);
    }
    // Everything below is drawn like GE draws it with a repository open (enabled), but does
    // nothing yet: clicks are ignored and the tooltip says so.
    ui.add_enabled_ui(has_repo, |ui| {
        widgets::toolbar_button(ui, Icon::Diff, &not_yet("Toggle split view layout"));
        split_button(
            ui,
            Icon::CommitSummary,
            None,
            &not_yet("Commit info position"),
        );
    });
}
