//! Painting of revision graph rows with egui, and the graph column width.
//!
//! The lane layout comes from `gitext-graph`; this module only strokes its [`PaintRow`]s.
//! Constants follow `GraphRenderer.cs` (`LaneWidth` 16, `LaneLineWidth` 2, `NodeDimension` 10) and
//! `RevisionGraphColumnProvider.cs` (`ColumnLeftMargin` 6, width = margin + lanes * LaneWidth).

use egui::epaint::CubicBezierShape;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use gitext_graph::{CellMetrics, LaneColor, MAX_LANES, PaintRow, PathCmd, PointF};
use gitext_ui::theme::{self, palette};

/// Left margin of every grid cell (`ColumnProvider.ColumnLeftMargin`).
pub const COLUMN_LEFT_MARGIN: f32 = 6.0;

/// The cell metrics for a grid row of `row_height` points.
pub fn cell_metrics(row_height: f32) -> CellMetrics {
    CellMetrics::with_row_height(row_height.round() as i32)
}

/// Egui colour for a lane colour of the graph crate.
pub fn lane_color(color: LaneColor) -> Color32 {
    match color {
        LaneColor::Slot(i) => theme::lane_color(i as usize),
        LaneColor::NonRelative => palette().graph_non_relative,
    }
}

/// Width of the graph column for rows that use at most `max_lane_count` lanes
/// (`CalculateGraphColumnWidth`: margin + max(lanes, 1 lane) * lane width, lanes capped at 40).
pub fn graph_column_width(max_lane_count: i32, lane_width: i32) -> f32 {
    let lanes = (max_lane_count.max(0) as usize).min(MAX_LANES) as i32;
    COLUMN_LEFT_MARGIN + (lanes * lane_width).max(lane_width) as f32
}

fn pt(origin: Pos2, p: PointF) -> Pos2 {
    pos2(origin.x + p.x, origin.y + p.y)
}

/// Stroke one row of the graph. `cell` is the graph column rect of the row; the graph starts
/// [`COLUMN_LEFT_MARGIN`] inside it. Everything is clipped to `cell`.
pub fn paint_graph_row(
    painter: &Painter,
    cell: Rect,
    row: &PaintRow,
    metrics: CellMetrics,
    head_outline: Color32,
) {
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(cell));
    let origin = pos2(cell.left() + COLUMN_LEFT_MARGIN, cell.top());
    let width = metrics.lane_line_width as f32;
    for segment in &row.segments {
        if segment.path.is_empty() {
            continue;
        }
        let stroke = Stroke::new(width, lane_color(segment.color));
        for cmd in &segment.path {
            match *cmd {
                PathCmd::Line { from, to, .. } => {
                    painter.line_segment([pt(origin, from), pt(origin, to)], stroke);
                }
                PathCmd::Cubic { from, c0, c1, to } => {
                    painter.add(Shape::CubicBezier(CubicBezierShape::from_points_stroke(
                        [
                            pt(origin, from),
                            pt(origin, c0),
                            pt(origin, c1),
                            pt(origin, to),
                        ],
                        false,
                        Color32::TRANSPARENT,
                        stroke,
                    )));
                }
            }
        }
    }
    if let Some(node) = &row.node {
        let dim = metrics.node_dimension() as f32;
        let center = pos2(origin.x + node.center_x as f32, cell.center().y);
        let fill = lane_color(node.color);
        if node.is_square {
            let rect = Rect::from_center_size(center, vec2(dim, dim));
            painter.rect_filled(rect, 0.0, fill);
            if node.has_outline {
                painter.rect_stroke(
                    rect.expand(1.0),
                    0.0,
                    Stroke::new(2.0, head_outline),
                    StrokeKind::Middle,
                );
            }
        } else {
            painter.circle_filled(center, dim / 2.0, fill);
            if node.has_outline {
                painter.circle_stroke(center, dim / 2.0 + 1.0, Stroke::new(2.0, head_outline));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_slots_map_to_the_theme_palette_and_wrap() {
        for i in 0..14u32 {
            assert_eq!(
                lane_color(LaneColor::Slot(i)),
                theme::LANE_COLORS[i as usize % theme::LANE_COLORS.len()]
            );
        }
        assert_eq!(
            lane_color(LaneColor::NonRelative),
            palette().graph_non_relative
        );
    }

    #[test]
    fn a_row_with_a_node_and_lines_produces_shapes() {
        use gitext_graph::{GraphConfig, PaintOptions, RevisionGraph, RevisionGraphDrawStyle};
        let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
        graph.set_head_id(Some(3));
        graph.add(3, &[2], true);
        graph.add(2, &[1], false);
        graph.add(1, &[], false);
        graph.loading_completed();
        graph.cache_to(2, 2);
        let metrics = cell_metrics(23.0);
        let opts = PaintOptions {
            metrics,
            draw_style: RevisionGraphDrawStyle::DrawNonRelativesGray,
            hover_highlighted: None,
        };
        let middle = graph.paint_row(1, &opts).expect("row 1");
        let top = graph.paint_row(0, &opts).expect("row 0");
        assert!(middle.node.is_some() && !middle.segments.is_empty());
        assert!(top.node.is_some_and(|n| n.is_square && n.has_outline));

        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 23.0));
        let count = |row: &PaintRow| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                paint_graph_row(ui.painter(), rect, row, metrics, Color32::BLACK);
            });
            out.textures_delta.clear();
            out.shapes.len()
        };
        // A line through the row, the node and (for the head) its outline.
        assert!(count(&middle) >= 2, "lines and a node");
        assert!(count(&top) >= 2);
    }

    #[test]
    fn graph_column_width_follows_lane_count() {
        // One lane minimum, 40 lanes maximum, 6 px left margin.
        assert_eq!(graph_column_width(0, 16), 6.0 + 16.0);
        assert_eq!(graph_column_width(1, 16), 6.0 + 16.0);
        assert_eq!(graph_column_width(5, 16), 6.0 + 80.0);
        assert_eq!(graph_column_width(500, 16), 6.0 + 640.0);
    }
}
