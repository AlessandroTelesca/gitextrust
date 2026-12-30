//! The Push button.

use egui::Ui;
use gitext_i18n::{tr, trf};
use gitext_ui::{Icon, widgets};

use crate::Action;
use crate::remote_ops::RemoteCommand;
use crate::repo::Tracking;

/// GE's `ToolStripPushButton`: the counts of the checked-out branch next to the icon.
pub(super) fn push_button(ui: &mut Ui, tracking: Option<&Tracking>, actions: &mut Vec<Action>) {
    let response = match tracking {
        None => widgets::toolbar_button(ui, Icon::Push, tr("Push (Ctrl+Up)")),
        Some(tracking) => {
            let (ahead, behind) = tracking.ahead_behind.unwrap_or_default();
            let mut tooltip = String::new();
            if tracking.ahead_behind.is_some() {
                tooltip = trf("{0} new commit(s) will be pushed\n", &[&ahead]);
            }
            if behind > 0 {
                tooltip += &trf(
                    "{0} commit(s) should be integrated (or will be lost if force pushed)\n",
                    &[&behind],
                );
            }
            tooltip += tr("Push (Ctrl+Up)");
            let icon = if behind > 0 {
                Icon::Unstage
            } else {
                Icon::Push
            };
            widgets::toolbar_button_text(ui, icon, &tracking.display(false), &tooltip)
        }
    };
    if response.clicked() {
        let now = ui.input(|i| i.modifiers.shift);
        actions.push(Action::Remote(RemoteCommand::Push { now }));
    }
}
