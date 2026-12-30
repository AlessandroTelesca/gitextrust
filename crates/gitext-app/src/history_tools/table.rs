//! A virtualised list with columns, for the reflog, the patches of `git am`, the files of a patch
//! file and the commits of the two pickers (GE's read-only `DataGridView`s).

use std::borrow::Cow;

use egui::{
    Align2, EventFilter, FontFamily, FontId, Key, Modifiers, Rect, Role, Sense, Stroke, Ui,
    WidgetInfo, pos2, vec2,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons};

use crate::browse::ListScroll;
use crate::ui_chrome::context_menu;

pub(crate) const ROW_HEIGHT: f32 = 18.0;
const HEADER_HEIGHT: f32 = 22.0;
const CELL_MARGIN: f32 = 6.0;

/// One column; the one of width 0 takes what is left.
pub(crate) struct Column {
    pub(crate) title: &'static str,
    pub(crate) width: f32,
    pub(crate) mono: bool,
}

pub(crate) const fn column(title: &'static str, width: f32) -> Column {
    Column {
        title,
        width,
        mono: false,
    }
}

pub(crate) const fn mono(title: &'static str, width: f32) -> Column {
    Column {
        title,
        width,
        mono: true,
    }
}

/// What a row shows.
pub(crate) struct Row<'a> {
    pub(crate) cells: Vec<Cow<'a, str>>,
    /// Its name in the accessibility tree.
    pub(crate) label: String,
    pub(crate) selected: bool,
    pub(crate) icon: Option<Icon>,
}

/// What the user did in a frame.
#[derive(Default)]
pub(crate) struct Response {
    /// A row and the modifiers held.
    pub(crate) clicked: Option<(usize, Modifiers)>,
    pub(crate) double_clicked: Option<usize>,
    pub(crate) secondary_clicked: Option<usize>,
    /// The header of a column was clicked.
    pub(crate) header: Option<usize>,
    /// The keyboard moved from the cursor row to this one.
    pub(crate) moved: Option<usize>,
}

/// The menu of a row.
pub(crate) type Menu<'m> = &'m mut dyn FnMut(&mut Ui, usize);

/// Draw the list into the `height` that is given. `cursor` is the row the arrow keys start at.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show<'a>(
    ui: &mut Ui,
    id: &'static str,
    columns: &[Column],
    rows: usize,
    height: f32,
    cursor: Option<usize>,
    scroll: &mut ListScroll,
    row: impl Fn(usize) -> Row<'a>,
    mut menu: Option<Menu<'_>>,
) -> Response {
    let mut out = Response::default();
    let p = palette();
    let width = ui.available_width();
    let font = FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional);
    // A column of fixed width has room for its title, however long the translation of it is.
    let fixed_widths: Vec<f32> = columns
        .iter()
        .map(|c| {
            if c.width <= 0.0 {
                return 0.0;
            }
            let title = c.title.to_owned();
            let title = ui.painter().layout_no_wrap(title, font.clone(), p.text);
            c.width.max(title.size().x + 2.0 * CELL_MARGIN)
        })
        .collect();
    // The scroll bar lies beside the columns, not over the last one.
    let bar = ui.spacing().scroll.allocated_width();
    let fixed: f32 = fixed_widths.iter().sum();
    let fill = (width - fixed - bar - 2.0).max(60.0);
    let widths: Vec<f32> = fixed_widths
        .iter()
        .map(|&w| if w > 0.0 { w } else { fill })
        .collect();
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect_filled(area, 0.0, p.panel_bg);
    ui.painter().rect_stroke(
        area,
        0.0,
        Stroke::new(1.0, p.control_border),
        egui::StrokeKind::Inside,
    );
    let inner = area.shrink(1.0);
    let mono_font = FontId::new(metrics::MONO_FONT_SIZE, FontFamily::Monospace);

    let header = Rect::from_min_size(inner.min, vec2(inner.width(), HEADER_HEIGHT));
    let mut x = header.left();
    for (i, column) in columns.iter().enumerate() {
        let cell = Rect::from_min_max(
            pos2(x, header.top()),
            pos2((x + widths[i]).min(header.right()), header.bottom()),
        );
        x += widths[i];
        let response = ui.interact(cell, ui.scope_id().with((id, "header", i)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, column.title));
        if response.clicked() {
            out.header = Some(i);
        }
        if response.hovered() {
            ui.painter().rect_filled(cell, 0.0, p.button_hover_bg);
        }
        ui.painter_at(cell).text(
            pos2(cell.left() + CELL_MARGIN, cell.center().y),
            Align2::LEFT_CENTER,
            column.title,
            font.clone(),
            p.text,
        );
        ui.painter().vline(
            cell.right() - 0.5,
            cell.y_range(),
            Stroke::new(1.0, p.border),
        );
    }
    ui.painter().hline(
        header.x_range(),
        header.bottom() - 0.5,
        Stroke::new(1.0, p.border),
    );

    // The list owns the arrow keys while it has the keyboard.
    let focus_id = ui.scope_id().with((id, "focus"));
    let body = Rect::from_min_max(pos2(inner.left(), header.bottom()), inner.max);
    ui.interact(body, focus_id, Sense::focusable_noninteractive());
    if ui.memory(|m| m.has_focus(focus_id)) && rows > 0 {
        ui.memory_mut(|m| {
            let filter = EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                tab: false,
                escape: false,
            };
            m.set_focus_lock_filter(focus_id, filter);
        });
        let page = scroll.page(ROW_HEIGHT);
        let last = rows - 1;
        let at = cursor.unwrap_or(0).min(last);
        out.moved = ui.input_mut(|i| {
            let mut to = None;
            for (key, target) in [
                (Key::ArrowUp, at.saturating_sub(1)),
                (Key::ArrowDown, (at + 1).min(last)),
                (Key::PageUp, at.saturating_sub(page)),
                (Key::PageDown, (at + page).min(last)),
                (Key::Home, 0),
                (Key::End, last),
            ] {
                if i.consume_key(Modifiers::NONE, key) {
                    to = Some(target);
                }
            }
            to
        });
        if let Some(to) = out.moved {
            scroll.reveal = Some(to);
        }
    }

    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
    child.set_clip_rect(body.intersect(ui.clip_rect()));
    scroll.show(&mut child, id, ROW_HEIGHT, rows, |ui, range| {
        for at in range {
            let shown = row(at);
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let (bg, color) = if shown.selected {
                (p.grid_row_selected, p.grid_row_selected_text)
            } else if at % 2 == 0 {
                (p.grid_row_alt, p.text)
            } else {
                (p.panel_bg, p.text)
            };
            ui.painter().rect_filled(rect, 0.0, bg);
            let mut x = rect.left();
            for (i, text) in shown.cells.iter().enumerate() {
                let Some(column) = columns.get(i) else { break };
                let cell = Rect::from_min_max(
                    pos2(x, rect.top()),
                    pos2((x + widths[i]).min(rect.right()), rect.bottom()),
                );
                x += widths[i];
                let mut left = cell.left() + CELL_MARGIN;
                if i == 0
                    && let Some(icon) = shown.icon
                {
                    let place = Rect::from_min_size(
                        pos2(cell.left() + 2.0, rect.center().y - 8.0),
                        vec2(16.0, 16.0),
                    );
                    icons::image(ui.ctx(), icon).paint_at(ui, place);
                    left = place.right() + 3.0;
                }
                let font = if column.mono { &mono_font } else { &font };
                ui.painter_at(cell).text(
                    pos2(left, rect.center().y),
                    Align2::LEFT_CENTER,
                    text.as_ref(),
                    font.clone(),
                    color,
                );
            }
            let selected = shown.selected;
            response
                .widget_info(|| WidgetInfo::selected(Role::ListItem, true, selected, &shown.label));
            if response.clicked() {
                out.clicked = Some((at, ui.input(|i| i.modifiers)));
                ui.memory_mut(|m| m.request_focus(focus_id));
            }
            if response.double_clicked() {
                out.double_clicked = Some(at);
            }
            if response.secondary_clicked() {
                out.secondary_clicked = Some(at);
                ui.memory_mut(|m| m.request_focus(focus_id));
            }
            if let Some(menu) = menu.as_deref_mut() {
                context_menu(&response, |ui| menu(ui, at));
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use egui::{Pos2, RawInput, Shape};

    use super::*;

    #[test]
    fn columns_have_room_for_their_titles_and_stay_clear_of_the_scroll_bar() {
        const LONG: &str = "Will be fetched to this branch of yours";
        let columns = [
            column("Name", 0.0),
            column(LONG, 60.0),
            mono("Commit", 74.0),
        ];
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let mut bar_at = 0.0;
        let mut out = None;
        for _ in 0..3 {
            let mut scroll = ListScroll::default();
            out = Some(ctx.run_ui(input.clone(), |ui| {
                bar_at = ui.max_rect().right() - ui.spacing().scroll.allocated_width();
                let row = |_| Row {
                    cells: vec!["name".into(), "branch".into(), "0123abc4".into()],
                    label: "row".to_owned(),
                    selected: false,
                    icon: None,
                };
                show(ui, "t", &columns, 40, 180.0, None, &mut scroll, row, None);
            }));
            if let Some(out) = &mut out {
                out.textures_delta.clear();
            }
        }
        let mut seen = 0;
        for clipped in out.unwrap().shapes {
            let Shape::Text(text) = &clipped.shape else {
                continue;
            };
            let rect = text.galley.rect.translate(text.pos.to_vec2());
            let what = text.galley.job.text.as_str();
            if what == LONG || what == "0123abc4" {
                seen += 1;
                assert!(
                    rect.right() <= clipped.clip_rect.right(),
                    "{what}: {rect:?}"
                );
                assert!(rect.right() <= bar_at, "{what}: {rect:?} {bar_at}");
            }
        }
        assert!(seen > 2, "{seen}");
    }
}
