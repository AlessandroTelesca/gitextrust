//! The Tools menu.

use egui::Ui;
use gitext_i18n::{tr, trf};
use gitext_ui::Icon;

use crate::external_ops::ExternalCommand;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator};
use crate::{Action, GitExtApp, bare};

pub(super) fn tools_menu(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let has_repo = app.repo.is_some();
    let mut pick = |ui: &mut Ui, command| {
        actions.push(Action::External(command));
        ui.close();
    };
    let opens = match app.external.terminal() {
        Ok(t) => trf("Opens {0} in the repository folder.", &[&t.name]),
        Err(why) => why.clone(),
    };
    let icon = Some(Icon::Console);
    let bash = menu_item(ui, icon, tr("Git bash"), Some("Ctrl+G"), has_repo);
    if bash.on_hover_text(opens).clicked() {
        pick(ui, ExternalCommand::Terminal(None));
    }
    let (gui, gitk) = match app.external.installed(ui.ctx()) {
        Some(found) => (found.git_gui.clone(), found.gitk.clone().map(drop)),
        None => {
            let looking = Err(tr("Looking for it...").to_owned());
            (looking.clone(), looking)
        }
    };
    for (icon, text, found, command, needs_work_tree) in [
        (
            Icon::GitGui,
            tr("Git GUI"),
            gui,
            ExternalCommand::GitGui,
            true,
        ),
        (Icon::Gitk, tr("GitK"), gitk, ExternalCommand::GitK, false),
    ] {
        let enabled = has_repo && found.is_ok();
        let item = bare::menu_item(ui, Some(icon), text, None, enabled, needs_work_tree);
        if item.clicked() {
            pick(ui, command);
        } else if let Err(why) = found
            && !bare::blocks(ui.ctx(), needs_work_tree)
        {
            item.on_hover_text(why);
        }
    }
    menu_separator(ui);
    let icon = Some(Icon::GitCommandLog);
    if menu_item(ui, icon, tr("Git command log"), None, true).clicked() {
        pick(ui, ExternalCommand::CommandLog);
    }
    menu_separator(ui);
    let icon = Some(Icon::Settings);
    if menu_item(ui, icon, tr("Settings..."), Some("Ctrl+,"), true).clicked() {
        actions.push(Action::Settings);
        ui.close();
    }
}
