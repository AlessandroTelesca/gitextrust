//! Where work trees are reached from: the toolbar's split button with the list to switch with,
//! and the Repository menu.

use gitext_i18n::{tr, trf};
use std::path::Path;

use egui::{Popup, Rect, Role, Sense, Ui, WidgetInfo, vec2};
use gitext_git::Worktree;
use gitext_ui::Icon;
use gitext_ui::theme::metrics;

use crate::Action;
use crate::ui_chrome::{
    SPLIT_ARROW_WIDTH, menu_item, menu_separator, paint_split_button, popup_style,
};
use crate::worktree_ops::WorktreeCommand;

fn entry(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    command: WorktreeCommand,
    actions: &mut Vec<Action>,
) {
    if menu_item(ui, icon, text, None, true).clicked() {
        actions.push(Action::Worktree(command));
        ui.close();
    }
}

/// "Manage worktrees..." of the Repository menu.
pub(crate) fn repository_item(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    let text = tr("Manage worktrees...");
    if menu_item(ui, Some(Icon::Worktree), text, None, has_repo).clicked() {
        actions.push(Action::Worktree(WorktreeCommand::Manage));
        ui.close();
    }
}

/// GE's `GitWorktree.GetDisplayName`.
fn display_name(worktree: &Worktree) -> String {
    let name = worktree.path.file_name().map_or_else(
        || worktree.path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    if worktree.bare {
        return format!("{name} (bare)");
    }
    match (&worktree.branch, worktree.head) {
        (Some(branch), _) => format!("{name} ({branch})"),
        (None, Some(head)) => trf("{0} (detached at {1})", &[&name, &head.short(7)]),
        (None, None) => name,
    }
}

type Listed<'a> = Option<&'a Result<Vec<Worktree>, String>>;

fn dropdown(ui: &mut Ui, list: Listed, actions: &mut Vec<Action>) {
    match list {
        None => {
            menu_item(ui, None, tr("Reading…"), None, false);
        }
        Some(Err(e)) => {
            menu_item(ui, Some(Icon::Warning), e.trim(), None, false);
        }
        Some(Ok(worktrees)) => {
            for worktree in worktrees {
                worktree_item(ui, worktree, actions);
            }
        }
    }
    menu_separator(ui);
    let icon = Some(Icon::Worktree);
    let create = WorktreeCommand::Create;
    entry(ui, icon, tr("Create worktree..."), create, actions);
    entry(
        ui,
        None,
        tr("Prune worktrees"),
        WorktreeCommand::Prune,
        actions,
    );
    let manage = WorktreeCommand::Manage;
    entry(ui, icon, tr("Manage worktrees..."), manage, actions);
}

/// One work tree of the list: the open one is marked, one that is gone cannot be picked.
fn worktree_item(ui: &mut Ui, worktree: &Worktree, actions: &mut Vec<Action>) {
    let mut text = display_name(worktree);
    if worktree.current {
        text += tr(" — open");
    }
    let enabled = !worktree.current && worktree.prunable.is_none();
    let icon = (!worktree.current).then_some(Icon::Worktree);
    let row = menu_item(ui, icon, &text, None, enabled)
        .on_hover_text(worktree.path.display().to_string());
    if row.clicked() {
        let path: &Path = &worktree.path;
        actions.push(Action::Worktree(WorktreeCommand::Open(path.to_owned())));
        ui.close();
    }
}

/// GE's worktree split button: the button opens "Manage worktrees", the arrow the list.
pub(crate) fn toolbar_button(ui: &mut Ui, list: Listed, actions: &mut Vec<Action>) {
    let enabled = ui.is_enabled();
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("worktree_button");
    let tooltip = tr("Worktrees");
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tooltip));
    let arrow = ui
        .interact(arrow_rect, id.with("arrow"), Sense::click())
        .on_hover_text(tr("Worktree list"));
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Worktree list")));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, Icon::Worktree, None, shown);
    if main.clicked() {
        actions.push(Action::Worktree(WorktreeCommand::Manage));
    }
    if arrow.clicked() {
        // Read anew each time it opens.
        actions.push(Action::Worktree(WorktreeCommand::ReadList));
    }
    Popup::menu(&arrow)
        .style(popup_style)
        .show(|ui| dropdown(ui, list, actions));
}
