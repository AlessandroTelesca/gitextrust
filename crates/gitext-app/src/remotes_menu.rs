//! Where the remotes are managed from: the Repository menu and the menus of the side panel's
//! "Remotes" node and remote nodes.

use egui::Ui;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::Action;
use crate::config::PullAction;
use crate::desktop::open_url;
use crate::remote_ops::RemoteCommand;
use crate::remotes_ops::RemotesCommand;
use crate::repo::RemoteNode;
use crate::ui_chrome::{menu_item, menu_separator};

fn entry(ui: &mut Ui, icon: Option<Icon>, text: &str, actions: &mut Vec<Action>, action: Action) {
    if menu_item(ui, icon, text, None, true).clicked() {
        actions.push(action);
        ui.close();
    }
}

fn manage(remote: Option<String>) -> Action {
    Action::Remotes(RemotesCommand::Manage { remote, then: None })
}

/// "Remote repositories..." of the Repository menu.
pub(crate) fn repository_item(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    let text = tr("Remote repositories...");
    if menu_item(ui, Some(Icon::Remotes), text, None, has_repo).clicked() {
        actions.push(manage(None));
        ui.close();
    }
}

/// The menu of the "Remotes" node.
pub(crate) fn root_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    let icon = Some(Icon::Remotes);
    entry(ui, icon, tr("Manage..."), actions, manage(None));
    let fetch = |action| Action::Remote(RemoteCommand::Pull(action));
    let all = fetch(PullAction::FetchAll);
    entry(
        ui,
        Some(Icon::FetchAll),
        tr("Fetch all remotes"),
        actions,
        all,
    );
    let prune = fetch(PullAction::FetchPruneAll);
    let text = tr("Fetch and prune all remotes");
    entry(ui, None, text, actions, prune);
}

/// The menu of one remote's node.
pub(crate) fn node_menu(ui: &mut Ui, remote: &RemoteNode, actions: &mut Vec<Action>) {
    let name = || remote.name.clone();
    let icon = Some(Icon::Remotes);
    entry(ui, icon, tr("Manage..."), actions, manage(Some(name())));
    let set = |enabled, fetch| {
        Action::Remotes(RemotesCommand::SetEnabled {
            remote: name(),
            enabled,
            fetch,
        })
    };
    if remote.disabled {
        entry(ui, None, tr("Activate"), actions, set(true, false));
        entry(ui, None, tr("Activate and fetch"), actions, set(true, true));
        return;
    }
    entry(ui, None, tr("Deactivate"), actions, set(false, false));
    menu_separator(ui);
    let fetch = |prune| {
        Action::Remotes(RemotesCommand::Fetch {
            remote: name(),
            prune,
        })
    };
    entry(ui, Some(Icon::Pull), tr("Fetch"), actions, fetch(false));
    entry(ui, None, tr("Fetch and prune"), actions, fetch(true));
    if let Some(url) = &remote.web_url {
        menu_separator(ui);
        if menu_item(ui, None, tr("Open remote Url"), None, true).clicked() {
            open_url(ui.ctx(), url);
            ui.close();
        }
    }
}
