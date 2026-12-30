//! The left panel toggle and the layout buttons: split view and where the commit info is.

use egui::{Popup, Rect, Role, Sense, Ui, WidgetInfo, vec2};
use gitext_i18n::tr;
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, widgets};

use crate::Action;
use crate::config::{CommitInfoPosition, LayoutPrefs};
use crate::ui_chrome::menu_widgets::{menu_item, popup_style};
use crate::ui_chrome::split_button::{SPLIT_ARROW_WIDTH, paint_split_button};
use crate::view_ops::LayoutCommand;

/// The choices of the drop-down, with GE's icons and captions.
const POSITIONS: [(CommitInfoPosition, Icon, &str); 3] = [
    (
        CommitInfoPosition::Below,
        Icon::LayoutFooterTab,
        "Commit info below graph",
    ),
    (
        CommitInfoPosition::Left,
        Icon::LayoutSidebarTopLeft,
        "Commit info left of graph",
    ),
    (
        CommitInfoPosition::Right,
        Icon::LayoutSidebarTopRight,
        "Commit info right of graph",
    ),
];

pub(super) fn layout_buttons(
    ui: &mut Ui,
    has_repo: bool,
    layout: LayoutPrefs,
    actions: &mut Vec<Action>,
) {
    if widgets::toolbar_toggle_button(
        ui,
        Icon::LayoutSidebarLeft,
        None,
        tr("Toggle left panel"),
        layout.show_left_panel,
    )
    .clicked()
    {
        actions.push(Action::ToggleLeftPanel);
    }
    ui.add_enabled_ui(has_repo, |ui| {
        if widgets::toolbar_toggle_button(
            ui,
            Icon::LayoutFooter,
            None,
            tr("Toggle split view layout"),
            layout.split_view,
        )
        .clicked()
        {
            actions.push(Action::Layout(LayoutCommand::ToggleSplitView));
        }
        position_button(ui, layout.commit_info, actions);
    });
}

/// GE's `menuCommitInfoPosition`: the button goes to the next position, the arrow chooses one.
fn position_button(ui: &mut Ui, position: CommitInfoPosition, actions: &mut Vec<Action>) {
    let enabled = ui.is_enabled();
    let chosen = POSITIONS.iter().find(|(p, ..)| *p == position);
    let (_, icon, caption) = *chosen.unwrap_or(&POSITIONS[0]);
    let caption = tr(caption);
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("commit_info_position");
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(caption);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, caption));
    let arrow_tip = tr("Commit info position");
    let arrow = ui
        .interact(arrow_rect, id.with("arrow"), Sense::click())
        .on_hover_text(arrow_tip);
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, arrow_tip));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, icon, None, shown);
    if main.clicked() {
        actions.push(Action::Layout(LayoutCommand::NextCommitInfo));
    }
    Popup::menu(&arrow).style(popup_style).show(|ui| {
        for (to, icon, text) in POSITIONS {
            if menu_item(ui, Some(icon), tr(text), None, true).clicked() {
                actions.push(Action::Layout(LayoutCommand::CommitInfo(to)));
                ui.close();
            }
        }
    });
}
