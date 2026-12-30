//! The Navigate menu (GE adds it, with the View menu, after "Repository").

use egui::Ui;
use gitext_i18n::tr;
use gitext_ui::Icon;

use crate::navigate::NavCommand;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator};
use crate::{Action, GitExtApp};

/// GE's tooltip of "Go to common ancestor".
const ANCESTOR_TIP: &str = "Selects the common ancestor commit (merge base), which is the most \
    recent shared ancestor of the selected commits (or if only one commit is selected, between it \
    and the checked out commit (HEAD))";

pub(super) fn navigate_menu(ui: &mut Ui, app: &GitExtApp, actions: &mut Vec<Action>) {
    use NavCommand as C;
    let has_repo = app.repo.is_some();
    let mut entry = |ui: &mut Ui, icon, text, shortcut, command, enabled: bool| {
        let response = menu_item(ui, icon, text, shortcut, has_repo && enabled);
        let response = if command == C::CommonAncestor {
            response.on_hover_text(tr(ANCESTOR_TIP))
        } else {
            response
        };
        if response.clicked() {
            actions.push(Action::Navigate(command));
            ui.close();
        }
    };
    entry(
        ui,
        Some(Icon::WorkingDirChanges),
        tr("Toggle between artificial and HEAD commits"),
        Some("Ctrl+\\"),
        C::ToggleHead,
        true,
    );
    entry(
        ui,
        Some(Icon::GotoCurrentRevision),
        tr("Go to current revision"),
        Some("Ctrl+Shift+C"),
        C::CurrentRevision,
        true,
    );
    entry(
        ui,
        Some(Icon::GotoCommit),
        tr("Go to commit..."),
        Some("Ctrl+Shift+G"),
        C::GotoDialog,
        true,
    );
    menu_separator(ui);
    for (icon, text, shortcut, command) in [
        (
            Icon::GotoChildCommit,
            tr("Go to child commit"),
            Some("Ctrl+N"),
            C::Child,
        ),
        (
            Icon::GotoParentCommit,
            tr("Go to parent commit"),
            Some("Ctrl+P"),
            C::Parent,
        ),
        (
            Icon::GotoFirstParentCommit,
            tr("Go to first parent commit"),
            Some("Ctrl+Left"),
            C::FirstParent,
        ),
        (
            Icon::GotoLastParentCommit,
            tr("Go to last parent commit"),
            Some("Ctrl+Right"),
            C::LastParent,
        ),
        (
            Icon::GotoMergeBaseCommit,
            tr("Go to common ancestor (merge base)"),
            None,
            C::CommonAncestor,
        ),
    ] {
        entry(ui, Some(icon), text, shortcut, command, true);
    }
    menu_separator(ui);
    entry(
        ui,
        Some(Icon::NavigateBackward),
        tr("Navigate backward"),
        Some("Alt+Left"),
        C::Backward,
        app.nav.can_go_back(),
    );
    entry(
        ui,
        Some(Icon::NavigateForward),
        tr("Navigate forward"),
        Some("Alt+Right"),
        C::Forward,
        app.nav.can_go_forward(),
    );
    menu_separator(ui);
    entry(ui, None, tr("Quick search"), None, C::QuickSearch, true);
    entry(
        ui,
        None,
        tr("Quick search previous"),
        Some("Alt+Up"),
        C::QuickPrevious,
        true,
    );
    entry(
        ui,
        None,
        tr("Quick search next"),
        Some("Alt+Down"),
        C::QuickNext,
        true,
    );
}
