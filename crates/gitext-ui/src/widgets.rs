//! Widgets and helpers with the Git Extensions look: toolbar, toolbar buttons, splitter-aware
//! panels and the revision-grid ref labels.

use std::ops::Range;
use std::sync::Arc;

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Frame, InnerResponse, Layout, Margin, Mesh,
    Painter, Panel, Rect, Response, Role, ScrollArea, Sense, Shape, Stroke, StrokeKind, Style,
    TextEdit, Ui, UiBuilder, Vec2, WidgetInfo, WidgetText,
    epaint::Vertex,
    pos2,
    scroll_area::ScrollAreaOutput,
    text::{LayoutJob, TextWrapping},
    vec2,
};

use crate::fonts;
use crate::icons::{self, Icon};
use crate::theme::{RefKind, icon_tint, lerp, metrics, palette};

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
        let tint = icon_tint(enabled);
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
// Progress
// ---------------------------------------------------------------------------------------------

/// GE's indeterminate progress bar: a piece that runs across, for work of unknown size. It
/// repaints for as long as it is on screen, so show it only while the work runs.
pub fn marquee(ui: &mut Ui, height: f32) -> Response {
    const SECONDS: f64 = 1.5;
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let (track, fill) = (visuals.extreme_bg_color, visuals.selection.bg_fill);
        let piece = rect.width() / 4.0;
        let at = (ui.input(|i| i.time) / SECONDS).fract() as f32;
        let left = rect.left() - piece + at * (rect.width() + piece);
        let moving = Rect::from_min_size(pos2(left, rect.top()), vec2(piece, rect.height()));
        ui.painter().rect_filled(rect, 0.0, track);
        ui.painter().rect_filled(moving.intersect(rect), 0.0, fill);
        ui.ctx().request_repaint();
    }
    response
}

// ---------------------------------------------------------------------------------------------
// Radio buttons
// ---------------------------------------------------------------------------------------------

/// Draw the radio buttons of `add` with the border of a check box. egui has no widget theme for
/// them, so their border would be a button's.
pub fn with_toggle_border<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let saved = ui.visuals().widgets.clone();
    let color = palette().toggle_border;
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_stroke.color = color;
    widgets.noninteractive.bg_stroke.color = color;
    let result = add(ui);
    ui.visuals_mut().widgets = saved;
    result
}

/// [`Ui::radio_value`] in [`with_toggle_border`].
pub fn radio_value<Value: PartialEq>(
    ui: &mut Ui,
    current: &mut Value,
    alternative: Value,
    text: impl Into<WidgetText>,
) -> Response {
    with_toggle_border(ui, |ui| ui.radio_value(current, alternative, text.into()))
}

/// [`Ui::radio`] in [`with_toggle_border`].
pub fn radio(ui: &mut Ui, checked: bool, text: impl Into<WidgetText>) -> Response {
    with_toggle_border(ui, |ui| ui.radio(checked, text.into()))
}

// ---------------------------------------------------------------------------------------------
// Text boxes
// ---------------------------------------------------------------------------------------------

/// Inner margin of a GE `TextBox` (`Padding="3,1"`, `GitExtensionsVisualParity.axaml` ~795).
pub const TEXT_BOX_MARGIN: Margin = Margin {
    left: 3,
    right: 3,
    top: 1,
    bottom: 1,
};

/// A single-line text box like GE's: 3 px left/right and 1 px top/bottom padding, text centred
/// vertically. `margin` only applies while egui draws the frame; with a custom `.frame(..)` use
/// [`text_box_frameless`].
pub fn text_box(text: &mut String) -> TextEdit<'_> {
    TextEdit::singleline(text)
        .margin(TEXT_BOX_MARGIN)
        .align(Align2::LEFT_CENTER)
}

/// A frameless [`text_box`]: egui ignores `.margin(..)` when `.frame(..)` is set, so the padding
/// has to be the frame's own inner margin. The caller paints the box background and border.
pub fn text_box_frameless(text: &mut String) -> TextEdit<'_> {
    TextEdit::singleline(text)
        .frame(Frame::NONE.inner_margin(TEXT_BOX_MARGIN))
        .align(Align2::LEFT_CENTER)
}

// ---------------------------------------------------------------------------------------------
// Scroll areas
// ---------------------------------------------------------------------------------------------

/// Give `style` the Git Extensions scroll bar colours: track `#F0F0F0`, thumb `#CDCDCD`, hovered
/// `#A6A6A6`, dragged `#858585`.
///
/// egui has no scroll bar colours of its own: it paints the track with `extreme_bg_color` and the
/// thumb with `widgets.{inactive,hovered,active}.bg_fill`, which the theme must keep white or
/// button-coloured for text edits, check boxes and sliders. So this only touches a copy of the
/// style, around a single scroll area, see [`scroll_area`].
pub fn scroll_area_style(style: &mut Style) {
    let p = palette();
    let v = &mut style.visuals;
    v.extreme_bg_color = p.scrollbar_track;
    v.widgets.inactive.bg_fill = p.scrollbar_thumb;
    v.widgets.hovered.bg_fill = p.scrollbar_thumb_hover;
    v.widgets.active.bg_fill = p.scrollbar_thumb_active;
}

/// Show a [`ScrollArea`] with visible Git Extensions scroll bars. **Use this instead of
/// `area.show(ui, ..)`** (and [`scroll_area_rows`] instead of `show_rows`).
///
/// The scroll bar colours of [`scroll_area_style`] are in effect only while the bars are painted:
/// `add_contents` gets the unchanged style, so widgets inside look as usual. Always-visible,
/// opaque 17 px bars and the absence of the fade gradient come from [`crate::theme::apply`] and
/// apply to every `ScrollArea`, but without this wrapper the thumb is nearly white on white.
///
/// ```no_run
/// # use gitext_ui::widgets;
/// # fn ui(ui: &mut egui::Ui) {
/// widgets::scroll_area(ui, egui::ScrollArea::both().auto_shrink([false, false]), |ui| {
///     ui.label("long content");
/// });
/// # }
/// ```
pub fn scroll_area<R>(
    ui: &mut Ui,
    area: ScrollArea,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> ScrollAreaOutput<R> {
    let saved = ui.style().clone();
    scroll_area_style(ui.style_mut());
    let inner = saved.clone();
    let out = area.show(ui, move |ui| {
        ui.set_style(inner);
        add_contents(ui)
    });
    paint_scroll_corner(ui, &saved, &out);
    ui.set_style(saved);
    out
}

/// Fill the square where the vertical and the horizontal bar meet with the track colour: egui
/// leaves it unpainted, so the window background (white) shows through, GE paints it `#F0F0F0`.
fn paint_scroll_corner<R>(ui: &Ui, style: &Style, out: &ScrollAreaOutput<R>) {
    let both = out.content_size.x > out.inner_rect.width() + 0.5
        && out.content_size.y > out.inner_rect.height() + 0.5;
    if both {
        let corner = Rect::from_min_size(
            out.inner_rect.right_bottom(),
            Vec2::splat(style.spacing.scroll.allocated_width()),
        );
        ui.painter()
            .rect_filled(corner, 0.0, palette().scrollbar_track);
    }
}

/// [`scroll_area`] for [`ScrollArea::show_rows`] (virtualised lists of fixed-height rows). The
/// rows lie below one another, also where the list itself stands beside something: a scroll area
/// takes the layout of its parent, which would put them side by side there.
pub fn scroll_area_rows<R>(
    ui: &mut Ui,
    area: ScrollArea,
    row_height: f32,
    total_rows: usize,
    add_rows: impl FnOnce(&mut Ui, Range<usize>) -> R,
) -> ScrollAreaOutput<R> {
    let saved = ui.style().clone();
    scroll_area_style(ui.style_mut());
    let inner = saved.clone();
    let below = egui::Layout::top_down(egui::Align::Min);
    let out = ui.with_layout(below, |ui| {
        area.show_rows(ui, row_height, total_rows, move |ui, range| {
            ui.set_style(inner);
            add_rows(ui, range)
        })
    });
    let out = out.inner;
    paint_scroll_corner(ui, &saved, &out);
    ui.set_style(saved);
    out
}

// ---------------------------------------------------------------------------------------------
// Ref labels
// ---------------------------------------------------------------------------------------------

/// Edge shape of a ref label (`RefLabelShape`, `RevisionGridRefRenderer.cs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RefLabelShape {
    /// Pick by kind: tags are [`RefLabelShape::PointLeft`], everything else [`RefLabelShape::Rect`].
    #[default]
    Auto,
    /// Rounded rectangle (`CreateRoundRectPath`).
    Rect,
    /// Convex `>` on the right: the local branch of a branch/remote pair (`CreatePointRightRoundRectPath`).
    PointRight,
    /// Concave `>` notch on the left: the remote half of a branch/remote pair
    /// (`CreateNotchLeftRoundRectPath`).
    NotchLeft,
    /// Convex `<` on the left: tags (`CreatePointLeftRoundRectPath`).
    PointLeft,
}

impl RefLabelShape {
    fn resolve(self, kind: RefKind) -> Self {
        match self {
            Self::Auto if kind == RefKind::Tag => Self::PointLeft,
            Self::Auto => Self::Rect,
            other => other,
        }
    }
}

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
    /// Edge shape; [`RefLabelShape::Auto`] gives tags the `<` point and the rest a rounded rectangle.
    pub shape: RefLabelShape,
}

impl Default for RefLabelOptions {
    fn default() -> Self {
        Self {
            fill: false,
            dashed: false,
            highlighted: false,
            row_selected: false,
            font_size: metrics::UI_FONT_SIZE,
            shape: RefLabelShape::Auto,
        }
    }
}

/// Geometry of a ref label, derived from the text size as in `RevisionGridRefRenderer.cs`.
///
/// Sizes are the *visual* ones, outline included: the C# strokes a 1 px pen centred on a path
/// that is one pixel narrower and shorter, egui strokes inside the rectangle, so the capsule here
/// is `text height + 4` tall and the path is traced on the capsule shrunk by half a pixel.
struct RefLabelLayout {
    galley: Arc<egui::Galley>,
    /// Capsule size (excluding the right margin), clamped to the available width. Zero when there
    /// is no room for even a minimal label.
    capsule: Vec2,
    /// Width the capsule would have without clamping.
    natural_width: f32,
    /// Whether the checked-out arrow is drawn.
    arrow: bool,
    shape: RefLabelShape,
    /// Width of the `<`/`>` point or notch (`PointWidth`: half the path height).
    point_w: f32,
    text_x: f32,
    /// Whether the text (possibly elided) is drawn at all.
    show_text: bool,
}

impl RefLabelLayout {
    /// Lay a label out. `avail_w` is the width the capsule may take (use `f32::INFINITY` for the
    /// natural size); a wider label is clamped to it with the text elided by `…`.
    fn new(
        painter: &Painter,
        text: &str,
        kind: RefKind,
        options: &RefLabelOptions,
        avail_w: f32,
    ) -> Self {
        // Bold needs `fonts::install`; without it fall back to the regular face instead of
        // panicking inside egui's font code.
        let bold = fonts::bold_family();
        let family =
            if kind == RefKind::Head && painter.ctx().fonts(|f| f.families().contains(&bold)) {
                bold
            } else {
                FontFamily::Proportional
            };
        let font = FontId::new(options.font_size, family);
        let color = palette().ref_color(kind);
        let shape = options.shape.resolve(kind);
        let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
        let text_w = if text.is_empty() {
            0.0
        } else {
            galley.size().x.ceil()
        };
        // GE measures the text with GDI (16 px at 12 px Selawik), not with egui's row height.
        let text_h = metrics::text_line_height(options.font_size);
        // Capsule height: text + 2 * 2 (the C# path is one pixel less, see the type docs).
        let height = text_h + 2.0 * metrics::REF_LABEL_PADDING_Y;
        let point_w = ((height - 1.0) / 2.0).floor();
        let arrow = kind == RefKind::Head;
        let pad = if text.is_empty() {
            1.0
        } else {
            metrics::REF_LABEL_PADDING_X
        };
        let left_shape = matches!(shape, RefLabelShape::NotchLeft | RefLabelShape::PointLeft);
        let icon_x = if left_shape {
            point_w
        } else if arrow {
            1.0
        } else {
            0.0
        };
        let (icon_area, leading) = if arrow {
            let arrow_h = (height - 2.0 * 3.0).max(0.0);
            let icon_w = (arrow_h / 2.0).floor();
            // Icon plus its padding on both sides, then 1 px leading padding (`:739-743`, `:802-811`).
            (icon_w + 2.0 * metrics::REF_LABEL_ICON_PADDING, 1.0)
        } else {
            (0.0, pad)
        };
        let text_x = icon_x + icon_area + leading
            - if shape == RefLabelShape::PointLeft {
                (point_w / 2.0).floor()
            } else {
                0.0
            };
        // Extra width of the shape: the whole notch, half a point (`:539-545`).
        let shape_extra = match shape {
            RefLabelShape::NotchLeft => point_w,
            RefLabelShape::PointLeft | RefLabelShape::PointRight => (point_w / 2.0).floor(),
            RefLabelShape::Auto | RefLabelShape::Rect => 0.0,
        };
        // `_labelWidth = text + icon area + leading + trailing padding + extra - 1`; the `- 1` is
        // the outline, which egui draws inside the capsule (see the type docs).
        let natural_width = text_w + icon_area + leading + pad + shape_extra;
        // Room right of the text inside the natural capsule (`pad` for a rectangle, less for a
        // `<` tag, more for a `>`).
        let right_space = natural_width - text_x - text_w;

        // Clamp to the available width; elide the text that does not fit (`:681-687`, `:819-827`).
        let avail = avail_w.max(0.0);
        let mut galley = galley;
        let mut show_text = !text.is_empty();
        let ellipsis_w = if natural_width > avail && !text.is_empty() {
            painter
                .layout_no_wrap("…".to_owned(), font.clone(), color)
                .size()
                .x
                .ceil()
        } else {
            0.0
        };
        let min_width = text_x + ellipsis_w + right_space;
        let capsule_w = if text.is_empty() {
            natural_width.min(avail)
        } else if avail < min_width {
            0.0
        } else {
            natural_width.min(avail)
        };
        if capsule_w > 0.0 && capsule_w < natural_width && !text.is_empty() {
            let room = capsule_w - text_x - right_space;
            let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
            job.wrap = TextWrapping {
                max_width: room,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('…'),
            };
            galley = painter.layout_job(job);
        }
        if capsule_w <= 0.0 {
            show_text = false;
        }
        Self {
            galley,
            capsule: vec2(capsule_w, if capsule_w > 0.0 { height } else { 0.0 }),
            natural_width,
            arrow,
            shape,
            point_w,
            text_x,
            show_text,
        }
    }

    /// Whether anything is drawn.
    fn visible(&self) -> bool {
        self.capsule.x > 0.0 && self.capsule.y > 0.0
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
    RefLabelLayout::new(painter, text, kind, options, f32::INFINITY).natural_width
        + metrics::REF_LABEL_MARGIN_RIGHT
}

/// Paint a ref label into a revision-grid cell and return the width used (capsule plus the 5 px
/// right margin), so the caller can place the next label at `rect.left() + used`.
///
/// The label starts at `rect.left()` and is centred vertically in `rect`. `rect.width()` is the
/// room available: a label that does not fit is clamped to it, closing its outline there, and its
/// text is elided with `…` (GE does the same, `RevisionGridRefRenderer.cs:681-687`). With no room
/// for even `…` nothing is drawn and the whole width counts as used. Colours and shapes follow
/// `RevisionGridRefRenderer.cs`:
///
/// * base colour from [`crate::theme::Palette::ref_color`] (local `#008000`, remote `#8B0009`, tag `#00008B`,
///   other/stash `#808080`);
/// * edge shape from [`RefLabelOptions::shape`] (tags point left by default);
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
    paint_ref_label_at(painter, rect, text, kind, options).used
}

/// Where a single ref label was painted, see [`paint_ref_label_at`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelPaint {
    /// Width used including the 5 px right margin (all of `rect.width()` when nothing fits).
    pub used: f32,
    /// The capsule, `None` if there was no room for it.
    pub capsule: Option<Rect>,
}

/// [`paint_ref_label`] that also tells where the capsule ended up, to hit-test it.
pub fn paint_ref_label_at(
    painter: &Painter,
    rect: Rect,
    text: &str,
    kind: RefKind,
    options: &RefLabelOptions,
) -> LabelPaint {
    let layout = RefLabelLayout::new(painter, text, kind, options, rect.width());
    if !layout.visible() || rect.height() <= 0.0 {
        return LabelPaint {
            used: rect.width().max(0.0),
            capsule: None,
        };
    }
    let used = layout.capsule.x + metrics::REF_LABEL_MARGIN_RIGHT;
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    let top = (rect.center().y - layout.capsule.y / 2.0).floor();
    let capsule = Rect::from_min_size(pos2(rect.left().round(), top), layout.capsule);
    paint_capsule(&painter, capsule, text, kind, options, layout);
    LabelPaint {
        used,
        capsule: Some(capsule),
    }
}

/// Where a nestled branch/remote pair was painted, see [`paint_nestled_ref_label`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NestledPaint {
    /// Width used by the pair including the 5 px right margin (all of `rect.width()` when
    /// nothing fits).
    pub used: f32,
    /// The local branch capsule, `None` if there was no room.
    pub local: Option<Rect>,
    /// The remote capsule, `None` if there was no room.
    pub remote: Option<Rect>,
}

/// Paint a local branch and the remote branch it tracks as one label, like GE does when both point
/// at the same commit (`MessageColumnProvider.DrawBranchWithNestledRemote`,
/// `NestledRefLabelPanel`): the local branch gets a `>` point on the right and the remote part,
/// showing only `remote_text` (the remote name, e.g. `origin`), a matching notch on the left.
/// The notch tip sits one pixel right of the point tip (`remoteX = local.Right - PointWidth + 1`).
///
/// `local_kind` is [`RefKind::LocalBranch`] or [`RefKind::Head`] (bold, with the arrow); the remote
/// part is always drawn as a [`RefKind::RemoteBranch`] without arrow. The shapes in `options` are
/// ignored. Clamping and eliding work as for [`paint_ref_label`]; the remote part is dropped when
/// the local part leaves it no room.
pub fn paint_nestled_ref_label(
    painter: &Painter,
    rect: Rect,
    local_text: &str,
    local_kind: RefKind,
    remote_text: &str,
    options: &RefLabelOptions,
) -> NestledPaint {
    let none = NestledPaint {
        used: rect.width().max(0.0),
        local: None,
        remote: None,
    };
    let local_opts = RefLabelOptions {
        shape: RefLabelShape::PointRight,
        ..options.clone()
    };
    let remote_opts = RefLabelOptions {
        shape: RefLabelShape::NotchLeft,
        ..options.clone()
    };
    let local = RefLabelLayout::new(painter, local_text, local_kind, &local_opts, rect.width());
    if !local.visible() || rect.height() <= 0.0 {
        return none;
    }
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    let top = (rect.center().y - local.capsule.y / 2.0).floor();
    let local_rect = Rect::from_min_size(pos2(rect.left().round(), top), local.capsule);
    let remote_x = local_rect.right() - local.point_w;
    let remote = RefLabelLayout::new(
        &painter,
        remote_text,
        RefKind::RemoteBranch,
        &remote_opts,
        rect.right() - remote_x,
    );
    let point_w = local.point_w;
    paint_capsule(
        &painter,
        local_rect,
        local_text,
        local_kind,
        &local_opts,
        local,
    );
    let mut used = local_rect.right() - rect.left().round() + metrics::REF_LABEL_MARGIN_RIGHT;
    let mut remote_rect = None;
    if remote.visible() {
        let r = Rect::from_min_size(pos2(remote_x, top), remote.capsule);
        used = r.right() - rect.left().round() + metrics::REF_LABEL_MARGIN_RIGHT;
        paint_capsule(
            &painter,
            r,
            remote_text,
            RefKind::RemoteBranch,
            &remote_opts,
            remote,
        );
        // The clickable part of the remote starts at the notch tip, not at its far corners.
        remote_rect = Some(Rect::from_min_max(
            pos2(r.left() + point_w, r.top()),
            r.right_bottom(),
        ));
    }
    NestledPaint {
        used,
        local: Some(local_rect),
        remote: remote_rect,
    }
}

/// Number of line segments per rounded corner.
const CORNER_SEGMENTS: usize = 4;

/// Trace the outline of a ref label shape clockwise (screen coordinates, y down) on `rect`, which
/// is the path rectangle of the C# renderer. Arcs of radius `arc` become [`CORNER_SEGMENTS`]
/// segments.
fn shape_path(rect: Rect, shape: RefLabelShape, point_w: f32, arc: f32) -> Vec<egui::Pos2> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    // `(int)rect.Height / 2` in the C#.
    let mid = t + (rect.height() / 2.0).floor();
    let mut pts = Vec::with_capacity(4 * (CORNER_SEGMENTS + 1) + 4);
    // Corner arcs, angle `from..from + 90deg` clockwise around the centre.
    fn corner(pts: &mut Vec<egui::Pos2>, arc: f32, cx: f32, cy: f32, from: f32) {
        for i in 0..=CORNER_SEGMENTS {
            let a = from + std::f32::consts::FRAC_PI_2 * i as f32 / CORNER_SEGMENTS as f32;
            pts.push(pos2(cx + arc * a.cos(), cy + arc * a.sin()));
        }
    }
    let (tl, tr, br, bl) = (PI, 1.5 * PI, 0.0, FRAC_PI_2);
    match shape {
        RefLabelShape::Auto | RefLabelShape::Rect => {
            corner(&mut pts, arc, l + arc, t + arc, tl);
            corner(&mut pts, arc, r - arc, t + arc, tr);
            corner(&mut pts, arc, r - arc, b - arc, br);
            corner(&mut pts, arc, l + arc, b - arc, bl);
        }
        RefLabelShape::PointRight => {
            corner(&mut pts, arc, l + arc, t + arc, tl);
            pts.push(pos2(r - point_w, t));
            pts.push(pos2(r, mid));
            pts.push(pos2(r - point_w, b));
            corner(&mut pts, arc, l + arc, b - arc, bl);
        }
        RefLabelShape::NotchLeft => {
            pts.push(pos2(l, t));
            corner(&mut pts, arc, r - arc, t + arc, tr);
            corner(&mut pts, arc, r - arc, b - arc, br);
            pts.push(pos2(l, b));
            pts.push(pos2(l + point_w, mid));
        }
        RefLabelShape::PointLeft => {
            pts.push(pos2(l, mid));
            pts.push(pos2(l + point_w, t));
            corner(&mut pts, arc, r - arc, t + arc, tr);
            corner(&mut pts, arc, r - arc, b - arc, br);
            pts.push(pos2(l + point_w, b));
        }
    }
    pts
}

/// Triangulate a simple polygon (convex or not) by ear clipping. Returns triangle indices.
fn triangulate(points: &[egui::Pos2]) -> Vec<u32> {
    let n = points.len();
    let mut out = Vec::with_capacity(n.saturating_sub(2) * 3);
    if n < 3 {
        return out;
    }
    let cross =
        |a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| (b - a).x * (c - a).y - (b - a).y * (c - a).x;
    let area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut idx: Vec<usize> = (0..n).collect();
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&i| {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (points[ia], points[ib], points[ic]);
            if cross(a, b, c) * sign < 0.0 {
                return false; // reflex corner
            }
            // No other vertex may lie strictly inside the candidate triangle.
            idx.iter().all(|&j| {
                if j == ia || j == ib || j == ic {
                    return true;
                }
                let p = points[j];
                let (d1, d2, d3) = (
                    cross(a, b, p) * sign,
                    cross(b, c, p) * sign,
                    cross(c, a, p) * sign,
                );
                !(d1 > 1e-4 && d2 > 1e-4 && d3 > 1e-4)
            })
        });
        // A degenerate polygon without an ear: fan the rest.
        let i = ear.unwrap_or(0);
        out.extend([
            idx[(i + m - 1) % m] as u32,
            idx[i] as u32,
            idx[(i + 1) % m] as u32,
        ]);
        idx.remove(i);
    }
    out.extend(idx.iter().map(|&i| i as u32));
    out
}

/// A filled polygon with a vertical colour gradient from `top_color` at `top` to `bottom_color` at
/// `bottom`. egui's convex-only `PathShape` fill cannot do the notched shapes.
fn filled_polygon(
    points: &[egui::Pos2],
    top: f32,
    bottom: f32,
    top_color: Color32,
    bottom_color: Color32,
) -> Shape {
    let mut mesh = Mesh::default();
    let span = (bottom - top).max(1.0);
    for &pos in points {
        let t = ((pos.y - top) / span).clamp(0.0, 1.0);
        mesh.vertices.push(Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color: lerp(top_color, bottom_color, t),
        });
    }
    mesh.indices = triangulate(points);
    Shape::mesh(mesh)
}

/// Paint one laid-out capsule at `capsule`.
fn paint_capsule(
    painter: &Painter,
    capsule: Rect,
    text: &str,
    kind: RefKind,
    options: &RefLabelOptions,
    layout: RefLabelLayout,
) {
    let p = palette();
    let base = p.ref_color(kind);
    let window = p.ref_label_bg;

    // The C# path runs along the centre of the 1 px outline.
    let path_rect = capsule.shrink(0.5);
    let points = shape_path(
        path_rect,
        layout.shape,
        layout.point_w,
        metrics::REF_LABEL_CORNER_RADIUS,
    );

    // Background.
    if options.fill {
        let top_color = lerp(base, window, 0.92);
        let bottom_color = lerp(top_color, window, 0.9);
        painter.add(filled_polygon(
            &points,
            capsule.top(),
            capsule.bottom(),
            top_color,
            bottom_color,
        ));
    } else if options.row_selected {
        painter.add(filled_polygon(
            &points,
            capsule.top(),
            capsule.bottom(),
            window,
            window,
        ));
    }

    // Outline (the C# `OutlineBrush`), closed even when the capsule was clamped.
    let outline = lerp(base, window, if options.fill { 0.83 } else { 0.5 });
    let stroke = |color: Color32| {
        let mut closed = points.clone();
        if options.dashed {
            closed.push(points[0]);
            Shape::dashed_line(&closed, Stroke::new(1.0, color), 4.0, 4.0)
        } else {
            vec![Shape::closed_line(closed, Stroke::new(1.0, color))]
        }
    };
    painter.extend(stroke(outline));
    if options.highlighted {
        painter.extend(stroke(base));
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
    if layout.show_text && !text.is_empty() {
        let text_color = p.ref_label_text(kind, options.fill);
        let pos = pos2(
            capsule.left() + layout.text_x,
            (capsule.center().y - layout.galley.size().y / 2.0).round(),
        );
        painter.galley(pos, layout.galley, text_color);
    }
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
    let layout = RefLabelLayout::new(ui.painter(), text, kind, options, f32::INFINITY);
    let size = vec2(
        layout.natural_width + metrics::REF_LABEL_MARGIN_RIGHT,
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

    /// Frame the text of a 23 px box is painted at: (box rect, galley rect).
    fn text_box_geometry(frameless: bool) -> (Rect, Rect) {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx, crate::theme::Theme::Light);
        let mut text = String::from("Hello");
        let mut boxr = Rect::NOTHING;
        let mut out = None;
        // Two frames: fonts are available from the second one on.
        for _ in 0..2 {
            let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
                let want = vec2(200.0, metrics::TEXT_BOX_HEIGHT);
                let r = if frameless {
                    let rect = Rect::from_min_size(ui.cursor().min, want);
                    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
                    child.add(text_box_frameless(&mut text).min_size(want))
                } else {
                    ui.add_sized(want, text_box(&mut text))
                };
                boxr = r.rect;
            });
            full.textures_delta.clear();
            out = Some(full);
        }
        let galley = out
            .unwrap()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                Shape::Text(t) => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .expect("a text shape");
        (boxr, galley)
    }

    #[test]
    fn text_boxes_centre_text_vertically_and_keep_the_left_padding() {
        for frameless in [false, true] {
            let (b, g) = text_box_geometry(frameless);
            let above = g.top() - b.top();
            let below = b.bottom() - g.bottom();
            assert!(
                (above - below).abs() <= 2.0,
                "frameless={frameless}: {above} above, {below} below, box {b:?}, text {g:?}"
            );
            let inset = g.left() - b.left();
            assert!(
                (3.0..=5.0).contains(&inset),
                "frameless={frameless}: left inset {inset}"
            );
        }
    }

    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn ref_label_is_findable_by_text() {
        let mut harness = Harness::new_ui(|ui| {
            crate::fonts::install(ui.ctx());
            crate::theme::apply(ui.ctx(), crate::theme::Theme::Light);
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

    fn polygon_area(points: &[egui::Pos2]) -> f32 {
        let n = points.len();
        (0..n)
            .map(|i| {
                let (a, b) = (points[i], points[(i + 1) % n]);
                a.x * b.y - b.x * a.y
            })
            .sum::<f32>()
            .abs()
            / 2.0
    }

    #[test]
    fn every_shape_triangulates_to_its_own_area() {
        let rect = Rect::from_min_size(pos2(0.5, 0.5), vec2(60.0, 19.0));
        for shape in [
            RefLabelShape::Rect,
            RefLabelShape::PointRight,
            RefLabelShape::NotchLeft,
            RefLabelShape::PointLeft,
        ] {
            let pts = shape_path(rect, shape, 9.0, 2.5);
            let tris = triangulate(&pts);
            assert_eq!(tris.len(), 3 * (pts.len() - 2), "{shape:?}");
            let covered: f32 = tris
                .chunks(3)
                .map(|t| {
                    polygon_area(&[pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]])
                })
                .sum();
            let area = polygon_area(&pts);
            assert!(
                (covered - area).abs() < 0.01,
                "{shape:?}: {covered} vs {area}"
            );
        }
        // A notch takes a triangle out of the rectangle, a point adds none.
        let rect_area = polygon_area(&shape_path(rect, RefLabelShape::Rect, 9.0, 2.5));
        let notch = polygon_area(&shape_path(rect, RefLabelShape::NotchLeft, 9.0, 2.5));
        let point = polygon_area(&shape_path(rect, RefLabelShape::PointRight, 9.0, 2.5));
        assert!(notch < rect_area - 80.0 && point < rect_area - 80.0);
    }

    /// Run `f` with a painter inside a harness frame (fonts and theme installed).
    fn with_painter(f: impl FnOnce(&Painter) + 'static) {
        let mut f = Some(f);
        let mut harness = Harness::new_ui(move |ui| {
            crate::fonts::install(ui.ctx());
            crate::theme::apply(ui.ctx(), crate::theme::Theme::Light);
            if let Some(f) = f.take() {
                f(ui.painter());
            }
        });
        harness.run();
    }

    #[test]
    fn capsule_is_20_tall_and_clamps_to_the_available_width() {
        with_painter(|painter| {
            let opts = RefLabelOptions::default();
            let name = "origin/develop-with-a-rather-long-branch-name";
            let natural = ref_label_width(painter, name, RefKind::RemoteBranch, &opts);
            assert!(natural > 150.0);

            let wide = Rect::from_min_size(pos2(10.0, 0.0), vec2(natural + 20.0, 25.0));
            let full = paint_ref_label_at(painter, wide, name, RefKind::RemoteBranch, &opts);
            let capsule = full.capsule.unwrap();
            assert_eq!(capsule.height(), 20.0, "16 px text + 2 * 2 padding");
            assert_eq!(full.used, natural);

            // Clamped: the capsule ends exactly at the cell's right edge, never beyond.
            let narrow = Rect::from_min_size(pos2(10.0, 0.0), vec2(60.0, 25.0));
            let cut = paint_ref_label_at(painter, narrow, name, RefKind::RemoteBranch, &opts);
            let capsule = cut.capsule.unwrap();
            assert_eq!(capsule.right(), narrow.right());
            assert_eq!(cut.used, 60.0 + metrics::REF_LABEL_MARGIN_RIGHT);

            // No room for even an ellipsis: nothing is drawn, everything counts as used.
            let tiny = Rect::from_min_size(pos2(10.0, 0.0), vec2(8.0, 25.0));
            let none = paint_ref_label_at(painter, tiny, name, RefKind::RemoteBranch, &opts);
            assert_eq!(none.capsule, None);
            assert_eq!(none.used, 8.0);
        });
    }

    #[test]
    fn clamped_text_is_elided_with_an_ellipsis() {
        with_painter(|painter| {
            let opts = RefLabelOptions::default();
            let layout = RefLabelLayout::new(
                painter,
                "origin/develop",
                RefKind::RemoteBranch,
                &opts,
                50.0,
            );
            assert_eq!(layout.capsule.x, 50.0);
            let shown = layout.galley.rows[0].text();
            assert!(shown.ends_with('…'), "{shown:?}");
            assert!(
                layout.galley.size().x
                    <= 50.0 - layout.text_x - metrics::REF_LABEL_PADDING_X + 0.01
            );
        });
    }

    #[test]
    fn tags_point_left_and_shapes_widen_the_capsule() {
        with_painter(|painter| {
            let width = |kind, shape| {
                let opts = RefLabelOptions {
                    shape,
                    ..Default::default()
                };
                RefLabelLayout::new(painter, "v1.0", kind, &opts, f32::INFINITY).natural_width
            };
            let rect = width(RefKind::LocalBranch, RefLabelShape::Rect);
            let auto_tag = width(RefKind::Tag, RefLabelShape::Auto);
            let left = width(RefKind::Tag, RefLabelShape::PointLeft);
            assert_eq!(auto_tag, left, "tags default to the point");
            assert_eq!(left, rect + 4.0, "half of the 9 px point");
            assert_eq!(
                width(RefKind::LocalBranch, RefLabelShape::PointRight),
                rect + 4.0
            );
            assert_eq!(
                width(RefKind::RemoteBranch, RefLabelShape::NotchLeft),
                rect + 9.0
            );
        });
    }

    #[test]
    fn nestled_remote_notch_meets_the_local_point() {
        with_painter(|painter| {
            let opts = RefLabelOptions::default();
            let cell = Rect::from_min_size(pos2(4.0, 0.0), vec2(400.0, 25.0));
            let pair =
                paint_nestled_ref_label(painter, cell, "develop", RefKind::Head, "origin", &opts);
            let local = pair.local.unwrap();
            let remote = pair.remote.unwrap();
            // The clickable remote starts where the local capsule ends (its notch tip).
            assert_eq!(remote.left(), local.right());
            assert_eq!(local.height(), 20.0);
            assert_eq!(
                pair.used,
                remote.right() - cell.left() + metrics::REF_LABEL_MARGIN_RIGHT
            );
            // Nestled is narrower than two separate labels.
            let apart = ref_label_width(painter, "develop", RefKind::Head, &opts)
                + ref_label_width(painter, "origin/develop", RefKind::RemoteBranch, &opts);
            assert!(pair.used < apart);

            // Squeezed so that the local part uses all the room: the remote part is dropped.
            let squeezed = Rect::from_min_size(pos2(4.0, 0.0), vec2(40.0, 25.0));
            let pair = paint_nestled_ref_label(
                painter,
                squeezed,
                "develop",
                RefKind::Head,
                "origin",
                &opts,
            );
            assert!(pair.local.is_some());
            assert_eq!(pair.remote, None);
        });
    }

    #[test]
    fn scroll_area_colours_only_the_bars() {
        let mut seen = None;
        let mut harness = Harness::new_ui(|ui| {
            crate::theme::apply(ui.ctx(), crate::theme::Theme::Light);
            let before = ui.style().visuals.clone();
            let mut inside = None;
            scroll_area(ui, ScrollArea::vertical().id_salt("t"), |ui| {
                inside = Some(ui.style().visuals.clone());
                ui.label("content");
            });
            seen = Some((before, inside, ui.style().visuals.clone()));
        });
        harness.run();
        harness.get_by_label("content");
        drop(harness);
        let (before, inside, after) = seen.unwrap();
        let inside = inside.unwrap();
        assert_eq!(inside.extreme_bg_color, before.extreme_bg_color);
        assert_eq!(
            inside.widgets.inactive.bg_fill,
            before.widgets.inactive.bg_fill
        );
        assert_eq!(
            after.widgets.inactive.bg_fill,
            before.widgets.inactive.bg_fill
        );
        assert_eq!(after.extreme_bg_color, before.extreme_bg_color);
        let mut style = Style::default();
        scroll_area_style(&mut style);
        assert_eq!(style.visuals.extreme_bg_color, palette().scrollbar_track);
        assert_eq!(
            style.visuals.widgets.inactive.bg_fill,
            palette().scrollbar_thumb
        );
    }

    #[test]
    fn splitter_panel_runs_and_restores_style() {
        let mut seen = None;
        let mut harness = Harness::new_ui(|ui| {
            crate::theme::apply(ui.ctx(), crate::theme::Theme::Light);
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
