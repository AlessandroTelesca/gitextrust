//! One graph row and its lane assignment (C# `RevisionGraphRow`, `Lane`, `LaneSharing`).

use crate::model::{RevIdx, SegIdx, Segment};

/// How a segment shares its lane with other segments in the same row (C# `LaneSharing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LaneSharing {
    /// The segment uses the lane exclusively or is the initial user of the lane.
    ExclusiveOrPrimary,
    /// The segment entirely re-uses a lane with another one because they have the same parent.
    Entire,
    /// The segment partially re-uses a lane with another one because they have the same parent.
    DifferentStart,
    /// The segment partially re-uses a lane with another one because they have the same child.
    DifferentEnd,
}

/// The lane a segment occupies in a row (C# `Lane`). `index` is `-1` if the segment is not in the
/// row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    /// Zero based lane number, counted from the left.
    pub index: i32,
    /// How the lane is shared with other segments of the row.
    pub sharing: LaneSharing,
}

pub(crate) const NO_LANE: Lane = Lane {
    index: -1,
    sharing: LaneSharing::ExclusiveOrPrimary,
};

/// C# `RevisionGraphRow`: the segments that cross the row or connect to its revision. The lane
/// assignment is computed lazily on first access (C# `BuildSegmentLanes`).
#[derive(Debug)]
pub(crate) struct Row {
    pub revision: RevIdx,
    pub segments: Vec<SegIdx>,
    built: Option<RowLanes>,
}

#[derive(Debug)]
struct RowLanes {
    /// Lane of each entry of `Row::segments` (same order).
    lanes: Vec<Lane>,
    /// `(segment, position)` sorted by segment, for rows with many segments.
    sorted: Vec<(SegIdx, u32)>,
    lane_count: i32,
    revision_lane: i32,
    /// Gaps created by `move_lanes_right`.
    gaps: Vec<i32>,
}

/// Rows with at most this many segments are searched linearly.
const LINEAR_SEARCH_LIMIT: usize = 12;

impl Row {
    pub fn new(revision: RevIdx, segments: Vec<SegIdx>) -> Row {
        Row {
            revision,
            segments,
            built: None,
        }
    }

    pub fn is_built(&self) -> bool {
        self.built.is_some()
    }

    /// C# `BuildSegmentLanes`. `revision_score` is the score of this row's revision.
    pub fn ensure_built(&mut self, revision_score: i32, segs: &mut [Segment], merge: bool) {
        if self.built.is_some() {
            return;
        }
        self.built = Some(self.build(revision_score, segs, merge));
    }

    fn build(&self, revision_score: i32, segs: &mut [Segment], merge: bool) -> RowLanes {
        let revision = self.revision;
        let mut lane_count = 0i32;
        let mut revision_lane = -1i32;
        let mut has_start = false;
        let mut has_end = false;
        let mut lanes: Vec<Lane> = Vec::with_capacity(self.segments.len());

        for (k, &seg) in self.segments.iter().enumerate() {
            let (seg_child, seg_parent) = (segs[seg.0 as usize].child, segs[seg.0 as usize].parent);
            let lane = if seg_child == revision {
                // The segment starts at this row's revision.
                if revision_lane < 0 {
                    revision_lane = lane_count;
                    lane_count += 1;
                }
                segs[seg.0 as usize].secondary_shared_since = i32::MAX;
                let sharing = if has_start {
                    LaneSharing::DifferentEnd
                } else {
                    has_start = true;
                    LaneSharing::ExclusiveOrPrimary
                };
                Lane {
                    index: revision_lane,
                    sharing,
                }
            } else if seg_parent == revision {
                // The segment ends at this row's revision.
                if revision_lane < 0 {
                    revision_lane = lane_count;
                    lane_count += 1;
                }
                let sharing = if has_end {
                    secondary_sharing(&mut segs[seg.0 as usize], revision_score)
                } else {
                    has_end = true;
                    segs[seg.0 as usize].secondary_shared_since = i32::MAX;
                    LaneSharing::ExclusiveOrPrimary
                };
                Lane {
                    index: revision_lane,
                    sharing,
                }
            } else {
                // A crossing segment gets its own lane, unless another segment with the same
                // parent (not the one of this row's revision) already has one.
                let mut shared = None;
                if merge {
                    for j in 0..k {
                        let other = self.segments[j];
                        if lanes[j].index != revision_lane
                            && segs[other.0 as usize].parent == seg_parent
                        {
                            shared = Some(lanes[j].index);
                            break;
                        }
                    }
                }
                match shared {
                    Some(index) => Lane {
                        index,
                        sharing: secondary_sharing(&mut segs[seg.0 as usize], revision_score),
                    },
                    None => {
                        segs[seg.0 as usize].secondary_shared_since = i32::MAX;
                        let index = lane_count;
                        lane_count += 1;
                        Lane {
                            index,
                            sharing: LaneSharing::ExclusiveOrPrimary,
                        }
                    }
                }
            };
            lanes.push(lane);
        }

        if revision_lane < 0 {
            revision_lane = lane_count;
            lane_count += 1;
        }

        let mut sorted = Vec::new();
        if self.segments.len() > LINEAR_SEARCH_LIMIT {
            sorted = self
                .segments
                .iter()
                .enumerate()
                .map(|(i, &s)| (s, i as u32))
                .collect();
            sorted.sort_unstable_by_key(|&(s, _)| s.0);
        }

        RowLanes {
            lanes,
            sorted,
            lane_count,
            revision_lane,
            gaps: Vec::new(),
        }
    }

    fn built(&self) -> &RowLanes {
        self.built
            .as_ref()
            .expect("row lanes are built before they are read")
    }

    fn position(&self, seg: SegIdx) -> Option<usize> {
        let built = self.built();
        if built.sorted.is_empty() {
            self.segments.iter().position(|&s| s == seg)
        } else {
            built
                .sorted
                .binary_search_by_key(&seg.0, |&(s, _)| s.0)
                .ok()
                .map(|i| built.sorted[i].1 as usize)
        }
    }

    /// C# `GetCurrentRevisionLane`. The row must be built.
    pub fn current_revision_lane(&self) -> i32 {
        self.built().revision_lane.max(0)
    }

    /// C# `GetLaneCount`. The row must be built.
    pub fn lane_count(&self) -> i32 {
        self.built().lane_count
    }

    /// C# `GetLaneForSegment`. The row must be built.
    pub fn lane_for_segment(&self, seg: SegIdx) -> Lane {
        match self.position(seg) {
            Some(pos) => self.built().lanes[pos],
            None => NO_LANE,
        }
    }

    /// The lane of every segment in row order. The row must be built.
    pub fn lanes(&self) -> &[Lane] {
        &self.built().lanes
    }

    /// C# `MoveLanesRight(fromLane, by)`. The row must be built.
    pub fn move_lanes_right(&mut self, mut from_lane: i32, mut by: i32) {
        while by > 0 {
            self.move_lanes_right_once(from_lane);
            by -= 1;
            from_lane += 1;
        }
    }

    /// C# `MoveLanesRight(fromLane)`: shifts all lanes from `from_lane` up to the next gap by one
    /// to the right, creating a gap at `from_lane`.
    fn move_lanes_right_once(&mut self, from_lane: i32) {
        let b = self
            .built
            .as_mut()
            .expect("row lanes are built before they are moved");
        let next_gap = b
            .gaps
            .iter()
            .copied()
            .filter(|&g| g > from_lane)
            .min()
            .unwrap_or(i32::MAX);

        if b.revision_lane >= from_lane && b.revision_lane < next_gap {
            b.revision_lane += 1;
        }

        let mut any = false;
        for lane in &mut b.lanes {
            if lane.index >= from_lane && lane.index < next_gap {
                lane.index += 1;
                any = true;
            }
        }
        if !any {
            return;
        }

        if !b.gaps.contains(&from_lane) {
            b.gaps.push(from_lane);
        }
        if next_gap < i32::MAX {
            b.gaps.retain(|&g| g != next_gap);
        } else {
            b.lane_count += 1;
        }
    }
}

/// C# local function `SecondarySharing`.
fn secondary_sharing(segment: &mut Segment, revision_score: i32) -> LaneSharing {
    if revision_score > segment.secondary_shared_since {
        return LaneSharing::Entire;
    }
    segment.secondary_shared_since = segment.secondary_shared_since.min(revision_score);
    LaneSharing::DifferentStart
}
