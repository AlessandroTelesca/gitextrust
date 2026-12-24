//! GE's second toolbar, the filters, and its `»` overflow drop-down.

use egui::{
    Align2, Popup, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, pos2,
    vec2,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use super::menu_widgets::{menu_item, menu_separator, popup_style};
use super::split_button::split_button;
use super::{not_yet, ui_font};

/// Height of the combo/text boxes of the filter strip (`ItemHeight="23"`, `FilterToolBar.axaml`).
const FILTER_BOX_HEIGHT: f32 = 23.0;
/// Width of the filter combo boxes (`Width="100"`, `FilterToolBar.axaml:79,114`).
const FILTER_BOX_WIDTH: f32 = 100.0;

/// A combo-box look-alike of the filter strip (white, 1 px grey border, chevron at the right).
fn filter_box(ui: &mut Ui, tooltip: &str) -> Response {
    let p = palette();
    let enabled = ui.is_enabled();
    let (slot, response) = ui.allocate_exact_size(
        vec2(FILTER_BOX_WIDTH, metrics::TOOLBAR_HEIGHT),
        Sense::hover(),
    );
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(FILTER_BOX_WIDTH, FILTER_BOX_HEIGHT),
    );
    let response = response.on_hover_text(tooltip);
    response.widget_info(|| WidgetInfo::labeled(Role::TextInput, enabled, tooltip));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, p.window_bg);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(
                1.0,
                // The disabled border cannot be seen on the dark window.
                if enabled || p.dark {
                    p.control_border
                } else {
                    p.button_disabled_border
                },
            ),
            StrokeKind::Inside,
        );
        let c = pos2(rect.right() - 10.0, rect.center().y);
        painter.add(Shape::line(
            vec![
                pos2(c.x - 3.0, c.y - 1.5),
                pos2(c.x, c.y + 1.5),
                pos2(c.x + 3.0, c.y - 1.5),
            ],
            Stroke::new(
                1.0,
                if enabled {
                    p.text_muted
                } else {
                    p.button_disabled_text
                },
            ),
        ));
    }
    response
}

/// A caption of the filter strip ("Branches:", "Filter:").
fn filter_label(ui: &mut Ui, text: &str) {
    ui.add_space(3.0);
    ui.label(text);
    ui.add_space(3.0);
}

/// The items of the filter toolbar's two groups, as the overflow drop-down lists them.
const BRANCH_ITEMS: [(Icon, &str); 5] = [
    (Icon::Filter, "Advanced filter"),
    (Icon::File, "Show reflog"),
    (Icon::BranchLocal, "Show branches"),
    (Icon::BranchLocal, "Branch filter"),
    (Icon::Filter, "Branch type"),
];
const TEXT_ITEMS: [(Icon, &str); 3] = [
    (Icon::Filter, "Revision filter"),
    (Icon::Filter, "Filter type"),
    (Icon::Merge, "Show only first parent"),
];

/// Placeholder for GE's second toolbar, `UserControls/FilterToolBar.axaml` (inert in phase A):
/// advanced filter, reflog, branch filter, text filter. Groups that do not fit are listed by the
/// `»` overflow button, like the C# `NativeToolStrip` does.
pub(super) fn filter_strip(ui: &mut Ui) {
    const GROUP_BRANCH: f32 = 32.0 + 23.0 + 32.0 + 60.0 + FILTER_BOX_WIDTH + 32.0;
    const GROUP_TEXT: f32 = 6.0 + 40.0 + FILTER_BOX_WIDTH + 32.0 + 23.0;
    const OVERFLOW_WIDTH: f32 = 20.0;
    // Items past the edge widen `max_rect`, not what is visible.
    let edge = ui.max_rect().right().min(ui.clip_rect().right());
    // The `»` button takes its room from the groups once it is needed.
    let reserved = if ui.available_width() >= GROUP_BRANCH + GROUP_TEXT {
        0.0
    } else {
        OVERFLOW_WIDTH
    };
    let branch_fits = ui.available_width() >= GROUP_BRANCH + reserved;
    if branch_fits {
        split_button(ui, Icon::Filter, None, &not_yet("Advanced filter"));
        widgets::toolbar_button(ui, Icon::File, &not_yet("Show reflog"));
        split_button(ui, Icon::BranchLocal, None, &not_yet("Show branches"));
        filter_label(ui, "Branches:");
        filter_box(ui, &not_yet("Branch filter"));
        split_button(ui, Icon::Filter, None, &not_yet("Branch type"));
    }
    let text_fits = branch_fits && ui.available_width() >= GROUP_TEXT + reserved;
    if text_fits {
        widgets::toolbar_separator(ui);
        filter_label(ui, "Filter:");
        filter_box(ui, &not_yet("Revision filter"));
        split_button(ui, Icon::Filter, None, &not_yet("Filter type"));
        widgets::toolbar_button(ui, Icon::Merge, &not_yet("Show only first parent"));
    }
    if text_fits {
        return;
    }
    // At the right end. In a narrow window it takes the place of the button cut off there.
    let rect = Rect::from_min_size(
        pos2(
            edge - OVERFLOW_WIDTH,
            ui.max_rect().center().y - metrics::TOOLBAR_BUTTON_HEIGHT / 2.0,
        ),
        vec2(OVERFLOW_WIDTH, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let button = ui.interact(rect, ui.scope_id().with("overflow"), Sense::click());
    let enabled = ui.is_enabled();
    button.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "More toolbar items"));
    let p = palette();
    let hot = enabled && (button.hovered() || button.has_focus());
    let bg = if hot { p.toolbar_hover_bg } else { p.window_bg };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "»",
        ui_font(),
        if enabled {
            p.text
        } else {
            p.button_disabled_text
        },
    );
    Popup::menu(&button).style(popup_style).show(|ui| {
        let branch: &[(Icon, &str)] = if branch_fits { &[] } else { &BRANCH_ITEMS };
        let entry = |ui: &mut Ui, &(icon, text): &(Icon, &str)| {
            menu_item(ui, Some(icon), text, None, false).on_hover_text(not_yet(text));
        };
        branch.iter().for_each(|item| entry(ui, item));
        if !branch.is_empty() {
            menu_separator(ui);
        }
        TEXT_ITEMS.iter().for_each(|item| entry(ui, item));
    });
}
