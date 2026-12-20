//! Per-row paint data: what C# `GraphRenderer.DrawItem` computes before it touches a `Graphics`.
//!
//! [`RevisionGraph::paint_row`] returns, for one row, the node and every segment in draw order
//! with its lanes, its colour decision and the stroke geometry. The painter only has to stroke
//! [`PaintSegment::path`] and draw the node.

use std::collections::HashSet;
use std::hash::Hash;

use crate::config::{MAX_LANES, RevisionGraphDrawStyle};
use crate::geometry::{CellMetrics, PathBuilder, PathCmd};
use crate::graph::RevisionGraph;
use crate::model::{LaneInfoIdx, SegIdx};
use crate::row::LaneSharing;

/// "No lane" marker used in [`SegmentLanesInfo`] (C# `_noLane`).
pub const NO_LANE: i32 = -10;

/// The lanes a segment uses around one row (C# `SegmentLanesInfo`).
///
/// A segment is drawn from the middle of the previous row (`start_lane`) via the center of this
/// row (`center_lane`) to the middle of the next row (`end_lane`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentLanesInfo {
    /// Lane in the previous row, [`NO_LANE`] if the segment starts in this row.
    pub start_lane: i32,
    /// Lane in this row.
    pub center_lane: i32,
    /// Lane in the next row, [`NO_LANE`] if the segment ends in this row (or must not be drawn
    /// further because it shares the lane with a primary segment).
    pub end_lane: i32,
    /// Like `end_lane` but before suppressing the end of a secondary shared segment.
    pub primary_end_lane: i32,
    /// The segment starts or ends at this row's revision.
    pub is_the_revision_lane: bool,
    /// Draw from the previous row to the center.
    pub draw_from_start: bool,
    /// Draw from the center to the next row.
    pub draw_to_end: bool,
}

/// How to join a segment to its neighbours when diagonals are rendered (C#
/// `DiagonalSegmentInfo`). Only needed by painters that do not use [`PaintSegment::path`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagonalSegmentInfo {
    /// Draw from the previous row.
    pub draw_from_start: bool,
    /// Draw to the next row.
    pub draw_to_end: bool,
    /// Go from the start to the center perpendicularly.
    pub draw_center_to_start_perpendicularly: bool,
    /// Draw a point at the center.
    pub draw_center: bool,
    /// The center point joins perpendicularly (bow of diagonals).
    pub draw_center_perpendicularly: bool,
    /// Go from the center to the end perpendicularly.
    pub draw_center_to_end_perpendicularly: bool,
    /// The segment starts or ends at this row's revision.
    pub is_the_revision_lane: bool,
    /// Horizontal shift of the center in pixels.
    pub horizontal_offset: i32,
}

/// The colour choice for a segment or node (C# `GetBrushForLaneInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneColor {
    /// Palette slot (`0..GraphConfig::lane_color_count`).
    Slot(u32),
    /// The "non relative" grey.
    NonRelative,
}

/// How to paint a row.
#[derive(Clone, Copy, Debug)]
pub struct PaintOptions<'a, Id> {
    /// Pixel sizes; the row height is the height of one grid row.
    pub metrics: CellMetrics,
    /// Lane colouring mode.
    pub draw_style: RevisionGraphDrawStyle,
    /// Revisions to highlight while hovering a ref label (see [`crate::HoverHighlight`]);
    /// everything else is drawn grey.
    pub hover_highlighted: Option<&'a HashSet<Id>>,
}

/// One segment to stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintSegment {
    /// The lanes around this row.
    pub lanes: SegmentLanesInfo,
    /// Diagonal join info for this row (only if diagonals are rendered).
    pub current: Option<DiagonalSegmentInfo>,
    /// Colour to stroke with.
    pub color: LaneColor,
    /// Strokes in row-local pixel coordinates; may extend half a row above and below the row
    /// (clip to the row). Empty for segments that are not drawn.
    pub path: Vec<PathCmd>,
}

/// The node (commit marker) of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintNode {
    /// Lane of the node.
    pub lane: i32,
    /// Center x in pixels.
    pub center_x: i32,
    /// Draw a square (the revision has refs) instead of a circle.
    pub is_square: bool,
    /// Draw an outline (the revision is the checked out one).
    pub has_outline: bool,
    /// Fill colour.
    pub color: LaneColor,
}

/// Everything needed to paint one row.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintRow {
    /// The row index.
    pub row: usize,
    /// Lane count of this row (C# `GetLaneCount`).
    pub lane_count: i32,
    /// Segments in draw order (back to front).
    pub segments: Vec<PaintSegment>,
    /// The node, `None` if its lane is beyond [`MAX_LANES`].
    pub node: Option<PaintNode>,
}

impl<Id: Copy + Eq + Hash> RevisionGraph<Id> {
    /// Computes the paint data of `row` (C# `GraphRenderer.DrawItem` minus the drawing).
    ///
    /// Call [`cache_to`](Self::cache_to) for the visible rows first. Returns `None` if the row (or
    /// the graph) is not available yet.
    pub fn paint_row(&mut self, row: usize, options: &PaintOptions<'_, Id>) -> Option<PaintRow> {
        if !self.row_available(row) {
            return None;
        }
        let prev2 = self.avail(row as i64 - 2);
        let prev = self.avail(row as i64 - 1);
        let next = self.avail(row as i64 + 1);
        let next2 = self.avail(row as i64 + 2);

        let cfg = self.core.config;
        let merge = cfg.merge_graph_lanes_having_common_parent;
        let metrics = options.metrics;
        let style = options.draw_style;
        let skip_secondary = !matches!(
            style,
            RevisionGraphDrawStyle::DrawNonRelativesGray
                | RevisionGraphDrawStyle::HighlightSelected
        );

        self.core.ensure_built(row);
        let row_revision = self.core.rows[row].revision;

        // Draw order: reversed segments, relative last, hover highlighted last (stable).
        let mut order: Vec<SegIdx> = self.core.rows[row].segments.iter().rev().copied().collect();
        let hover = options.hover_highlighted;
        let key = |g: &Self, s: SegIdx| -> (bool, bool) {
            let seg = g.core.seg(s);
            let is_relative = g.core.rev(seg.child).is_relative;
            let hovered = hover.is_some_and(|h| {
                h.contains(&g.ids[seg.child.index()]) || h.contains(&g.ids[seg.parent.index()])
            });
            (is_relative, hovered)
        };
        order.sort_by_key(|&s| key(self, s));

        let center_y = metrics.row_height / 2;
        let mut node_lane_info: Option<LaneInfoIdx> = None;
        let mut segments = Vec::with_capacity(order.len());

        for &seg in &order {
            let mut set_lane_info = None;
            let lanes = self.lanes_info(
                seg,
                prev,
                row,
                next,
                skip_secondary,
                merge,
                Some(&mut set_lane_info),
            );
            if let Some(li) = set_lane_info {
                node_lane_info = li;
            }
            if !lanes.draw_from_start && !lanes.draw_to_end {
                continue;
            }

            let child_id = self.ids[self.core.seg(seg).child.index()];
            let is_hover = hover.map(|h| h.contains(&child_id));
            let color = self.lane_color(
                self.core.seg(seg).lane_info,
                self.core.rev(self.core.seg(seg).child).is_relative,
                style,
                is_hover,
            );

            let start_x = metrics.lane_center_x(lanes.start_lane);
            let center_x = metrics.lane_center_x(lanes.center_lane);
            let end_x = metrics.lane_center_x(lanes.end_lane);
            let start_y = center_y - metrics.row_height;
            let end_y = center_y + metrics.row_height;

            let mut builder = PathBuilder::new(metrics, cfg.render_graph_with_diagonals);
            let mut current_info = None;
            if cfg.render_graph_with_diagonals {
                let current = diagonal_info(&lanes, merge, metrics);
                current_info = Some(current);
                let half_perp = metrics.row_height / 6;

                if let (true, Some(prev_row)) = (current.draw_from_start, prev) {
                    let prev_lanes = self.lanes_info(
                        seg,
                        prev2,
                        prev_row,
                        Some(row),
                        skip_secondary,
                        merge,
                        None,
                    );
                    let p = diagonal_info(&prev_lanes, merge, metrics);
                    let x = start_x + p.horizontal_offset;
                    if p.draw_center_to_end_perpendicularly {
                        builder.draw_to(x, start_y + half_perp, true);
                    } else if p.draw_center {
                        builder.draw_to(x, start_y, p.draw_center_perpendicularly);
                    } else {
                        builder.draw_to(x, start_y - half_perp, true);
                    }
                }

                let cx = center_x + current.horizontal_offset;
                if current.draw_center_to_start_perpendicularly {
                    builder.draw_to(cx, center_y - half_perp, true);
                }
                if current.draw_center {
                    builder.draw_to(cx, center_y, current.draw_center_perpendicularly);
                }
                if current.draw_center_to_end_perpendicularly {
                    builder.draw_to(cx, center_y + half_perp, true);
                }

                if let (true, Some(next_row)) = (current.draw_to_end, next) {
                    let next_lanes = self.lanes_info(
                        seg,
                        Some(row),
                        next_row,
                        next2,
                        skip_secondary,
                        merge,
                        None,
                    );
                    let n = diagonal_info(&next_lanes, merge, metrics);
                    let x = end_x + n.horizontal_offset;
                    if n.draw_center_to_start_perpendicularly {
                        builder.draw_to(x, end_y - half_perp, true);
                    } else if n.draw_center {
                        builder.draw_to(x, end_y, n.draw_center_perpendicularly);
                    } else {
                        builder.draw_to(x, end_y + half_perp, true);
                    }
                }
            } else {
                if lanes.draw_from_start {
                    builder.draw_to(start_x, start_y, true);
                }
                builder.draw_to(center_x, center_y, true);
                if lanes.draw_to_end {
                    builder.draw_to(end_x, end_y, true);
                }
            }

            segments.push(PaintSegment {
                lanes,
                current: current_info,
                color,
                path: builder.out,
            });
        }

        let revision_lane = self.core.rows[row].current_revision_lane();
        let node = if (revision_lane as usize) < MAX_LANES {
            let is_hover = hover.map(|h| h.contains(&self.ids[row_revision.index()]));
            let color = self.lane_color(
                node_lane_info,
                self.core.rev(row_revision).is_relative,
                style,
                is_hover,
            );
            Some(PaintNode {
                lane: revision_lane,
                center_x: metrics.lane_center_x(revision_lane),
                is_square: self.core.rev(row_revision).has_refs,
                has_outline: self.head_id() == Some(&self.ids[row_revision.index()]),
                color,
            })
        } else {
            None
        };

        Some(PaintRow {
            row,
            lane_count: self.core.rows[row].lane_count(),
            segments,
            node,
        })
    }

    fn avail(&mut self, row: i64) -> Option<usize> {
        if row < 0 {
            return None;
        }
        let row = row as usize;
        self.row_available(row).then_some(row)
    }

    /// C# `GetBrushForLaneInfo`.
    fn lane_color(
        &self,
        lane_info: Option<LaneInfoIdx>,
        is_relative: bool,
        style: RevisionGraphDrawStyle,
        is_hover_highlighted: Option<bool>,
    ) -> LaneColor {
        // Coloured when lane info is present, hover is active or inactive-but-relative.
        // Hover highlighting takes full priority: highlighted in lane colour, others grey.
        if let Some(li) = lane_info
            && is_hover_highlighted != Some(false)
            && (is_hover_highlighted == Some(true)
                || is_relative
                || !matches!(
                    style,
                    RevisionGraphDrawStyle::DrawNonRelativesGray
                        | RevisionGraphDrawStyle::HighlightSelected
                ))
        {
            return LaneColor::Slot(self.core.lane_infos[li.0 as usize].color);
        }
        LaneColor::NonRelative
    }

    fn lane_for_row(&mut self, row: Option<usize>, seg: SegIdx) -> i32 {
        if let Some(row) = row {
            let lane = self.core.lane_for_segment(row, seg).index;
            if lane >= 0 {
                return lane;
            }
        }
        NO_LANE
    }

    /// C# `GraphRenderer.GetLanesInfo`. `set_lane_info` receives the lane info of segments that
    /// start or end at the row's revision.
    #[allow(clippy::too_many_arguments)]
    fn lanes_info(
        &mut self,
        seg: SegIdx,
        previous: Option<usize>,
        current: usize,
        next: Option<usize>,
        skip_secondary_shared: bool,
        merge: bool,
        set_lane_info: Option<&mut Option<Option<LaneInfoIdx>>>,
    ) -> SegmentLanesInfo {
        let current_lane = self.core.lane_for_segment(current, seg);
        let none = SegmentLanesInfo {
            start_lane: NO_LANE,
            center_lane: NO_LANE,
            end_lane: NO_LANE,
            primary_end_lane: NO_LANE,
            is_the_revision_lane: false,
            draw_from_start: false,
            draw_to_end: false,
        };

        // Avoid drawing the same curve twice (caused aliasing artifacts).
        if skip_secondary_shared_entire(skip_secondary_shared, current_lane.sharing) {
            return none;
        }

        let center = current_lane.index;
        let mut start = NO_LANE;
        let mut end = NO_LANE;
        let mut is_revision_lane = true;
        let revision = self.core.rows[current].revision;
        let (seg_parent, seg_child, seg_lane_info) = {
            let s = self.core.seg(seg);
            (s.parent, s.child, s.lane_info)
        };
        if seg_parent == revision {
            // This lane ends here.
            start = self.lane_for_row(previous, seg);
            if let Some(out) = set_lane_info {
                *out = Some(seg_lane_info);
            }
        } else if seg_child == revision {
            // This lane starts here.
            end = self.lane_for_row(next, seg);
            if let Some(out) = set_lane_info {
                *out = Some(seg_lane_info);
            }
        } else {
            // This lane crosses.
            start = self.lane_for_row(previous, seg);
            end = self.lane_for_row(next, seg);
            is_revision_lane = false;
        }

        let primary_end = end;
        // C# throws for inconsistent DifferentStart / DifferentEnd lanes; not reproduced.
        if current_lane.sharing == LaneSharing::DifferentStart && merge && skip_secondary_shared {
            end = NO_LANE;
        }

        let max = MAX_LANES as i32;
        SegmentLanesInfo {
            start_lane: start,
            center_lane: center,
            end_lane: end,
            primary_end_lane: primary_end,
            is_the_revision_lane: is_revision_lane,
            draw_from_start: start >= 0 && center >= 0 && (start <= max || center <= max),
            draw_to_end: end >= 0 && center >= 0 && (end <= max || center <= max),
        }
    }
}

fn skip_secondary_shared_entire(skip: bool, sharing: LaneSharing) -> bool {
    skip && sharing == LaneSharing::Entire
}

/// C# `GraphRenderer.GetDiagonalSegmentInfo`.
pub(crate) fn diagonal_info(
    lanes: &SegmentLanesInfo,
    merge: bool,
    metrics: CellMetrics,
) -> DiagonalSegmentInfo {
    let draw_from_start = lanes.draw_from_start;
    let draw_to_end = lanes.draw_to_end;
    let is_the_revision_lane = lanes.is_the_revision_lane;

    let start_shift = lanes.center_lane - lanes.start_lane;
    let mut end_shift = lanes.end_lane - lanes.center_lane;
    let start_is_diagonal = start_shift.abs() == 1;
    let end_is_diagonal = end_shift.abs() == 1;
    let is_bow_of_diagonals =
        start_is_diagonal && end_is_diagonal && -start_shift.signum() == end_shift.signum();
    let bow_offset = metrics.lane_width / 6;
    let junction_bow_offset = if merge {
        metrics.lane_line_width
    } else {
        bow_offset
    };
    let mut horizontal_offset = if is_bow_of_diagonals {
        -start_shift.signum() * junction_bow_offset
    } else {
        0
    };

    // Go perpendicularly through the center in order to avoid crossing independent nodes.
    let mut draw_center_to_start_perpendicularly =
        draw_from_start && (start_shift == 0 || (!start_is_diagonal && !is_the_revision_lane));
    let mut draw_center_to_end_perpendicularly =
        draw_to_end && (end_shift == 0 || (!end_is_diagonal && !is_the_revision_lane));
    let draw_center_perpendicularly = is_bow_of_diagonals;
    let mut draw_center = draw_center_perpendicularly
        || !draw_from_start
        || !draw_to_end
        || (!draw_center_to_start_perpendicularly && !draw_center_to_end_perpendicularly);

    // Handle non-straight junctions.
    if lanes.end_lane < 0 && lanes.primary_end_lane >= 0 && start_shift != 0 {
        end_shift = lanes.primary_end_lane - lanes.center_lane;
        let same_direction = end_shift.signum() == start_shift.signum();
        if start_is_diagonal {
            let end_delta = end_shift.abs();
            if !same_direction || end_delta > 1 {
                draw_center_to_end_perpendicularly = true;
                draw_center = false;
                horizontal_offset = -start_shift.signum()
                    * if end_delta != 1 || same_direction {
                        metrics.lane_line_width / 3
                    } else {
                        bow_offset
                    };
            }
        } else if end_shift.abs() == 1 {
            // Multi-lane crossing continued by a diagonal.
            draw_center_to_start_perpendicularly = false;
            if !same_direction {
                // Bow.
                horizontal_offset = -start_shift.signum() * metrics.lane_line_width * 2 / 3;
            }
        } else {
            // Multi-lane crossing continued by a straight or a multi-lane crossing.
            draw_center_to_start_perpendicularly = false;
        }
    }

    DiagonalSegmentInfo {
        draw_from_start,
        draw_to_end,
        draw_center_to_start_perpendicularly,
        draw_center,
        draw_center_perpendicularly,
        draw_center_to_end_perpendicularly,
        is_the_revision_lane,
        horizontal_offset,
    }
}
