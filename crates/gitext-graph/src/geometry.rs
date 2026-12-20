//! UI independent drawing geometry: the segment shapes of C# `GraphRenderer` /
//! `SegmentRenderer`, as lines and cubic Bezier curves in row-local pixel coordinates.
//!
//! The painter only has to stroke the returned [`PathCmd`]s with the lane colour and
//! `CellMetrics::lane_line_width`.

/// A point in row-local coordinates: x counts from the left edge of the graph column, y from
/// the top of the row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointF {
    /// Horizontal position in pixels.
    pub x: f32,
    /// Vertical position in pixels.
    pub y: f32,
}

impl PointF {
    fn new(x: f32, y: f32) -> PointF {
        PointF { x, y }
    }
}

/// One stroke of a segment path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    /// A straight line. `antialias` is `false` for vertical lines (C# draws them without
    /// smoothing to keep them crisp); diagonal lines should be anti-aliased.
    Line {
        /// Start of the line.
        from: PointF,
        /// End of the line.
        to: PointF,
        /// Whether to anti-alias.
        antialias: bool,
    },
    /// A cubic Bezier curve (always anti-aliased).
    Cubic {
        /// Start point.
        from: PointF,
        /// First control point.
        c0: PointF,
        /// Second control point.
        c1: PointF,
        /// End point.
        to: PointF,
    },
}

/// Pixel sizes of the graph cells. C# scales 16 / 2 by the DPI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellMetrics {
    /// Width of one lane (C# `LaneWidth`, 16 at 96 dpi).
    pub lane_width: i32,
    /// Stroke width of lanes (C# `LaneLineWidth`, 2 at 96 dpi).
    pub lane_line_width: i32,
    /// Height of a row.
    pub row_height: i32,
}

impl CellMetrics {
    /// The C# defaults at 96 dpi (`LaneWidth` 16, `LaneLineWidth` 2) for the given row height.
    pub fn with_row_height(row_height: i32) -> CellMetrics {
        CellMetrics {
            lane_width: 16,
            lane_line_width: 2,
            row_height,
        }
    }

    /// Diameter of the node marker (C# `NodeDimension`, 10 at 96 dpi), scaled with the lane width.
    pub fn node_dimension(&self) -> i32 {
        self.lane_width * 10 / 16
    }

    /// The x of the center of a lane (C# `(int)((lane + 0.5) * LaneWidth)`).
    pub fn lane_center_x(&self, lane: i32) -> i32 {
        ((lane as f64 + 0.5) * self.lane_width as f64) as i32
    }
}

/// C# `SegmentRenderer` (the drawing calls are collected instead of executed). The GDI
/// anti-aliasing offset (-1/8 px) is not applied.
pub(crate) struct PathBuilder {
    metrics: CellMetrics,
    render_with_diagonals: bool,
    from_perpendicularly: bool,
    from_point: Option<(i32, i32)>,
    pub out: Vec<PathCmd>,
}

impl PathBuilder {
    pub fn new(metrics: CellMetrics, render_with_diagonals: bool) -> PathBuilder {
        PathBuilder {
            metrics,
            render_with_diagonals,
            from_perpendicularly: true,
            from_point: None,
            out: Vec::new(),
        }
    }

    /// C# `SegmentRenderer.DrawTo`.
    pub fn draw_to(&mut self, x: i32, y: i32, to_perpendicularly: bool) {
        if let Some(from) = self.from_point {
            self.draw(from, (x, y), self.from_perpendicularly, to_perpendicularly);
        }
        self.from_point = Some((x, y));
        self.from_perpendicularly = to_perpendicularly;
    }

    fn line(&mut self, from: PointF, to: PointF, antialias: bool) {
        self.out.push(PathCmd::Line {
            from,
            to,
            antialias,
        });
    }

    fn bezier(&mut self, from: PointF, c0: PointF, c1: PointF, to: PointF) {
        self.out.push(PathCmd::Cubic { from, c0, c1, to });
    }

    /// Draws a line from `start` to `start + fraction * cell_shift` and moves `start` there.
    /// Returns the bezier center (`end + shift`).
    fn move_draw_diagonally_from(
        &mut self,
        start: &mut PointF,
        fraction: f32,
        cell_shift: (f32, f32),
    ) -> PointF {
        let shift = (fraction * cell_shift.0, fraction * cell_shift.1);
        let end = PointF::new(start.x + shift.0, start.y + shift.1);
        self.line(*start, end, true);
        *start = end;
        PointF::new(end.x + shift.0, end.y + shift.1)
    }

    fn draw(&mut self, from: (i32, i32), to: (i32, i32), from_perp: bool, to_perp: bool) {
        let (from_x, from_y) = (from.0 as f32, from.1 as f32);
        let (to_x, to_y) = (to.0 as f32, to.1 as f32);
        if from.0 == to.0 {
            // Direct line without anti-aliasing.
            self.line(PointF::new(from_x, from_y), PointF::new(to_x, to_y), false);
            return;
        }

        let mut e0 = PointF::new(from_x, from_y);
        let mut e1 = PointF::new(to_x, to_y);

        let height = to.1 - from.1;
        let width = to.0 - from.0;
        let lane_width = self.metrics.lane_width;
        let single_lane = width.abs() <= lane_width;
        let cell_shift_w = width.signum() * lane_width;
        let cell_shift_h = self.metrics.row_height;
        let cell_shift = (cell_shift_w as f32, cell_shift_h as f32);

        if !from_perp && !to_perp && single_lane {
            // Direct line with anti-aliasing.
            self.line(e0, e1, true);
            return;
        }

        // Control points for the Bezier curve.
        let mut c0 = e0;
        let mut c1 = e1;

        const DIAGONAL_FRACTION_CURVE: f32 = 1.0 / 4.0;
        const PERPENDICULAR_FRACTION: f32 = DIAGONAL_FRACTION_CURVE;
        let perpendicular_offset = PERPENDICULAR_FRACTION * cell_shift.1;

        if from_perp && to_perp {
            if self.render_with_diagonals && single_lane {
                c0.y += perpendicular_offset;
                c1.y -= perpendicular_offset;

                let mid = PointF::new(0.5 * (e0.x + e1.x), 0.5 * (e0.y + e1.y));
                let shift = (
                    DIAGONAL_FRACTION_CURVE * cell_shift.0,
                    DIAGONAL_FRACTION_CURVE * cell_shift.1,
                );
                self.bezier(e0, c0, PointF::new(mid.x - shift.0, mid.y - shift.1), mid);
                self.bezier(e1, c1, PointF::new(mid.x + shift.0, mid.y + shift.1), mid);
                return;
            }
            let mid_y = 0.5 * (from_y + to_y);
            c0.y = mid_y;
            c1.y = mid_y;
        } else if single_lane {
            // Is the end of a diagonal.
            let diagonal_fraction_straight = if height < cell_shift_h {
                2.0 / 5.0
            } else {
                0.5
            };
            if from_perp {
                self.move_draw_diagonally_from(&mut e1, -diagonal_fraction_straight, cell_shift);

                // Prepare the remaining curve.
                c1 = PointF::new(
                    e1.x - DIAGONAL_FRACTION_CURVE * cell_shift.0,
                    e1.y - DIAGONAL_FRACTION_CURVE * cell_shift.1,
                );
                c0.y += perpendicular_offset;
            } else {
                self.move_draw_diagonally_from(&mut e0, diagonal_fraction_straight, cell_shift);

                c0 = PointF::new(
                    e0.x + DIAGONAL_FRACTION_CURVE * cell_shift.0,
                    e0.y + DIAGONAL_FRACTION_CURVE * cell_shift.1,
                );
                c1.y -= perpendicular_offset;
            }
        } else {
            // Is a multi-lane crossing.
            let diagonal_fraction_straight = 1.0 / 6.0;
            if from_perp {
                c0.y += perpendicular_offset;
            } else {
                c0 =
                    self.move_draw_diagonally_from(&mut e0, diagonal_fraction_straight, cell_shift);
            }
            if to_perp {
                c1.y -= perpendicular_offset;
            } else {
                c1 = self.move_draw_diagonally_from(
                    &mut e1,
                    -diagonal_fraction_straight,
                    cell_shift,
                );
            }
        }

        self.bezier(e0, c0, c1, e1);
    }
}
