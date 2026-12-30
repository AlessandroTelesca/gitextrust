//! GE's submodule split button (`toolStripButtonLevelUp`): in a submodule it leads to the
//! superproject, and its drop-down lists the submodules of the project shown, those of the top
//! project and the superprojects (`FormBrowse.PopulateToolbar`).

use gitext_i18n::tr;
use std::path::Path;

use egui::{Popup, Rect, Role, Sense, Ui, WidgetInfo, vec2};
use gitext_git::SubmoduleNode;
use gitext_ui::Icon;
use gitext_ui::theme::metrics;

use crate::submodule_ops::SubmoduleCommand;
use crate::submodule_tree::{Loaded, Submodules, current_node, file_name, flat, label};
use crate::ui_chrome::{
    SPLIT_ARROW_WIDTH, menu_item, menu_separator, paint_split_button, popup_style,
};
use crate::{Action, bare};

fn entry(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    command: SubmoduleCommand,
    actions: &mut Vec<Action>,
) {
    if menu_item(ui, icon, text, None, true).clicked() {
        actions.push(Action::Submodule(command));
        ui.close();
    }
}

fn open(work_tree: &Path) -> SubmoduleCommand {
    SubmoduleCommand::Open {
        work_tree: work_tree.to_owned(),
        select: None,
    }
}

/// The submodules below `nodes`; the one shown is marked and cannot be picked.
fn list(ui: &mut Ui, nodes: &[SubmoduleNode], actions: &mut Vec<Action>) {
    let mut all = Vec::new();
    flat(nodes, Path::new(""), &mut all);
    for (path, node) in all {
        let name = path.display().to_string();
        let mut text = label(&name, node.initialised, node.branch.as_deref());
        if node.current {
            text += tr(" — open");
        }
        let icon = Some(Icon::FolderSubmodule);
        let row = menu_item(ui, icon, &text, None, !node.current)
            .on_hover_text(node.work_tree.display().to_string());
        if row.clicked() {
            actions.push(Action::Submodule(open(&node.work_tree)));
            ui.close();
        }
    }
}

fn project(ui: &mut Ui, what: &str, work_tree: &Path, actions: &mut Vec<Action>) {
    let text = format!("{what}: {}", file_name(work_tree));
    entry(ui, Some(Icon::NavigateUp), &text, open(work_tree), actions);
}

fn dropdown(ui: &mut Ui, submodules: &Submodules, actions: &mut Vec<Action>) {
    let none = |ui: &mut Ui| {
        menu_item(ui, None, tr("No submodules"), None, false);
    };
    let loaded: Option<&Loaded> = match submodules.get() {
        Some(Ok(loaded)) => Some(loaded),
        Some(Err(e)) => {
            menu_item(ui, Some(Icon::Warning), e.trim(), None, false);
            None
        }
        None => {
            if submodules.is_loading() {
                menu_item(ui, None, tr("Loading…"), None, false);
            } else {
                none(ui);
            }
            None
        }
    };
    let superproject = loaded.and_then(|l| l.tree.superproject.as_ref());
    if let Some(loaded) = loaded {
        let tree = &loaded.tree;
        let own = if tree.top_is_current {
            tree.submodules.as_slice()
        } else {
            current_node(&tree.submodules).map_or(&[][..], |node| node.children.as_slice())
        };
        if own.is_empty() {
            none(ui);
        } else {
            list(ui, own, actions);
        }
        if let Some(superproject) = superproject {
            menu_separator(ui);
            if tree.top != superproject.work_tree {
                project(ui, tr("Top project"), &tree.top, actions);
            }
            project(ui, tr("Superproject"), &superproject.work_tree, actions);
            list(ui, &tree.submodules, actions);
        }
    }
    menu_separator(ui);
    let icon = Some(Icon::SubmodulesUpdate);
    let all = SubmoduleCommand::UpdateAll;
    entry(ui, icon, tr("Update all submodules"), all, actions);
    if let Some(superproject) = superproject {
        let current = SubmoduleCommand::Update {
            superproject: superproject.work_tree.clone(),
            path: superproject.path.clone(),
        };
        entry(ui, icon, tr("Update current submodule"), current, actions);
    }
}

/// The button; `submodules` is that of the repository shown.
pub(super) fn submodules_button(
    ui: &mut Ui,
    submodules: Option<&Submodules>,
    actions: &mut Vec<Action>,
) {
    let superproject = submodules
        .and_then(Submodules::loaded)
        .and_then(|l| l.tree.superproject.as_ref());
    let icon = if superproject.is_some() {
        Icon::NavigateUp
    } else {
        Icon::Submodules
    };
    let blocked = bare::blocks(ui.ctx(), true);
    let enabled = ui.is_enabled() && !blocked;
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("submodules_button");
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let tooltip = match superproject {
        Some(_) => tr("Go to superproject"),
        None => tr("Submodules"),
    };
    let mut main = ui.interact(main_rect, id, sense).on_hover_text(tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tooltip));
    let mut arrow = ui
        .interact(arrow_rect, id.with("arrow"), sense)
        .on_hover_text(tr("Submodule list"));
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Submodule list")));
    if blocked {
        main = main.on_hover_text(tr(bare::REASON));
        arrow = arrow.on_hover_text(tr(bare::REASON));
    }
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    ui.add_enabled_ui(enabled, |ui| {
        paint_split_button(ui, rect, icon, None, shown);
    });
    if enabled && main.clicked() {
        match superproject {
            Some(superproject) => {
                actions.push(Action::Submodule(open(&superproject.work_tree)));
            }
            None => Popup::toggle_id(ui.ctx(), Popup::default_response_id(&arrow)),
        }
    }
    Popup::menu(&arrow).style(popup_style).show(|ui| {
        if let Some(submodules) = submodules {
            dropdown(ui, submodules, actions);
        }
    });
}
