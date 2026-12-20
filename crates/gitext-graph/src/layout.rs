//! Row cache building and lane straightening (the core of C# `RevisionGraph`).
//!
//! All functions here work on indices and are independent of the id type; see
//! [`crate::RevisionGraph`] for the public wrapper.

use std::cmp::Ordering;

use crate::config::MAX_LANES;
use crate::model::{Core, RevIdx, SegIdx};
use crate::row::{Lane, LaneSharing, Row};

/// C# `_orderSegmentsLookAhead`.
const ORDER_SEGMENTS_LOOK_AHEAD: usize = 50;
/// C# `_straightenLanesLookAhead`.
const STRAIGHTEN_LANES_LOOK_AHEAD: i64 = 20;

impl Core {
    // ---- lane access (builds the row lanes lazily) -------------------------------------------

    /// Builds the lanes of `row` if that has not happened yet.
    pub fn ensure_built(&mut self, row: usize) {
        if self.rows[row].is_built() {
            return;
        }
        let score = self.rev(self.rows[row].revision).score;
        let merge = self.config.merge_graph_lanes_having_common_parent;
        let Core { rows, segs, .. } = self;
        rows[row].ensure_built(score, segs, merge);
    }

    pub fn lane_for_segment(&mut self, row: usize, seg: SegIdx) -> Lane {
        self.ensure_built(row);
        self.rows[row].lane_for_segment(seg)
    }

    pub fn move_lanes_right(&mut self, row: usize, from_lane: i32, by: i32) {
        self.ensure_built(row);
        self.rows[row].move_lanes_right(from_lane, by);
    }

    /// C# `RevisionGraphRow.FirstParentOrSelf`.
    pub fn first_parent_or_self(&mut self, row: usize, seg: SegIdx) -> SegIdx {
        let revision = self.rows[row].revision;
        if self.seg(seg).parent != revision
            || self.lane_for_segment(row, seg).sharing != LaneSharing::ExclusiveOrPrimary
        {
            return seg;
        }
        self.rows[row]
            .segments
            .iter()
            .copied()
            .find(|&s| self.seg(s).child == revision)
            .unwrap_or(seg)
    }

    // ---- look-ahead -----------------------------------------------------------------------

    /// C# `_straightenDiagonalsLookAhead`.
    pub fn straighten_diagonals_look_ahead(&self) -> i64 {
        if self.config.straighten_graph_diagonals {
            STRAIGHTEN_LANES_LOOK_AHEAD / 2
        } else {
            0
        }
    }

    /// C# `_straightenLookAhead`: rows needed after a row before it is final.
    pub fn straighten_look_ahead(&self) -> i64 {
        2 * (self.straighten_diagonals_look_ahead() + STRAIGHTEN_LANES_LOOK_AHEAD)
    }

    // ---- ordered nodes cache --------------------------------------------------------------

    /// C# `BuildOrderedNodesCache`: the revisions sorted by score, up to (at least)
    /// `current_row_index`.
    ///
    /// C# re-sorts everything whenever the cache is too short. Here a cache that is still valid
    /// is only extended with the revisions added since (their scores are above everything in the
    /// cache as long as `mark_cache_invalid_if_needed` did not invalidate it).
    pub fn build_ordered_nodes_cache(&mut self, current_row_index: usize) {
        let wanted = (self.count as i64 - 1).min(current_row_index as i64);
        if !self.nodes_invalid && self.ordered_nodes.len() as i64 > wanted {
            return;
        }
        if self.nodes_invalid {
            self.nodes_invalid = false;
            self.pending.clear();
            let mut all = self.complete.clone();
            all.sort_by_key(|&r| self.revs[r.0 as usize].score);
            self.ordered_nodes = all;
        } else {
            let mut added = std::mem::take(&mut self.pending);
            added.sort_by_key(|&r| self.revs[r.0 as usize].score);
            self.ordered_nodes.extend(added);
        }
    }

    /// C# `MarkCacheAsInvalidIfNeeded`. Returns whether the ordered node cache is invalid.
    ///
    /// Unlike C#, the lowest score is kept (`min`) instead of overwritten, so a later in-order
    /// revision cannot hide an earlier out-of-order one from the row cache validity check.
    pub fn mark_cache_invalid_if_needed(&mut self, min_score: i32) -> bool {
        if !self.nodes_invalid
            && let Some(&last) = self.ordered_nodes.last()
            && min_score <= self.rev(last).score
        {
            self.nodes_invalid = true;
        }
        self.row_cache_invalid_from_score = self.row_cache_invalid_from_score.min(min_score);
        self.nodes_invalid
    }

    // ---- row cache ------------------------------------------------------------------------

    /// C# `IsRowCacheDirty`, against the current ordered node cache.
    pub fn is_row_cache_dirty(&mut self) -> bool {
        if self.rows.is_empty() {
            self.row_cache_invalid_from_score = i32::MAX;
            return false;
        }
        let last = self.rows.len() - 1;
        let last_score = self.rev(self.rows[last].revision).score;
        if self.row_cache_invalid_from_score <= last_score
            || self.rows.len() > self.ordered_nodes.len()
        {
            return true;
        }
        self.rows[last].revision != self.ordered_nodes[last]
            || self.rows[0].revision != self.ordered_nodes[0]
    }

    /// C# `GetCachedCount`.
    pub fn cached_count(&mut self) -> usize {
        let cached = self.rows.len();
        if cached == 0 {
            return 0;
        }
        self.build_ordered_nodes_cache(usize::MAX);
        if self.is_row_cache_dirty() {
            return 0;
        }
        if self.loading_completed && cached == self.count {
            cached
        } else {
            (cached as i64 - self.straighten_look_ahead()).max(0) as usize
        }
    }

    /// C# `CacheTo`.
    pub fn cache_to(&mut self, current_row_index: usize, last_to_cache_row_index: usize) {
        let look_ahead = self.straighten_look_ahead();
        let mut current = current_row_index as i64 + look_ahead;
        let mut last = last_to_cache_row_index as i64 + look_ahead;
        if self.loading_completed {
            let max_row_index = self.count as i64 - 1;
            current = current.min(max_row_index);
            last = last.min(max_row_index);
        }
        self.build_ordered_nodes_cache(current.max(0) as usize);
        self.build_ordered_row_cache(last);
    }

    /// C# `BuildOrderedRowCache`.
    fn build_ordered_row_cache(&mut self, mut last_to_cache: i64) {
        let order_segments = self.config.reduce_graph_crossings();
        let last_ordered_node = self.ordered_nodes.len() as i64 - 1;
        let mut loading_completed = self.loading_completed;
        if self.is_row_cache_dirty() {
            self.rows.clear();
        }
        // The rows that remain are valid, and the rows built from now on see all revisions
        // added so far. (C# only resets this when it clears the row cache, which leaves the
        // cache "dirty" after it was extended past the score of a revision added meanwhile, so
        // rows cannot be read until the next `CacheTo`.)
        self.row_cache_invalid_from_score = i32::MAX;

        let max_last = last_ordered_node
            - if loading_completed || !order_segments {
                0
            } else {
                ORDER_SEGMENTS_LOOK_AHEAD as i64
            };
        if last_to_cache > max_last {
            last_to_cache = max_last;
            loading_completed = false;
        }

        let start_index = self.rows.len() as i64;
        if start_index > last_to_cache {
            return;
        }

        for next in start_index..=last_to_cache {
            self.build_row(next as usize, order_segments);
        }

        // Straightening does not apply to the first and the last row. The single node there
        // shall not be moved. Straighten only lines for which the full look-ahead is loaded.
        loading_completed = loading_completed && last_to_cache == last_ordered_node;
        let limit = self.config.straighten_graph_segments_limit;

        let lanes_start = (start_index - STRAIGHTEN_LANES_LOOK_AHEAD).max(1);
        let lanes_last = if loading_completed {
            last_to_cache - 1
        } else {
            last_to_cache - STRAIGHTEN_LANES_LOOK_AHEAD
        };
        self.straighten_lanes(lanes_start, lanes_last, last_to_cache, limit);

        let diagonals_look_ahead = self.straighten_diagonals_look_ahead();
        if diagonals_look_ahead > 0 {
            let start = (start_index - STRAIGHTEN_LANES_LOOK_AHEAD - diagonals_look_ahead).max(1);
            let last = if loading_completed {
                last_to_cache - 1
            } else {
                last_to_cache - STRAIGHTEN_LANES_LOOK_AHEAD - diagonals_look_ahead
            };
            self.straighten_diagonals(start, last, last_to_cache, diagonals_look_ahead, limit);
        }
    }

    /// Creates the row for the revision at `next` in the ordered nodes (the body of the loop in
    /// C# `BuildOrderedRowCache`).
    fn build_row(&mut self, next: usize, order_segments: bool) {
        let revision = self.ordered_nodes[next];
        let mut start_segments: Vec<SegIdx> = self.rev(revision).start_segments.clone();
        if order_segments {
            start_segments = self.order_segments(start_segments, next);
        }

        let segments: Vec<SegIdx>;
        if next == 0 {
            // The first row starts with only the start segments of its revision.
            segments = start_segments.clone();
            let mut prev: Option<SegIdx> = None;
            for &start in &start_segments {
                let li = self.new_lane_info(start, prev, None);
                self.seg_mut(start).lane_info = Some(li);
                prev = Some(start);
            }
        } else {
            // Copy the lanes of the previous row.
            let prev_row = next - 1;
            let prev_revision = self.rows[prev_row].revision;
            let prev_len = self.rows[prev_row].segments.len();
            let mut list = Vec::with_capacity(prev_len + start_segments.len());
            let mut start_segments_added = false;

            for i in 0..prev_len {
                let segment = self.rows[prev_row].segments[i];
                if self.seg(segment).parent == prev_revision {
                    continue;
                }
                list.push(segment);

                // This segment of the previous row connects to the revision of this row: all new
                // segments that start from this revision continue in its lane.
                if revision == self.seg(segment).parent {
                    let mut prev_segment = segment;
                    let mut next_segment: Option<SegIdx> = None;
                    for j in (i + 1)..prev_len {
                        let candidate = self.rows[prev_row].segments[j];
                        let candidate_parent = self.seg(candidate).parent;
                        if candidate_parent != prev_revision && candidate_parent != revision {
                            next_segment = Some(candidate);
                            break;
                        }
                    }

                    if !start_segments_added {
                        start_segments_added = true;
                        list.extend_from_slice(&start_segments);
                    }

                    for (k, &start) in start_segments.iter().enumerate() {
                        let segment_lane_info = self.seg(segment).lane_info;
                        if k == 0 {
                            let current = self.seg(start).lane_info;
                            let replace = match (current, segment_lane_info) {
                                (None, _) => true,
                                (Some(c), Some(s)) => {
                                    self.lane_info_start_score(c) > self.lane_info_start_score(s)
                                }
                                (Some(_), None) => false,
                            };
                            if replace {
                                self.seg_mut(start).lane_info = segment_lane_info;
                            }
                        } else if self.seg(start).lane_info.is_none() {
                            let li = match segment_lane_info {
                                None => self.new_lane_info(start, Some(prev_segment), next_segment),
                                Some(derived) => self.new_derived_lane_info(
                                    start,
                                    Some(prev_segment),
                                    next_segment,
                                    derived,
                                ),
                            };
                            self.seg_mut(start).lane_info = Some(li);
                        }
                        prev_segment = start;
                    }
                }
            }

            // The start segments do not connect to any previous row: this is a new branch.
            if !start_segments_added {
                let mut prev = list.last().copied();
                list.extend_from_slice(&start_segments);
                for &start in &start_segments {
                    let li = self.new_lane_info(start, prev, None);
                    self.seg_mut(start).lane_info = Some(li);
                    prev = Some(start);
                }
            }
            segments = list;
        }

        self.rows.push(Row::new(revision, segments));
    }

    // ---- ordering of start segments (merge_graph_lanes_having_common_parent == false) ------

    /// C# local function `Order`: sorts the start segments of the revision at `next` to reduce
    /// crossings. Uses .NET's sort algorithm for up to 16 segments, because the comparison is not
    /// a total order and the result depends on the algorithm.
    fn order_segments(&self, segments: Vec<SegIdx>, next: usize) -> Vec<SegIdx> {
        if segments.len() < 2 {
            return segments;
        }
        let orderer = Orderer {
            core: self,
            next,
            end: (next + ORDER_SEGMENTS_LOOK_AHEAD).min(self.ordered_nodes.len()),
        };
        dotnet_order_by(segments, |a, b| orderer.compare(a, b))
    }

    // ---- straightening ----------------------------------------------------------------------

    /// C# local function `StraightenLanes`.
    fn straighten_lanes(
        &mut self,
        start_index: i64,
        last_straighten_index: i64,
        last_look_ahead_index: i64,
        segments_limit: usize,
    ) {
        // Try to detect this:
        // | | |<-- previous lane
        // |/ /
        // * |<---- current lane
        // | |
        // | |
        // | |
        // |\ \
        // | | |<-- look-ahead lane
        //
        // And change it into this:
        // | | |
        // |/  |
        // *   |
        // |   |
        // |   |
        // |   |
        // |\  |
        // | | |
        //
        // also if the distance is > 1 but only if the other distance is exactly 1
        let mut go_back_limit = 1i64;
        let mut current_index = start_index;
        while current_index <= last_straighten_index {
            go_back_limit = go_back_limit.max(current_index - STRAIGHTEN_LANES_LOOK_AHEAD);

            let current = current_index as usize;
            if self.rows[current].segments.len() > segments_limit {
                current_index += 1;
                continue;
            }

            let mut moved = false;
            let take = self.rows[current].segments.len().min(MAX_LANES);
            for k in 0..take {
                let segment = self.rows[current].segments[k];
                let current_row_lane = self.lane_for_segment(current, segment);
                if current_row_lane.sharing != LaneSharing::ExclusiveOrPrimary {
                    continue;
                }

                let current_lane = current_row_lane.index;
                let previous_lane = self.lane_for_segment(current - 1, segment).index;
                if previous_lane <= current_lane {
                    continue;
                }

                let straightened_current_lane = current_lane + 1;
                let mut look_ahead_lane = current_lane;
                let mut segment_or_ancestor = self.first_parent_or_self(current, segment);
                let last_index =
                    (current_index + STRAIGHTEN_LANES_LOOK_AHEAD).min(last_look_ahead_index);
                let mut look_ahead_index = current_index + 1;
                while look_ahead_lane == current_lane && look_ahead_index <= last_index {
                    let look_ahead = look_ahead_index as usize;
                    look_ahead_lane = self.lane_for_segment(look_ahead, segment_or_ancestor).index;
                    if look_ahead_lane == straightened_current_lane
                        || (look_ahead_lane > straightened_current_lane
                            && previous_lane == straightened_current_lane)
                    {
                        for move_index in current..look_ahead {
                            self.move_lanes_right(move_index, current_lane, 1);
                        }
                        moved = true;
                        break;
                    }
                    segment_or_ancestor =
                        self.first_parent_or_self(look_ahead, segment_or_ancestor);
                    look_ahead_index += 1;
                }

                if moved {
                    break;
                }
            }

            // If moved, check again whether the lanes of previous rows can be moved, too.
            current_index = if moved {
                (current_index - STRAIGHTEN_LANES_LOOK_AHEAD).max(go_back_limit)
            } else {
                current_index + 1
            };
        }
    }

    /// C# local function `StraightenDiagonals`.
    fn straighten_diagonals(
        &mut self,
        start_index: i64,
        last_straighten_index: i64,
        last_look_ahead_index: i64,
        look_ahead: i64,
        segments_limit: usize,
    ) {
        let mut go_back_limit = 1i64;
        let mut current_index = start_index;
        while current_index <= last_straighten_index {
            go_back_limit = go_back_limit.max(current_index - look_ahead);
            let current_last_look_ahead = (current_index + look_ahead).min(last_look_ahead_index);

            let current = current_index as usize;
            if self.rows[current].segments.len() > segments_limit {
                current_index += 1;
                continue;
            }

            let mut moved = false;
            let take = self.rows[current].segments.len().min(MAX_LANES);
            for k in 0..take {
                let segment = self.rows[current].segments[k];
                let current_row_lane = self.lane_for_segment(current, segment);
                if current_row_lane.sharing != LaneSharing::ExclusiveOrPrimary {
                    continue;
                }

                let current_lane = current_row_lane.index;
                let previous_lane = self.lane_for_segment(current - 1, segment).index;

                // Unfold one-lane shift to diagonal (cannot be done together with
                // TurnMultiLaneCrossingIntoDiagonal(diagonalDelta: -1))
                // Try to detect this:
                // * | | <-- previous lane
                // |/ /
                // * | <---- current lane
                // | |
                // * | <---- next lane
                // |/
                // * <------ end lane
                //
                // And change it into this:
                // * | | <-- previous lane
                // |/  |
                // *   | <-- current lane
                // |  /
                // * / <---- next lane
                // |/
                // * <------ end lane
                if current_lane == previous_lane - 1 && current_index + 2 <= current_last_look_ahead
                {
                    let mut segment_or_ancestor = self.first_parent_or_self(current, segment);
                    let next_lane = self
                        .lane_for_segment(current + 1, segment_or_ancestor)
                        .index;
                    if next_lane == current_lane {
                        segment_or_ancestor =
                            self.first_parent_or_self(current + 1, segment_or_ancestor);
                        let end_lane = self
                            .lane_for_segment(current + 2, segment_or_ancestor)
                            .index;
                        if end_lane >= 0
                            && end_lane == next_lane - 1
                            && !self.is_prev_lane_diagonal(current_index, segment, previous_lane, 1)
                        {
                            self.move_lanes_right(current, current_lane, 1);
                            moved = true;
                            break;
                        }
                    }
                }

                moved = self.turn_multi_lane_crossing_into_diagonal(
                    1,
                    current_index,
                    current_last_look_ahead,
                    segment,
                    previous_lane,
                    current_lane,
                ) || self.turn_multi_lane_crossing_into_diagonal(
                    -1,
                    current_index,
                    current_last_look_ahead,
                    segment,
                    previous_lane,
                    current_lane,
                );
                if moved {
                    break;
                }

                // Join multi-lane crossings
                // Try to detect this:
                // | | * | <-- previous lane (not diagonal)
                // | |/ /
                // | * | <---- current lane
                // |,-´
                // | <-------- next lane (not diagonal)
                //
                // And change it into this:
                // | | * | <-- previous lane
                // | |/  |
                // | *   | <-- current lane
                // |,---´
                // | <-------- next lane
                let delta_prev = previous_lane - current_lane;
                if previous_lane >= 0 && delta_prev.abs() >= 1 {
                    let mut segment_or_ancestor = self.first_parent_or_self(current, segment);
                    let next_lane = self
                        .lane_for_segment(current + 1, segment_or_ancestor)
                        .index;
                    let delta_next = current_lane - next_lane;
                    if next_lane >= 0
                        && delta_next.signum() == delta_prev.signum()
                        && (delta_next + delta_prev).abs() >= 3
                        && !self.is_prev_lane_diagonal(
                            current_index,
                            segment,
                            previous_lane,
                            delta_prev.signum(),
                        )
                    {
                        // C# local function IsNextLaneDiagonal
                        let next_is_diagonal = if current_index + 2 > current_last_look_ahead {
                            false
                        } else {
                            segment_or_ancestor =
                                self.first_parent_or_self(current + 1, segment_or_ancestor);
                            let next_next_lane = self
                                .lane_for_segment(current + 2, segment_or_ancestor)
                                .index;
                            next_next_lane >= 0 && next_next_lane == next_lane - delta_next.signum()
                        };
                        if !next_is_diagonal {
                            let move_by = if delta_next < 0 {
                                -delta_next
                            } else {
                                delta_prev
                            };
                            self.move_lanes_right(current, current_lane, move_by);
                            moved = true;
                            break;
                        }
                    }
                }
            }

            // If moved, check again whether the lanes of previous rows can be moved, too.
            current_index = if moved {
                (current_index - look_ahead).max(go_back_limit)
            } else {
                current_index + 1
            };
        }
    }

    /// C# local function `IsPrevLaneDiagonal`.
    fn is_prev_lane_diagonal(
        &mut self,
        current_index: i64,
        segment: SegIdx,
        previous_lane: i32,
        diagonal_delta: i32,
    ) -> bool {
        if current_index < 2 {
            return false;
        }
        let prev_prev_lane = self
            .lane_for_segment(current_index as usize - 2, segment)
            .index;
        prev_prev_lane >= 0 && prev_prev_lane == previous_lane + diagonal_delta
    }

    /// C# local function `TurnMultiLaneCrossingIntoDiagonal`.
    ///
    /// ```text
    /// * | <------ previous lane          * | <------ previous lane
    /// | |                                |  \
    /// * | <------ current lane    ==>    *   \ <---- current lane
    /// |\-.-.                             |\-. \
    /// * | | | <-- end lane               * | | | <-- end lane
    ///
    /// * | | | <-- previous lane          * | | | <-- previous lane
    /// |/-´-´                             |/-´ /
    /// * | <------ current lane    ==>    *   / <---- current lane
    /// | |                                |  /
    /// * | <------ end lane               * | <------ end lane
    /// ```
    fn turn_multi_lane_crossing_into_diagonal(
        &mut self,
        diagonal_delta: i32,
        current_index: i64,
        current_last_look_ahead: i64,
        segment: SegIdx,
        previous_lane: i32,
        current_lane: i32,
    ) -> bool {
        // (row, lane, by)
        let mut move_lane_by: Vec<(usize, i32, i32)> = Vec::new();
        let mut segment_or_ancestor = segment;
        let mut diagonal_lane = if previous_lane >= 0 {
            previous_lane
        } else {
            current_lane
        };
        let mut look_ahead_index = current_index;
        while look_ahead_index <= current_last_look_ahead {
            diagonal_lane += diagonal_delta;
            let end_row = look_ahead_index as usize;
            let end_lane = self.lane_for_segment(end_row, segment_or_ancestor);
            let move_by = diagonal_lane - end_lane.index;
            let last_chance = end_lane.sharing == LaneSharing::DifferentStart;
            if move_by < 0
                || end_lane.index < 0
                || !(end_lane.sharing == LaneSharing::ExclusiveOrPrimary || last_chance)
            {
                return false;
            }

            // Unfold one-lane shift to diagonal, too
            // Try to detect this:
            // * <------ previous lane
            // |\
            // * | <---- current lane
            // | |
            // * | <---- move lane
            // |\ \
            // * | | <-- keep lane
            // | | |
            // * | | <-- end lane
            //
            // And change it into this:
            // * <------ previous lane
            // |\
            // * \ <---- current lane
            // |  \
            // *   | <-- move lane
            // |\  |
            // * | | <-- keep lane with moveBy == 1
            // | | |
            // * | | <-- end lane with moveBy >= 2
            if move_by >= 2
                && move_lane_by.len() == 2
                && look_ahead_index == current_index + 3
                && move_lane_by[1].2 == 1
            {
                self.apply_moves(&move_lane_by[..1]);
                return true;
            }

            // Diagonal ends
            if move_by == 0 && !move_lane_by.is_empty() {
                self.apply_moves(&move_lane_by);
                return true;
            }

            if last_chance {
                return false;
            }

            if move_by > 0 {
                move_lane_by.push((end_row, end_lane.index, move_by));
            }

            segment_or_ancestor = self.first_parent_or_self(end_row, segment_or_ancestor);
            look_ahead_index += 1;
        }
        false
    }

    fn apply_moves(&mut self, moves: &[(usize, i32, i32)]) {
        for &(row, lane, by) in moves {
            self.move_lanes_right(row, lane, by);
        }
    }
}

// ---- segment ordering ---------------------------------------------------------------------

struct Orderer<'a> {
    core: &'a Core,
    next: usize,
    end: usize,
}

impl Orderer<'_> {
    /// C# local function `GetRowIndex`: the distance in rows to `revision`, `i32::MAX` if it is
    /// not within the look-ahead.
    fn row_index(&self, revision: RevIdx) -> i32 {
        for index in (self.next + 1)..self.end {
            if self.core.ordered_nodes[index] == revision {
                return (index - self.next) as i32;
            }
        }
        i32::MAX
    }

    fn score(&self, seg: SegIdx, row: i32) -> i32 {
        let parent = self.core.rev(self.core.seg(seg).parent);
        let grand_parent_count = parent.start_segments.len();
        if grand_parent_count == 0 {
            row // initial revision
        } else if grand_parent_count >= 2 {
            -2_000_000_000 + row // merged into
        } else if parent.children.len() > 1 {
            -1_000_000_000 + row // branched from
        } else {
            row // just a commit
        }
    }

    fn is_ancestor_of(&self, ancestor: RevIdx, child: RevIdx, stop_row: i32) -> bool {
        if self.core.parents(child).any(|p| p == ancestor) {
            return true;
        }
        for parent in self.core.parents(child) {
            if self.row_index(parent) < stop_row && self.is_ancestor_of(ancestor, parent, stop_row)
            {
                return true;
            }
        }
        false
    }

    fn compare(&self, a: SegIdx, b: SegIdx) -> Ordering {
        let parent_a = self.core.seg(a).parent;
        let parent_b = self.core.seg(b).parent;
        let row_a = self.row_index(parent_a);
        let row_b = self.row_index(parent_b);

        // Prefer the one which is the ancestor of the other.
        if row_a != i32::MAX && row_b != i32::MAX {
            if row_a > row_b && self.is_ancestor_of(parent_a, parent_b, row_a) {
                return Ordering::Less;
            } else if row_b > row_a && self.is_ancestor_of(parent_b, parent_a, row_b) {
                return Ordering::Greater;
            }
        }
        self.score(a, row_a).cmp(&self.score(b, row_b))
    }
}

/// Sorts like .NET's `Enumerable.OrderBy` (stable, via `Span.Sort` with the original index as
/// tie breaker). `cmp` need not be a total order, so Rust's `sort_by` (which may panic then)
/// cannot be used. Up to 16 elements this is exactly the .NET algorithm; beyond that a stable
/// merge sort is used instead of .NET's introsort.
fn dotnet_order_by<T: Copy>(items: Vec<T>, cmp: impl Fn(T, T) -> Ordering) -> Vec<T> {
    let n = items.len();
    let compare = |a: usize, b: usize| -> i32 {
        match cmp(items[a], items[b]) {
            Ordering::Less => -1,
            Ordering::Greater => 1,
            Ordering::Equal => a as i32 - b as i32,
        }
    };
    let mut map: Vec<usize> = (0..n).collect();

    if n <= 16 {
        let swap_if_greater = |map: &mut Vec<usize>, i: usize, j: usize| {
            if i != j && compare(map[i], map[j]) > 0 {
                map.swap(i, j);
            }
        };
        match n {
            0 | 1 => {}
            2 => swap_if_greater(&mut map, 0, 1),
            3 => {
                swap_if_greater(&mut map, 0, 1);
                swap_if_greater(&mut map, 0, 2);
                swap_if_greater(&mut map, 1, 2);
            }
            _ => {
                // .NET ArraySortHelper.InsertionSort
                for i in 0..n - 1 {
                    let t = map[i + 1];
                    let mut j = i as isize;
                    while j >= 0 && compare(t, map[j as usize]) < 0 {
                        map[(j + 1) as usize] = map[j as usize];
                        j -= 1;
                    }
                    map[(j + 1) as usize] = t;
                }
            }
        }
    } else {
        // Stable bottom-up merge sort that never panics on inconsistent comparisons.
        let mut width = 1;
        let mut buffer = map.clone();
        while width < n {
            let mut start = 0;
            while start < n {
                let mid = (start + width).min(n);
                let end = (start + 2 * width).min(n);
                let (mut l, mut r, mut o) = (start, mid, start);
                while l < mid && r < end {
                    if compare(map[r], map[l]) < 0 {
                        buffer[o] = map[r];
                        r += 1;
                    } else {
                        buffer[o] = map[l];
                        l += 1;
                    }
                    o += 1;
                }
                while l < mid {
                    buffer[o] = map[l];
                    l += 1;
                    o += 1;
                }
                while r < end {
                    buffer[o] = map[r];
                    r += 1;
                    o += 1;
                }
                start += 2 * width;
            }
            std::mem::swap(&mut map, &mut buffer);
            width *= 2;
        }
    }
    map.into_iter().map(|i| items[i]).collect()
}
