//! Where the remotes are managed from: the Repository menu and the menus of the side panel's
//! "Remotes" node and remote nodes.

use egui::Ui;
use gitext_ui::Icon;

use crate::Action;
use crate::config::PullAction;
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
    let text = "Remote repositories...";
    if menu_item(ui, Some(Icon::Remotes), text, None, has_repo).clicked() {
        actions.push(manage(None));
        ui.close();
    }
}

/// The menu of the "Remotes" node.
pub(crate) fn root_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    let icon = Some(Icon::Remotes);
    entry(ui, icon, "Manage...", actions, manage(None));
    let fetch = |action| Action::Remote(RemoteCommand::Pull(action));
    let all = fetch(PullAction::FetchAll);
    entry(ui, Some(Icon::FetchAll), "Fetch all remotes", actions, all);
    let prune = fetch(PullAction::FetchPruneAll);
    let text = "Fetch and prune all remotes";
    entry(ui, None, text, actions, prune);
}

/// The menu of one remote's node.
pub(crate) fn node_menu(ui: &mut Ui, remote: &RemoteNode, actions: &mut Vec<Action>) {
    let name = || remote.name.clone();
    let icon = Some(Icon::Remotes);
    entry(ui, icon, "Manage...", actions, manage(Some(name())));
    let set = |enabled, fetch| {
        Action::Remotes(RemotesCommand::SetEnabled {
            remote: name(),
            enabled,
            fetch,
        })
    };
    if remote.disabled {
        entry(ui, None, "Activate", actions, set(true, false));
        entry(ui, None, "Activate and fetch", actions, set(true, true));
        return;
    }
    entry(ui, None, "Deactivate", actions, set(false, false));
    menu_separator(ui);
    let fetch = |prune| {
        Action::Remotes(RemotesCommand::Fetch {
            remote: name(),
            prune,
        })
    };
    entry(ui, Some(Icon::Pull), "Fetch", actions, fetch(false));
    entry(ui, None, "Fetch and prune", actions, fetch(true));
    if let Some(url) = &remote.web_url {
        menu_separator(ui);
        if menu_item(ui, None, "Open remote Url", None, true).clicked() {
            let url = url.clone();
            // Best effort, as the links of the start page.
            std::thread::spawn(move || {
                let _ = std::process::Command::new("xdg-open").arg(url).status();
            });
            ui.close();
        }
    }
}
