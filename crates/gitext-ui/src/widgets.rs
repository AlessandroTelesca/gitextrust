//! Widgets and helpers with the Git Extensions look: toolbar, toolbar buttons, splitter-aware
//! panels and the revision-grid ref labels.

use egui::{
    Align, Color32, CornerRadius, FontFamily, FontId, Frame, InnerResponse, Layout, Margin, Mesh,
    Painter, Panel, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
    WidgetInfo, epaint::Vertex, pos2, vec2,
};

use crate::fonts;
use crate::icons::{self, Icon};
use crate::theme::{RefKind, lerp, metrics, palette};

// ---------------------------------------------------------------------------------------------
// Toolbar
// ---------------------------------------------------------------------------------------------

/// A Git Extensions toolbar strip: [`metrics::TOOLBAR_HEIGHT`] (25) tall, full width, on the window
/// background, with items laid out left to right and no spacing between buttons (the buttons carry
/// their own margins, like WinForms `ToolStrip` items).
///
/// ```no_run
/// # use gitext_ui::{icons::Icon, widgets};
/// # fn ui(ui: &mut egui::Ui) {
/// widgets::toolbar(ui, |ui| {
///     if widgets::toolbar_button(ui, Icon::Refresh, "Refresh").clicked() { /* ... */ }
///     widgets::toolbar_separator(ui);
///     widgets::toolbar_button_text(ui, Icon::CommitClean, "Commit", "Commit changes");
/// });
/// # }
/// ```
pub fn toolbar<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    let size = vec2(ui.available_width(), metrics::TOOLBAR_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 0.0, palette().window_bg);
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            add_contents(ui)
        },
    )
}

/// A toolbar separator: a [`metrics::TOOLBAR_SEPARATOR_WIDTH`] slot with a 1 px grey vertical line.
pub fn toolbar_separator(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(metrics::TOOLBAR_SEPARATOR_WIDTH, metrics::TOOLBAR_HEIGHT),
        Sense::hover(),
    );
    if ui.is_rect_visible(rect) {
        let x = rect.center().x.floor() + 0.5;
        ui.painter().line_segment(
            [pos2(x, rect.top() + 3.0), pos2(x, rect.bottom() - 3.0)],
            Stroke::new(1.0, palette().toolbar_separator),
        );
    }
    response
}

/// Icon-only toolbar button (23x22). `tooltip` is shown on hover and used as the accessible label.
pub fn toolbar_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    toolbar_button_impl(ui, icon, None, tooltip, false)
}

/// Toolbar button with icon and text (22 tall, width fits the text), e.g. "Commit".
pub fn toolbar_button_text(ui: &mut Ui, icon: Icon, text: &str, tooltip: &str) -> Response {
    toolbar_button_impl(ui, icon, Some(text), tooltip, false)
}

/// Like [`toolbar_button`]/[`toolbar_button_text`] but drawn as pressed when `checked` (toggle buttons).
pub fn toolbar_toggle_button(
    ui: &mut Ui,
    icon: Icon,
    text: Option<&str>,
    tooltip: &str,
    checked: bool,
) -> Response {
    toolbar_button_impl(ui, icon, text, tooltip, checked)
}

fn toolbar_button_impl(
    ui: &mut Ui,
    icon: Icon,
    text: Option<&str>,
    tooltip: &str,
    checked: bool,
) -> Response {
    let p = palette();
    let font = FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional);
    let enabled = ui.is_enabled();

    let galley = text.map(|t| {
        ui.painter()
            .layout_no_wrap(t.to_owned(), font.clone(), p.text)
    });
    // 3 px left/right padding, 16 px icon, 3 px gap before text (WinForms ToolStripButton).
    let width = match &galley {
        Some(g) => 3.0 + metrics::ICON_SIZE + 3.0 + g.size().x.ceil() + 4.0,
        None => metrics::TOOLBAR_ICON_BUTTON_WIDTH,
    };
    // The slot is the full 25 px row; the visible button sits 1 px below its top and 2 px above its
    // bottom (FormBrowse.axaml:31 `Margin="0,1,0,2"`).
    let (slot, response) =
        ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::click());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let response = response.on_hover_text(tooltip);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text.unwrap_or(tooltip)));

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let (bg, border) = if !enabled {
            (None, None)
        } else if response.is_pointer_button_down_on() {
            (Some(p.toolbar_pressed_bg), Some(p.toolbar_hover_border))
        } else if checked {
            (Some(p.toolbar_checked_bg), Some(p.toolbar_hover_border))
        } else if response.hovered() || response.has_focus() {
            (Some(p.toolbar_hover_bg), Some(p.toolbar_hover_border))
        } else {
            (None, None)
        };
        if let Some(bg) = bg {
            painter.rect_filled(rect, 0.0, bg);
        }
        if let Some(border) = border {
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
        }

        let icon_pos = pos2(
            (rect.left() + if galley.is_some() { 3.0 } else { 3.5 }).round(),
            (rect.center().y - metrics::ICON_SIZE / 2.0).round(),
        );
        let icon_rect = Rect::from_min_size(icon_pos, Vec2::splat(metrics::ICON_SIZE));
        let tint = if enabled {
            Color32::WHITE
        } else {
            Color32::from_white_alpha(90)
        };
        let texture = icons::texture(ui.ctx(), icon);
        painter.image(
            texture.id(),
            icon_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            tint,
        );

        if let Some(galley) = galley {
            let color = if enabled {
                p.text
            } else {
                p.button_disabled_text
            };
            let pos = pos2(
                icon_rect.right() + 3.0,
                (rect.center().y - galley.size().y / 2.0).round(),
            );
            painter.galley(pos, galley, color);
        }
    }
    response
}

// ---------------------------------------------------------------------------------------------
// Panels and splitters
// ---------------------------------------------------------------------------------------------

/// Frame of a browse-window pane: panel background with the 1 px `#E0E0E0` section border and no
/// padding (`Border.gitextensions-section`, `Styles/GitExtensionsVisualParity.axaml:~3100`).
pub fn section_frame() -> Frame {
    let p = palette();
    Frame::NONE
        .fill(p.panel_bg)
        .stroke(Stroke::new(metrics::SECTION_BORDER_WIDTH, p.border))
        .inner_margin(Margin::ZERO)
}

/// Frame for the area around the panes: window background with [`metrics::CONTENT_MARGIN`] (6) padding
/// (`mainContentGrid Margin="6"`).
pub fn content_frame() -> Frame {
    Frame::NONE
        .fill(palette().window_bg)
        .inner_margin(Margin::same(metrics::CONTENT_MARGIN as i8))
}

/// Show a resizable [`Panel`] whose splitter looks like Git Extensions'.
///
/// GE's splitters are an invisible 6 px drag target; the only visible separators are the panes'
/// 1 px borders. egui draws the resize line of a hovered/dragged panel in the parent style's
/// `hovered.fg_stroke` / `active.fg_stroke` (the text colour, so black), which is too heavy. This
/// helper gives that line a thin grey (hover) or accent (drag) stroke for the panel's resize handle
/// only; the panel *contents* get the unchanged style back.
///
/// Also removes the permanent separator line so the pane's own border is the only visible rule,
/// and makes the grab area [`metrics::SPLITTER_WIDTH`] wide (set in [`crate::theme::apply`]).
pub fn splitter_panel<R>(
    ui: &mut Ui,
    panel: Panel,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let p = palette();
    let saved = ui.style().clone();
    {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.hovered.fg_stroke = Stroke::new(1.0, p.control_border);
        widgets.active.fg_stroke = Stroke::new(1.0, p.accent);
    }
    let inner_style = saved.clone();
    let response = panel
        .show_separator_line(false)
        .resizable(true)
        .show(ui, move |ui| {
            ui.set_style(inner_style);
            add_contents(ui)
        });
    ui.set_style(saved);
    response
}

// ---------------------------------------------------------------------------------------------
// Ref labels
// ---------------------------------------------------------------------------------------------

/// Options for drawing a ref label.
#[derive(Clone, Debug, PartialEq)]
pub struct RefLabelOptions {
    /// Tinted, gradient-filled capsule (the "Fill ref labels" setting, default off). Without it the
    /// label is an outline only, except on a selected row where it gets a white fill.
    pub fill: bool,
    /// Dashed outline (refs of the superproject; GE also dashes "virtual" tracking labels).
    pub dashed: bool,
    /// Draw the 1 px hover frame in the full ref colour.
    pub highlighted: bool,
    /// The grid row under the label is selected; unfilled labels then get the white background
    /// so their text stays readable on the blue selection.
    pub row_selected: bool,
    /// Proportional font size; defaults to [`metrics::UI_FONT_SIZE`].
    pub font_size: f32,
}

impl Default for RefLabelOptions {
    fn default() -> Self {
        Self {
            fill: false,
            dashed: false,
            highlighted: false,
            row_selected: false,
            font_size: metrics::UI_FONT_SIZE,
        }
    }
}

/// Geometry of a ref label, derived from the text size as in `RevisionGridRefRenderer.cs`.
struct RefLabelLayout {
    galley: std::sync::Arc<egui::Galley>,
    /// Capsule size (excluding the right margin).
    capsule: Vec2,
    /// Whether the checked-out arrow is drawn.
    arrow: bool,
    text_x: f32,
}

impl RefLabelLayout {
    fn new(painter: &Painter, text: &str, kind: RefKind, options: &RefLabelOptions) -> Self {
        // Bold needs `fonts::install`; without it fall back to the regular face instead of
        // panicking inside egui's font code.
        let bold = fonts::bold_family();
        let family =
            if kind == RefKind::Head && painter.ctx().fonts(|f| f.families().contains(&bold)) {
                bold
            } else {
                FontFamily::Proportional
            };
        let color = palette().ref_color(kind);
        let galley = painter.layout_no_wrap(
            text.to_owned(),
            FontId::new(options.font_size, family),
            color,
        );
        let text_w = if text.is_empty() {
            0.0
        } else {
            galley.size().x.ceil()
        };
        let text_h = galley.size().y.ceil();
        // Capsule height: text + 2 * 2 - 1 (`RevisionGridRefRenderer.cs:498`).
        let height = text_h + 2.0 * metrics::REF_LABEL_PADDING_Y - 1.0;
        let arrow = kind == RefKind::Head;
        let pad = if text.is_empty() {
            1.0
        } else {
            metrics::REF_LABEL_PADDING_X
        };
        let text_x = if arrow {
            let arrow_h = (height - 2.0 * 3.0).max(0.0);
            let icon_w = (arrow_h / 2.0).floor();
            let area = icon_w + 2.0 * metrics::REF_LABEL_ICON_PADDING;
            // 1 px offset + icon area + 1 px leading padding (`:739-743`, `:802-811`).
            1.0 + area + 1.0
        } else {
            pad
        };
        let width = text_x + text_w + pad;
        Self {
            galley,
            capsule: vec2(width, height),
            arrow,
            text_x,
        }
    }
}

/// Width a ref label occupies in a row, including the 5 px gap to the next label. Use this to
/// position labels before painting, or just take the value [`paint_ref_label`] returns.
pub fn ref_label_width(
    painter: &Painter,
    text: &str,
    kind: RefKind,
    options: &RefLabelOptions,
) -> f32 {
    RefLabelLayout::new(painter, text, kind, options).capsule.x + metrics::REF_LABEL_MARGIN_RIGHT
}

/// Paint a ref label into a revision-grid cell and return the width used (capsule plus the 5 px
/// right margin), so the caller can place the next label at `rect.left() + used`.
///
/// The label starts at `rect.left()` and is centred vertically in `rect`. Anything beyond
/// `rect.right()` is clipped. Colours and shapes follow `RevisionGridRefRenderer.cs`:
///
/// * base colour from [`crate::theme::Palette::ref_color`] (local `#008000`, remote `#8B0009`, tag `#00008B`,
///   other/stash `#808080`);
/// * unfilled (default): outline `lerp(ref, white, 0.5)`, text `lerp(ref, black, 0.25)`;
/// * filled: vertical gradient `lerp(ref, white, 0.92)` to 90 % of the way to white, outline
///   `lerp(ref, white, 0.83)`, text in the ref colour;
/// * [`RefKind::Head`] draws the text bold with a filled arrow to its left.
pub fn paint_ref_label(
    painter: &Painter,
    rect: Rect,
    text: &str,
    kind: RefKind,
    options: &RefLabelOptions,
) -> f32 {
    let p = palette();
    let layout = RefLabelLayout::new(painter, text, kind, options);
    let used = layout.capsule.x + metrics::REF_LABEL_MARGIN_RIGHT;
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return used;
    }
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect));

    let top = (rect.center().y - layout.capsule.y / 2.0).floor();
    let capsule = Rect::from_min_size(pos2(rect.left().round(), top), layout.capsule);
    let base = p.ref_color(kind);
    let window = p.ref_label_bg;
    let radius = CornerRadius::same(metrics::REF_LABEL_CORNER_RADIUS.round() as u8);

    // Background.
    if options.fill {
        let top_color = lerp(base, window, 0.92);
        let bottom_color = lerp(top_color, window, 0.9);
        painter.add(vertical_gradient(capsule, top_color, bottom_color));
    } else if options.row_selected {
        painter.rect_filled(capsule, radius, window);
    }

    // Outline (the C# `OutlineBrush`).
    let outline = lerp(base, window, if options.fill { 0.83 } else { 0.5 });
    let outline_rect = capsule.shrink(0.5);
    if options.dashed {
        let corners = [
            outline_rect.left_top(),
            outline_rect.right_top(),
            outline_rect.right_bottom(),
            outline_rect.left_bottom(),
            outline_rect.left_top(),
        ];
        painter.extend(Shape::dashed_line(
            &corners,
            Stroke::new(1.0, outline),
            4.0,
            4.0,
        ));
    } else {
        painter.rect_stroke(
            capsule,
            radius,
            Stroke::new(1.0, outline),
            StrokeKind::Inside,
        );
    }
    if options.highlighted {
        painter.rect_stroke(capsule, radius, Stroke::new(1.0, base), StrokeKind::Inside);
    }

    // Arrow for the checked-out branch.
    if layout.arrow {
        let arrow_h = (capsule.height() - 2.0 * 3.0).max(0.0);
        let x = capsule.left() + 1.0 + metrics::REF_LABEL_ICON_PADDING;
        let y = capsule.top() + (capsule.height() - arrow_h) / 2.0;
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x + (arrow_h / 2.0).floor(), y + arrow_h / 2.0),
                pos2(x, y + arrow_h),
            ],
            base,
            Stroke::NONE,
        ));
    }

    // Text.
    if !text.is_empty() {
        let text_color = if options.fill {
            base
        } else {
            lerp(base, Color32::BLACK, 0.25)
        };
        let pos = pos2(
            capsule.left() + layout.text_x,
            (capsule.center().y - layout.galley.size().y / 2.0).round(),
        );
        painter.galley(pos, layout.galley, text_color);
    }

    used
}

fn vertical_gradient(rect: Rect, top: Color32, bottom: Color32) -> Shape {
    let mut mesh = Mesh::default();
    let uv = egui::epaint::WHITE_UV;
    for (pos, color) in [
        (rect.left_top(), top),
        (rect.right_top(), top),
        (rect.right_bottom(), bottom),
        (rect.left_bottom(), bottom),
    ] {
        mesh.vertices.push(Vertex { pos, uv, color });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    Shape::mesh(mesh)
}

/// A ref label widget: allocates the label's size in the current layout, paints it and returns the
/// response (hover/click). The accessible label is the text, so tests can find it with
/// `get_by_label`.
pub fn ref_label(ui: &mut Ui, text: &str, kind: RefKind) -> Response {
    ref_label_with(ui, text, kind, &RefLabelOptions::default())
}

/// [`ref_label`] with explicit [`RefLabelOptions`].
pub fn ref_label_with(
    ui: &mut Ui,
    text: &str,
    kind: RefKind,
    options: &RefLabelOptions,
) -> Response {
    let layout = RefLabelLayout::new(ui.painter(), text, kind, options);
    let size = vec2(
        layout.capsule.x + metrics::REF_LABEL_MARGIN_RIGHT,
        layout.capsule.y,
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    if ui.is_rect_visible(rect) {
        let mut options = options.clone();
        options.highlighted |= response.hovered();
        paint_ref_label(ui.painter(), rect, text, kind, &options);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn ref_label_is_findable_by_text() {
        let mut harness = Harness::new_ui(|ui| {
            crate::fonts::install(ui.ctx());
            crate::theme::apply(ui.ctx());
            ui.horizontal(|ui| {
                ref_label(ui, "main", RefKind::Head);
                ref_label(ui, "origin/main", RefKind::RemoteBranch);
                ref_label(ui, "v1.0", RefKind::Tag);
                ref_label_with(
                    ui,
                    "stash@{0}",
                    RefKind::Stash,
                    &RefLabelOptions {
                        fill: true,
                        dashed: true,
                        ..Default::default()
                    },
                );
            });
        });
        harness.run();
        for label in ["main", "origin/main", "v1.0", "stash@{0}"] {
            harness.get_by_label(label);
        }
    }

    #[test]
    fn toolbar_buttons_are_findable_and_clickable() {
        let mut clicked = false;
        {
            let mut harness = Harness::new_ui(|ui| {
                toolbar(ui, |ui| {
                    if toolbar_button(ui, Icon::Refresh, "Refresh").clicked() {
                        clicked = true;
                    }
                    toolbar_separator(ui);
                    toolbar_button_text(ui, Icon::CommitClean, "Commit", "Commit changes");
                });
            });
            harness.run();
            harness.get_by_label("Commit");
            harness.get_by_label("Refresh").click();
            harness.run();
        }
        assert!(clicked);
    }

    #[test]
    fn paint_ref_label_returns_width_and_grows_with_text() {
        let mut widths = Vec::new();
        let mut harness = Harness::new_ui(|ui| {
            widths.clear();
            let painter = ui.painter().clone();
            let rect = Rect::from_min_size(pos2(10.0, 0.0), vec2(300.0, 25.0));
            let opts = RefLabelOptions::default();
            for (text, kind) in [
                ("a", RefKind::LocalBranch),
                ("a longer branch name", RefKind::LocalBranch),
                ("a", RefKind::Head),
            ] {
                let used = paint_ref_label(&painter, rect, text, kind, &opts);
                assert_eq!(used, ref_label_width(&painter, text, kind, &opts));
                widths.push(used);
            }
        });
        harness.run();
        drop(harness);
        assert!(widths[0] > metrics::REF_LABEL_MARGIN_RIGHT);
        assert!(widths[1] > widths[0]);
        assert!(widths[2] > widths[0], "the HEAD arrow takes room");
    }

    #[test]
    fn splitter_panel_runs_and_restores_style() {
        let mut seen = None;
        let mut harness = Harness::new_ui(|ui| {
            crate::theme::apply(ui.ctx());
            let before = ui.style().visuals.widgets.hovered.fg_stroke;
            let mut inside = None;
            splitter_panel(ui, Panel::left("left"), |ui| {
                inside = Some(ui.style().visuals.widgets.hovered.fg_stroke);
                ui.label("tree");
            });
            seen = Some((before, inside, ui.style().visuals.widgets.hovered.fg_stroke));
        });
        harness.run();
        harness.get_by_label("tree");
        drop(harness);
        let (before, inside, after) = seen.unwrap();
        assert_eq!(inside, Some(before), "contents keep the normal style");
        assert_eq!(after, before, "style restored after the panel");
    }
}
