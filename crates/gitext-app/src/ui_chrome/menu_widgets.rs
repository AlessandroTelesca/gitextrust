//! The widgets of dropdown menus: rows, separators, submenus and context menus.

use std::time::Duration;

use egui::containers::menu::{MenuButton, MenuState, SubMenu, SubMenuButton, menu_style};
use egui::{
    Color32, Context, Id, LayerId, Margin, Popup, Rect, Response, Role, Sense, Shape, Stroke,
    StrokeKind, Style, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use gitext_ui::theme::{icon_tint, metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use super::ui_font;

/// Height of a dropdown row (`MenuItem` `Height=22`, `Styles/GitExtensionsVisualParity.axaml:2058`).
const MENU_ROW_HEIGHT: f32 = 22.0;
/// X of the icon inside a row (the 24 px image column).
const MENU_ICON_X: f32 = 5.0;
/// X of the caption: the image/check gutter (`NativeMenuSeparatorChrome Margin="28,0,1,0"`,
/// `GitExtensionsVisualParity.axaml:2219` starts the separator where the caption starts).
const MENU_TEXT_X: f32 = 28.0;
/// Space between caption and shortcut / right margin after the shortcut:
/// `MenuInputGestureTextMargin` = `7,0,10,0` (`GitExtensionsVisualParity.axaml:238`).
const MENU_GESTURE_GAP: f32 = 7.0;
const MENU_GESTURE_RIGHT: f32 = 10.0;
/// Room for the submenu arrow: 10 px arrow plus 8 px right padding (`:2147-2151`).
const MENU_ARROW_SPACE: f32 = 18.0;
/// Minimum width of a dropdown.
const MENU_MIN_WIDTH: f32 = 180.0;
/// Height of a dropdown separator (`Separator Height=6`, `:2227`).
const MENU_SEPARATOR_HEIGHT: f32 = 6.0;

/// Style of the buttons in the menu bar: no frame of their own, the header paints its own
/// hover/open look (see [`bar_menu`]).
pub(super) fn bar_style(style: &mut Style) {
    let w = &mut style.visuals.widgets;
    for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        v.bg_fill = Color32::TRANSPARENT;
        v.weak_bg_fill = Color32::TRANSPARENT;
        v.bg_stroke = Stroke::NONE;
        v.expansion = 0.0;
    }
}

/// Style inside dropdowns: rows are flush (no spacing), the frame only keeps a 2 px top/bottom
/// padding, the border is the 1 px `#808080` window stroke.
pub(crate) fn popup_style(style: &mut Style) {
    menu_style(style);
    // `GitExtensionsMenuRenderedBackgroundBrush` (#FDFDFD), not the white window fill.
    style.visuals.window_fill = palette().menu_popup_bg;
    style.spacing.item_spacing = Vec2::ZERO;
    style.spacing.menu_margin = Margin {
        left: 0,
        right: 0,
        top: 2,
        bottom: 2,
    };
}

/// The shape behind a top-level header: hover = `#B3D7F2` with a `#0078D4` border, open = the
/// light gradient with a `#808080` border (`GitExtensionsNativeMenu*Brush`).
fn header_shape(rect: Rect, open: bool) -> Shape {
    let p = palette();
    if open {
        let mut mesh = egui::Mesh::default();
        let uv = egui::epaint::WHITE_UV;
        for (pos, color) in [
            (rect.left_top(), p.menu_open_top),
            (rect.right_top(), p.menu_open_top),
            (rect.right_bottom(), p.menu_open_bottom),
            (rect.left_bottom(), p.menu_open_bottom),
        ] {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        Shape::Vec(vec![
            Shape::mesh(mesh),
            Shape::rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.menu_open_border),
                StrokeKind::Inside,
            ),
        ])
    } else {
        Shape::Vec(vec![
            Shape::rect_filled(rect, 0.0, p.menu_selected_bg),
            Shape::rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.menu_selected_border),
                StrokeKind::Inside,
            ),
        ])
    }
}

/// A right-click menu in the look of the dropdowns.
///
/// Clicking an entry (or Escape) takes the keyboard from the list whose menu it is, and egui does
/// not give it back, so that list is remembered while the menu is open and
/// [`restore_menu_focus`] focuses it again.
pub(crate) fn context_menu(response: &Response, content: impl FnOnce(&mut Ui)) {
    let ctx = &response.ctx;
    let popup = Popup::default_response_id(response);
    let shown = Popup::context_menu(response)
        .style(popup_style)
        .show(content);
    if shown.is_none() {
        return;
    }
    let key = menu_focus_key(ctx);
    if Popup::is_id_open(ctx, popup) {
        // Not a widget of the menu itself, which its arrow keys can focus.
        let focus = ctx.memory(|m| m.focused()).filter(|&id| {
            ctx.read_response(id)
                .is_some_and(|r| r.layer_id == response.layer_id)
        });
        if let Some(focus) = focus {
            let saved = MenuFocus {
                popup,
                focus,
                layer: response.layer_id,
                passes_after_close: None,
            };
            ctx.data_mut(|d| d.insert_temp(key, saved));
        }
    } else if let Some(mut saved) = ctx.data(|d| d.get_temp::<MenuFocus>(key))
        && saved.popup == popup
    {
        // A dialog that the pick opens is first drawn in the next pass, and counts as modal in
        // the one after that.
        saved.passes_after_close = Some(2);
        ctx.data_mut(|d| d.insert_temp(key, saved));
        ctx.request_repaint();
    }
}

/// Who had the keyboard under the context menu of a window.
#[derive(Clone, Copy)]
struct MenuFocus {
    popup: Id,
    focus: Id,
    layer: LayerId,
    /// `None` while the menu is open, then the passes left before the keyboard is handed back.
    passes_after_close: Option<u8>,
}

fn menu_focus_key(ctx: &Context) -> Id {
    Id::unique(("menu_focus", ctx.viewport_id()))
}

/// Run at the end of every pass: after a context menu has closed, give the keyboard back to the
/// list it belonged to. A dialog the pick opened comes first; the list gets the keyboard when the
/// dialog is gone. Whatever else took the keyboard by then keeps it.
pub(crate) fn restore_menu_focus(ctx: &Context) {
    let key = menu_focus_key(ctx);
    let Some(mut saved) = ctx.data(|d| d.get_temp::<MenuFocus>(key)) else {
        return;
    };
    let Some(passes) = saved.passes_after_close else {
        return;
    };
    if passes > 0 {
        saved.passes_after_close = Some(passes - 1);
        ctx.data_mut(|d| d.insert_temp(key, saved));
        ctx.request_repaint();
        return;
    }
    if !ctx.memory(|m| m.allows_interaction(saved.layer)) {
        // Under a modal dialog. Look again: closing it need not cause the pass that would notice.
        ctx.request_repaint_after(Duration::from_millis(100));
        return;
    }
    ctx.data_mut(|d| d.remove::<MenuFocus>(key));
    if ctx.memory(|m| m.focused()).is_none() {
        ctx.memory_mut(|m| m.request_focus(saved.focus));
        ctx.request_repaint();
    }
}

/// A top-level menu: a 19 px high header with 8 px side padding and a dropdown.
pub(super) fn bar_menu<R>(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui) -> R) {
    let backdrop = ui.painter().add(Shape::Noop);
    // A menu higher than what is below the bar scrolls: moved up it would cover the bar.
    let below = ui.ctx().content_rect().bottom() - ui.max_rect().bottom() - 6.0;
    let (response, popup) = MenuButton::new(title).ui(ui, |ui| {
        // Else egui gives a popup 400 px at most, and the Commands menu is longer.
        ui.set_max_height(below);
        let area = egui::ScrollArea::vertical().max_height(below);
        widgets::scroll_area(ui, area, content).inner
    });
    let open = popup.is_some();
    if open || response.hovered() {
        ui.painter()
            .set(backdrop, header_shape(response.rect, open));
    }
}

/// One dropdown row: a 24 px image column (with the 16 px `icon` if any), the caption, an optional
/// right-aligned `shortcut`, and for submenus an arrow. `hot` forces the hover look (open submenu).
pub(super) fn menu_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    enabled: bool,
    arrow: bool,
    hot: bool,
) -> Response {
    let p = palette();
    let font = ui_font();
    let caption = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let gesture = shortcut.map(|s| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), font, Color32::PLACEHOLDER)
    });
    let mut width = MENU_TEXT_X + caption.size().x.ceil();
    if let Some(g) = &gesture {
        width += MENU_GESTURE_GAP + g.size().x.ceil() + MENU_GESTURE_RIGHT;
    } else {
        width += MENU_GESTURE_RIGHT;
    }
    if arrow {
        width += MENU_ARROW_SPACE;
    }
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    // Allocate the content's width, which is what sizes the dropdown, but paint across the
    // justified response rect: highlight, shortcut and arrow belong to the dropdown's right edge.
    let response = ui.allocate_response(vec2(width.max(MENU_MIN_WIDTH), MENU_ROW_HEIGHT), sense);
    let rect = response.rect;
    response.widget_info(|| WidgetInfo::labeled(Role::MenuItem, enabled, text));
    // A menu higher than the window scrolls to what the arrow keys highlight.
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if enabled && (hot || response.hovered() || response.has_focus()) {
            // The selection is inset by `Margin="2,0,1,0"` (GitExtensionsVisualParity.axaml:2084-2086).
            let sel = Rect::from_min_max(rect.min + vec2(2.0, 0.0), rect.max - vec2(1.0, 0.0));
            painter.rect_filled(sel, 0.0, p.menu_selected_bg);
            painter.rect_stroke(
                sel,
                0.0,
                Stroke::new(1.0, p.menu_selected_border),
                StrokeKind::Inside,
            );
        }
        let color = if enabled {
            p.text
        } else {
            p.button_disabled_text
        };
        if let Some(icon) = icon {
            let icon_rect = Rect::from_min_size(
                pos2(
                    rect.left() + MENU_ICON_X,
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
        }
        let caption_pos = pos2(
            rect.left() + MENU_TEXT_X,
            (rect.center().y - caption.size().y / 2.0).round(),
        );
        painter.galley(caption_pos, caption, color);
        if let Some(g) = gesture {
            let mut right = rect.right() - MENU_GESTURE_RIGHT;
            if arrow {
                right -= MENU_ARROW_SPACE;
            }
            painter.galley(
                pos2(
                    right - g.size().x,
                    (rect.center().y - g.size().y / 2.0).round(),
                ),
                g,
                color,
            );
        }
        if arrow {
            let arrow_rect = Rect::from_center_size(
                pos2(rect.right() - 13.0, rect.center().y),
                vec2(10.0, 12.0),
            );
            painter.add(SubMenuButton::arrow_shape(arrow_rect, color));
        }
    }
    response
}

/// A dropdown item: `menu_item(ui, Some(Icon::Refresh), "Refresh", Some("F5"), true)`.
pub(crate) fn menu_item(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    enabled: bool,
) -> Response {
    menu_row(ui, icon, text, shortcut, enabled, false, false)
}

/// A dropdown separator: a 1 px `#BDBDBD` line from the caption column to 1 px short of the right
/// edge (`Margin="28,0,1,0"`).
pub(crate) fn menu_separator(ui: &mut Ui) {
    // Allocate next to no width, or the separator would size the dropdown instead of its widest
    // row. The line is painted beyond that rect, up to the dropdown's edge: egui measures a
    // dropdown in an invisible first pass, so `max_rect` is the measured width once it shows.
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, MENU_SEPARATOR_HEIGHT), Sense::hover());
    if ui.is_rect_visible(rect) {
        let y = rect.center().y.floor() + 0.5;
        ui.painter().line_segment(
            [
                pos2(rect.left() + MENU_TEXT_X, y),
                pos2(ui.max_rect().right() - 1.0, y),
            ],
            Stroke::new(1.0, palette().toolbar_separator),
        );
    }
}

/// A row that opens a submenu on hover.
pub(crate) fn submenu<R>(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    content: impl FnOnce(&mut Ui) -> R,
) {
    let id = ui.next_auto_id();
    let open = MenuState::from_ui(ui, |state, _| {
        state.open_item == Some(SubMenu::id_from_widget_id(id))
    });
    let response = menu_row(ui, icon, text, None, true, true, open);
    SubMenu::new().show(ui, &response, content);
}

/// A submenu row whose submenu has nothing to offer.
pub(crate) fn disabled_submenu(ui: &mut Ui, icon: Option<Icon>, text: &str) -> Response {
    menu_row(ui, icon, text, None, false, true, false)
}

/// One entry of a stub menu: icon, caption. `SEP` is a separator.
pub(super) type Entry = (Option<Icon>, &'static str);

pub(super) const SEP: Entry = (None, "");

/// Entries that need later phases: shown with their GE icon, inert and greyed.
pub(super) fn stub_entries(ui: &mut Ui, entries: &[Entry]) {
    for &(icon, text) in entries {
        if text.is_empty() {
            menu_separator(ui);
        } else {
            menu_item(ui, icon, text, None, false);
        }
    }
}

/// A dropdown item of a choice: the chosen one has a dot in the image column.
pub(super) fn menu_check(ui: &mut Ui, text: &str, checked: bool) -> Response {
    let response = menu_item(ui, None, text, None, true);
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, checked, text));
    if checked && ui.is_rect_visible(response.rect) {
        let c = pos2(
            response.rect.left() + MENU_ICON_X + metrics::ICON_SIZE / 2.0,
            response.rect.center().y,
        );
        let points = vec![
            c + vec2(-4.0, 0.0),
            c + vec2(-1.0, 3.0),
            c + vec2(4.0, -3.0),
        ];
        ui.painter()
            .add(Shape::line(points, Stroke::new(1.5, palette().text)));
    }
    response
}

pub(super) fn menu_radio(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let response = menu_item(ui, None, text, None, true);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, text));
    if selected && ui.is_rect_visible(response.rect) {
        let center = pos2(
            response.rect.left() + MENU_ICON_X + metrics::ICON_SIZE / 2.0,
            response.rect.center().y,
        );
        ui.painter().circle_filled(center, 3.0, palette().text);
    }
    response
}
