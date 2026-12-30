//! The file explorer and Git bash buttons.

use egui::{Popup, Rect, Role, Sense, Ui, WidgetInfo, vec2};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, widgets};

use crate::external_ops::ExternalCommand;
use crate::ui_chrome::menu_widgets::{menu_item, menu_separator, popup_style};
use crate::ui_chrome::split_button::{SPLIT_ARROW_WIDTH, paint_split_button};
use crate::{Action, GitExtApp};

pub(super) fn shell_buttons(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let explorer = tr("Browse in file explorer (Ctrl+Shift+O)");
    if widgets::toolbar_button(ui, Icon::FileExplorer, explorer).clicked() {
        actions.push(Action::External(ExternalCommand::FileExplorer(None)));
    }
    terminal_button(ui, app, actions);
}

/// GE's shell split button: the button opens the terminal, the arrow the others that are there.
fn terminal_button(ui: &mut Ui, app: &mut GitExtApp, actions: &mut Vec<Action>) {
    let enabled = ui.is_enabled();
    let tooltip = match app.external.terminal() {
        Ok(t) => trf(
            "Git bash: open {0} in the repository folder (Ctrl+G)",
            &[&t.name],
        ),
        Err(_) => tr("Git bash: no terminal found").to_owned(),
    };
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("terminal_button");
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(&tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &tooltip));
    let arrow = ui
        .interact(arrow_rect, id.with("arrow"), Sense::click())
        .on_hover_text(tr("Terminals"));
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Terminals")));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, Icon::Console, None, shown);
    if main.clicked() {
        actions.push(Action::External(ExternalCommand::Terminal(None)));
    }
    Popup::menu(&arrow).style(popup_style).show(|ui| {
        let terminals = app.external.terminals();
        if terminals.is_empty() {
            menu_item(ui, None, tr("(none found)"), None, false);
        }
        for terminal in terminals {
            let item = menu_item(ui, Some(Icon::Console), &terminal.name, None, true)
                .on_hover_text(terminal.program.display().to_string());
            if item.clicked() {
                let command = ExternalCommand::Terminal(Some(terminal.program));
                actions.push(Action::External(command));
                ui.close();
            }
        }
        menu_separator(ui);
        if menu_item(
            ui,
            Some(Icon::Settings),
            tr("Terminal settings..."),
            None,
            true,
        )
        .clicked()
        {
            actions.push(Action::Settings);
            ui.close();
        }
    });
}
