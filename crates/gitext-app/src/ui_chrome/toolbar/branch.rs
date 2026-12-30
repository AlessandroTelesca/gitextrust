//! The button of the checked-out branch.

use egui::{Popup, Ui};
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::branch_ops::BranchCommand;
use crate::ui_chrome::menu_widgets::popup_style;
use crate::ui_chrome::split_button::split_button;
use crate::{Action, GitExtApp, branch_menu};

pub(super) fn branch_button(ui: &mut Ui, app: &GitExtApp, branch: &str, actions: &mut Vec<Action>) {
    let tooltip = tr("Change current branch (Ctrl+.)");
    let button = split_button(ui, Icon::Branch, Some(branch), tooltip);
    if button.secondary_clicked() {
        actions.push(Action::Branch(BranchCommand::Checkout {
            branch: None,
            remote: false,
        }));
    }
    let refs = app.repo.as_ref().and_then(|r| r.refs.clone());
    if let Some(refs) = refs {
        Popup::menu(&button)
            .style(popup_style)
            .show(|ui| branch_menu::branch_dropdown(ui, &refs.refs, actions));
    }
}
