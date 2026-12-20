//! Finding the node a lane belongs to (C# `LaneNodeLocator`), used for lane tooltips.

use std::hash::Hash;

use crate::graph::RevisionGraph;
use crate::model::RevIdx;

/// Result of [`LaneNodeLocator::find_prev_node`] (C# tuple `(revision, isAtNode, singleChild)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LaneNode {
    /// The revision at the lane: the row's revision if the lane is the node lane, otherwise the
    /// parent the lane leads to. `None` if there is none.
    pub revision: Option<RevIdx>,
    /// The lane is the node lane of the row.
    pub is_at_node: bool,
    /// For a lane that is not the node lane: the child of the lane's first segment.
    pub single_child: Option<RevIdx>,
}

impl LaneNode {
    /// C# `LaneNodeLocator.NotFoundResult`.
    pub const NOT_FOUND: LaneNode = LaneNode {
        revision: None,
        is_at_node: false,
        single_child: None,
    };
}

/// The rows the locator reads (C# `IRevisionGraphRowProvider` + `IRevisionGraphRow`).
pub trait LaneRowSource {
    /// The revision of `row` and its node lane, `None` if the row is not available.
    fn row_revision_lane(&mut self, row: usize) -> Option<(RevIdx, i32)>;
    /// `(parent, child)` of all segments of `row` in `lane`.
    fn segments_for_lane(&mut self, row: usize, lane: i32) -> Vec<(RevIdx, RevIdx)>;
}

impl<Id: Copy + Eq + Hash> LaneRowSource for RevisionGraph<Id> {
    fn row_revision_lane(&mut self, row: usize) -> Option<(RevIdx, i32)> {
        let info = self.row_info(row)?;
        Some((info.revision, info.revision_lane))
    }

    fn segments_for_lane(&mut self, row: usize, lane: i32) -> Vec<(RevIdx, RevIdx)> {
        self.row_info(row)
            .map(|info| {
                info.segments
                    .iter()
                    .filter(|s| s.lane.index == lane)
                    .map(|s| (s.parent, s.child))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// C# `LaneNodeLocator`.
pub struct LaneNodeLocator<'a, S: LaneRowSource> {
    rows: &'a mut S,
}

impl<'a, S: LaneRowSource> LaneNodeLocator<'a, S> {
    /// Creates a locator reading rows from `rows` (usually the [`RevisionGraph`]).
    pub fn new(rows: &'a mut S) -> Self {
        LaneNodeLocator { rows }
    }

    /// C# `FindPrevNode`: the node the lane `lane` of row `row_index` leads from or to.
    ///
    /// Negative `row_index` or `lane` give [`LaneNode::NOT_FOUND`].
    ///
    /// # Panics
    ///
    /// In debug builds, if the segments of the lane do not all have the same parent (as C# does
    /// in DEBUG builds).
    pub fn find_prev_node(&mut self, row_index: i32, lane: i32) -> LaneNode {
        if row_index < 0 || lane < 0 {
            // As unlikely as it may be: don't fail, just pretend we couldn't find it.
            return LaneNode::NOT_FOUND;
        }
        let row = row_index as usize;
        let Some((revision, revision_lane)) = self.rows.row_revision_lane(row) else {
            return LaneNode::NOT_FOUND;
        };

        if revision_lane == lane {
            return LaneNode {
                revision: Some(revision),
                is_at_node: true,
                single_child: None,
            };
        }

        let segments = self.rows.segments_for_lane(row, lane);
        if let Some(&(first_parent, first_child)) = segments.first() {
            debug_assert!(
                segments.iter().all(|&(parent, _)| parent == first_parent),
                "All segments for a lane should have the same parent.\n\
                 Not fulfilled for rowIndex {row_index} lane {lane} with {} segments.",
                segments.len()
            );
            return LaneNode {
                revision: Some(first_parent),
                is_at_node: false,
                single_child: Some(first_child),
            };
        }

        LaneNode::NOT_FOUND
    }
}
