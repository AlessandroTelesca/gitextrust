//! The Pull split button.

use egui::{Popup, Rect, Role, Sense, Ui, WidgetInfo, vec2};
use gitext_i18n::tr;
use gitext_ui::Icon;
use gitext_ui::theme::metrics;

use crate::Action;
use crate::bare::{self, without_work_tree};
use crate::config::PullAction;
use crate::remote_ops::RemoteCommand;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator, popup_style, submenu};
use crate::ui_chrome::split_button::{SPLIT_ARROW_WIDTH, paint_split_button};

/// The icon and tooltip of the Pull button for its default action (`RefreshDefaultPullAction`).
fn pull_button_look(action: PullAction) -> (Icon, &'static str) {
    match action {
        PullAction::OpenDialog => (Icon::Pull, tr("Open pull dialog (F8)")),
        PullAction::Merge => (Icon::PullMerge, tr("Pull - merge (F8)")),
        PullAction::Rebase => (Icon::PullRebase, tr("Pull - rebase (F8)")),
        PullAction::Fetch => (Icon::Fetch, tr("Fetch (F8)")),
        PullAction::FetchAll => (Icon::FetchAll, tr("Fetch all (F8)")),
        PullAction::FetchPruneAll => (Icon::FetchAll, tr("Fetch and prune all (F8)")),
    }
}

/// The entries of the Pull button's drop-down; `None` is the pull dialog.
const PULL_ENTRIES: [(PullAction, &str); 6] = [
    (PullAction::OpenDialog, "Open pull dialog..."),
    (PullAction::Merge, "Pull - merge"),
    (PullAction::Rebase, "Pull - rebase"),
    (PullAction::Fetch, "Fetch"),
    (PullAction::FetchAll, "Fetch all"),
    (PullAction::FetchPruneAll, "Fetch and prune all"),
];

/// GE's Pull split button: the button runs the default action, the arrow opens the choices.
pub(super) fn pull_button(
    ui: &mut Ui,
    default: PullAction,
    one_remote: bool,
    actions: &mut Vec<Action>,
) {
    let enabled = ui.is_enabled();
    // What the button does: a bare repository fetches where the default is to merge or rebase.
    let does = if bare::blocks(ui.ctx(), true) {
        without_work_tree(default)
    } else {
        default
    };
    let (icon, tooltip) = pull_button_look(does);
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("pull_button");
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tooltip));
    let arrow = ui
        .interact(arrow_rect, id.with("arrow"), Sense::click())
        .on_hover_text(tr("Pull options"));
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Pull options")));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, icon, None, shown);
    if main.clicked() {
        actions.push(Action::Remote(RemoteCommand::PullDefault));
    }
    // With a single remote "Fetch all" is the same as "Fetch" (`UpdateFetchAllVisibility`).
    let entries = || {
        PULL_ENTRIES
            .iter()
            .filter(move |(a, _)| !(one_remote && *a == PullAction::FetchAll))
    };
    let entry_icon = |action| match action {
        PullAction::OpenDialog => Icon::Pull,
        other => pull_button_look(other).0,
    };
    Popup::menu(&arrow).style(popup_style).show(|ui| {
        for &(action, text) in entries() {
            let command = RemoteCommand::Pull(action);
            let needs = command.needs_work_tree();
            if bare::menu_item(ui, Some(entry_icon(action)), tr(text), None, true, needs).clicked()
            {
                actions.push(Action::Remote(command));
                ui.close();
            }
            if action == PullAction::OpenDialog {
                menu_separator(ui);
            }
        }
        menu_separator(ui);
        submenu(ui, None, tr("Set default Pull button action"), |ui| {
            for &(action, text) in entries() {
                let mark = (action == default).then_some("✓");
                if menu_item(ui, Some(entry_icon(action)), tr(text), mark, true).clicked() {
                    actions.push(Action::Remote(RemoteCommand::SetDefaultPull(action)));
                    ui.close();
                }
            }
        });
    });
}
