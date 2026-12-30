//! The GitHub menu (GE's menu of the repository hosts).

use egui::Ui;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::github::Command;
use crate::ui_chrome::menu_widgets::menu_item;
use crate::{Action, GitExtApp};

pub(super) fn github_menu(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    // Cloning needs no repository.
    let text = tr("Fork/Clone repository...");
    if menu_item(ui, Some(Icon::CloneRepoGit), text, None, true).clicked() {
        actions.push(Action::GitHub(Command::ForkClone));
    }
    let why = app.github_unavailable(ui.ctx());
    for (text, command) in [
        (tr("View pull requests..."), Command::PullRequests),
        (tr("Create pull requests..."), Command::CreatePullRequest),
        (tr("Add upstream remote"), Command::AddUpstream),
    ] {
        let response = menu_item(ui, None, text, None, why.is_none());
        if response.clicked() {
            actions.push(Action::GitHub(command));
        }
        if let Some(why) = &why {
            response.on_hover_text(why);
        }
    }
}
