//! The split button of the toolbar and the filter strip.

use egui::{
    Color32, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2,
    vec2,
};
use gitext_ui::theme::{icon_tint, metrics, palette};
use gitext_ui::{Icon, icons};

use super::ui_font;

/// Width of the drop-down part of a toolbar split button.
pub(crate) const SPLIT_ARROW_WIDTH: f32 = 9.0;

/// A toolbar split button (`IconSplitButton`): icon, optional caption and a drop-down part.
/// Icon-only ones are 32 px wide ([`metrics::TOOLBAR_SPLIT_BUTTON_WIDTH`]).
pub(super) fn split_button(ui: &mut Ui, icon: Icon, text: Option<&str>, tooltip: &str) -> Response {
    let enabled = ui.is_enabled();
    let galley = text.map(|t| {
        ui.painter()
            .layout_no_wrap(t.to_owned(), ui_font(), Color32::PLACEHOLDER)
    });
    // Same geometry as `widgets::toolbar_button_text`: 3 px padding, 16 px icon, 3 px gap, 4 px
    // trailing padding; then the drop-down part.
    let width = match &galley {
        Some(g) => 3.0 + metrics::ICON_SIZE + 3.0 + g.size().x.ceil() + 4.0 + SPLIT_ARROW_WIDTH,
        None => metrics::TOOLBAR_SPLIT_BUTTON_WIDTH,
    };
    let (slot, response) =
        ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::click());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let response = response.on_hover_text(tooltip);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text.unwrap_or(tooltip)));
    paint_split_button(ui, rect, icon, galley, &response);
    response
}

/// Draw a split button into `rect`; `response` says whether it is hovered or pressed.
pub(crate) fn paint_split_button(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    galley: Option<std::sync::Arc<egui::Galley>>,
    response: &Response,
) {
    let p = palette();
    let enabled = ui.is_enabled();
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let pressed = response.is_pointer_button_down_on();
        let hot = enabled && (pressed || response.hovered() || response.has_focus());
        if hot {
            painter.rect_filled(
                rect,
                0.0,
                if pressed {
                    p.toolbar_pressed_bg
                } else {
                    p.toolbar_hover_bg
                },
            );
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.toolbar_hover_border),
                StrokeKind::Inside,
            );
            let x = (rect.right() - SPLIT_ARROW_WIDTH).floor() + 0.5;
            painter.line_segment(
                [pos2(x, rect.top() + 1.0), pos2(x, rect.bottom() - 1.0)],
                Stroke::new(1.0, p.toolbar_hover_border),
            );
        }
        let color = if enabled {
            p.text
        } else {
            p.button_disabled_text
        };
        let icon_rect = Rect::from_min_size(
            pos2(
                (rect.left() + if galley.is_some() { 3.0 } else { 3.5 }).round(),
                (rect.center().y - metrics::ICON_SIZE / 2.0).round(),
            ),
            Vec2::splat(metrics::ICON_SIZE),
        );
        painter.image(
            icons::texture(ui.ctx(), icon).id(),
            icon_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            icon_tint(enabled),
        );
        if let Some(galley) = galley {
            painter.galley(
                pos2(
                    icon_rect.right() + 3.0,
                    (rect.center().y - galley.size().y / 2.0).round(),
                ),
                galley,
                color,
            );
        }
        let c = pos2(
            rect.right() - SPLIT_ARROW_WIDTH / 2.0 - 0.5,
            rect.center().y,
        );
        painter.add(Shape::convex_polygon(
            vec![
                pos2(c.x - 2.5, c.y - 1.5),
                pos2(c.x + 2.5, c.y - 1.5),
                pos2(c.x, c.y + 1.5),
            ],
            color,
            Stroke::NONE,
        ));
    }
}
