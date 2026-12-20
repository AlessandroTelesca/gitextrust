//! The arena the graph lives in: revisions, segments and lane infos, addressed by index.
//!
//! C# links `RevisionGraphRevision`, `RevisionGraphSegment` and `LaneInfo` objects by reference.
//! Here they are plain structs in `Vec`s owned by [`Core`] and refer to each other by index, which
//! keeps the graph `Send`, cheap to clone nothing, and free of `Rc`/locks.

use crate::config::GraphConfig;
use crate::row::Row;

/// Handle of a revision (node) inside one [`crate::RevisionGraph`].
///
/// Cheap `Copy` index. Only valid for the graph that returned it, until that graph is cleared.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct RevIdx(pub(crate) u32);

impl RevIdx {
    /// The raw index (insertion order of the revision into the graph, parents included).
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct SegIdx(pub(crate) u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct LaneInfoIdx(pub(crate) u32);

/// C# `RevisionGraphRevision` without the `GitRevision` payload and the id (kept by the wrapper).
#[derive(Debug)]
pub(crate) struct Rev {
    /// Orders revisions topologically; see `RevisionGraphRevision.Score`.
    pub score: i32,
    pub is_relative: bool,
    /// Seed for the lane colour choice (C# `ObjectId.GetHashCode()`).
    pub color_seed: i32,
    /// The revision has refs (the node is drawn as a square).
    pub has_refs: bool,
    /// `false` while the revision is only known as the parent of another revision
    /// (C# `_incompleteRevisionByObjectId`).
    pub complete: bool,
    /// Segments to the parents, in parent order (C# `_startSegments`; `ParentCount` is its length).
    pub start_segments: Vec<SegIdx>,
    /// Children in the order they were added (C# stores them as a stack, i.e. reversed;
    /// `Children.Last()` is `children[0]`).
    pub children: Vec<RevIdx>,
}

/// C# `RevisionGraphSegment`: the connection between a child and a parent revision.
#[derive(Debug)]
pub(crate) struct Segment {
    pub parent: RevIdx,
    pub child: RevIdx,
    pub lane_info: Option<LaneInfoIdx>,
    /// C# `IsSecondarySharedLaneAtLeastSinceScore`.
    pub secondary_shared_since: i32,
}

/// C# `LaneInfo`: the colour (slot) of a lane and where it started.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LaneInfo {
    pub color: u32,
    pub start_revision: RevIdx,
}

/// Everything except the id <-> revision mapping: C# `RevisionGraph` state.
#[derive(Debug)]
pub(crate) struct Core {
    pub config: GraphConfig,
    pub revs: Vec<Rev>,
    pub segs: Vec<Segment>,
    pub lane_infos: Vec<LaneInfo>,
    /// C# `_orderedRowCache`.
    pub rows: Vec<Row>,
    /// Complete revisions in the order they became complete (C# `_revisionByObjectId.Values`).
    pub complete: Vec<RevIdx>,
    /// C# `_orderedNodesCache`: revisions ordered by score.
    pub ordered_nodes: Vec<RevIdx>,
    /// C# `_orderedNodesCacheInvalid`.
    pub nodes_invalid: bool,
    /// Revisions that became complete since `ordered_nodes` was last extended.
    pub pending: Vec<RevIdx>,
    /// C# `_orderedRowCacheInvalidFromScore`.
    pub row_cache_invalid_from_score: i32,
    pub loading_completed: bool,
    /// C# `_maxScore`.
    pub max_score: i32,
    /// C# `Count`.
    pub count: usize,
}

impl Core {
    pub fn new(config: GraphConfig) -> Core {
        Core {
            config,
            revs: Vec::new(),
            segs: Vec::new(),
            lane_infos: Vec::new(),
            rows: Vec::new(),
            complete: Vec::new(),
            ordered_nodes: Vec::new(),
            nodes_invalid: true,
            pending: Vec::new(),
            row_cache_invalid_from_score: i32::MAX,
            loading_completed: false,
            max_score: 0,
            count: 0,
        }
    }

    /// C# `Clear()`, keeping the configuration.
    pub fn clear(&mut self) {
        self.loading_completed = false;
        self.max_score = 0;
        self.count = 0;
        self.revs.clear();
        self.segs.clear();
        self.lane_infos.clear();
        self.rows.clear();
        self.complete.clear();
        self.ordered_nodes.clear();
        self.pending.clear();
        self.nodes_invalid = true;
        self.row_cache_invalid_from_score = i32::MAX;
    }

    pub fn new_rev(&mut self, score: i32, color_seed: i32, has_refs: bool) -> RevIdx {
        let idx = RevIdx(self.revs.len() as u32);
        self.revs.push(Rev {
            score,
            is_relative: false,
            color_seed,
            has_refs,
            complete: false,
            start_segments: Vec::new(),
            children: Vec::new(),
        });
        idx
    }

    #[inline]
    pub fn rev(&self, r: RevIdx) -> &Rev {
        &self.revs[r.0 as usize]
    }

    #[inline]
    pub fn rev_mut(&mut self, r: RevIdx) -> &mut Rev {
        &mut self.revs[r.0 as usize]
    }

    #[inline]
    pub fn seg(&self, s: SegIdx) -> &Segment {
        &self.segs[s.0 as usize]
    }

    #[inline]
    pub fn seg_mut(&mut self, s: SegIdx) -> &mut Segment {
        &mut self.segs[s.0 as usize]
    }

    /// Parents of `r` in parent order (C# `RevisionGraphRevision.Parents`).
    pub fn parents(&self, r: RevIdx) -> impl Iterator<Item = RevIdx> + '_ {
        self.rev(r)
            .start_segments
            .iter()
            .map(|&s| self.seg(s).parent)
    }

    /// C# `RevisionGraphRevision.AddParent`.
    pub fn add_parent(&mut self, child: RevIdx, parent: RevIdx) {
        debug_assert!(
            self.rev(parent).score > self.rev(child).score,
            "Parent score must be higher than for the child."
        );
        if self.rev(child).is_relative {
            self.make_relative(parent);
        }
        self.rev_mut(parent).children.push(child);
        let seg = SegIdx(self.segs.len() as u32);
        self.segs.push(Segment {
            parent,
            child,
            lane_info: None,
            secondary_shared_since: i32::MAX,
        });
        self.rev_mut(child).start_segments.push(seg);
    }

    /// C# `RevisionGraphRevision.MakeRelative`: marks the revision and all its ancestors.
    pub fn make_relative(&mut self, start: RevIdx) {
        if self.rev(start).is_relative {
            return;
        }
        let mut stack = vec![start];
        while let Some(r) = stack.pop() {
            self.rev_mut(r).is_relative = true;
            for k in 0..self.rev(r).start_segments.len() {
                let parent = self.seg(self.rev(r).start_segments[k]).parent;
                if !self.rev(parent).is_relative {
                    stack.push(parent);
                }
            }
        }
    }

    /// C# `RevisionGraphRevision.EnsureScoreIsAbove`. Returns the resulting maximum score.
    ///
    /// `min_old_score` is lowered to the lowest score any revision had before it was changed,
    /// so the caller can invalidate caches that contain such a revision (the C# code relies on
    /// rebuilding the ordered node cache from scratch instead).
    pub fn ensure_score_is_above(
        &mut self,
        start: RevIdx,
        minimal_score: i32,
        min_old_score: &mut i32,
    ) -> i32 {
        let current = self.rev(start).score;
        if minimal_score <= current {
            return current;
        }
        *min_old_score = (*min_old_score).min(current);
        self.rev_mut(start).score = minimal_score;
        if self.rev(start).start_segments.is_empty() {
            return minimal_score;
        }

        let mut max_score = minimal_score;
        let mut stack = vec![start];
        while let Some(r) = stack.pop() {
            let mut previous: Option<RevIdx> = None;
            for k in 0..self.rev(r).start_segments.len() {
                let parent = self.seg(self.rev(r).start_segments[k]).parent;
                let r_score = self.rev(r).score;
                let parent_score = self.rev(parent).score;
                if parent_score > r_score {
                    continue;
                }
                *min_old_score = (*min_old_score).min(parent_score);
                let new_score = r_score.wrapping_add(1);
                self.rev_mut(parent).score = new_score;
                max_score = max_score.max(new_score);

                // Queue the parent with the more complex history (more parents) first by
                // comparing with the previous sibling only.
                match previous {
                    None => previous = Some(parent),
                    Some(prev) => {
                        if self.rev(prev).start_segments.len()
                            >= self.rev(parent).start_segments.len()
                        {
                            stack.push(prev);
                            previous = Some(parent);
                        } else {
                            stack.push(parent);
                        }
                    }
                }
            }
            if let Some(p) = previous {
                stack.push(p);
            }
        }
        max_score
    }

    /// Picks the lane colour slot (C# `LaneInfo.GetColor` + `RevisionGraphLaneColor.GetColorForLane`).
    fn pick_color(
        &self,
        mut seed: i32,
        left: Option<SegIdx>,
        right: Option<SegIdx>,
        derived_from: Option<u32>,
    ) -> u32 {
        let count = self.config.color_count();
        let color_of = |s: Option<SegIdx>| -> Option<u32> {
            s.and_then(|s| self.seg(s).lane_info)
                .map(|li| self.lane_infos[li.0 as usize].color)
        };
        let left_color = color_of(left);
        let right_color = color_of(right);
        loop {
            let color = seed.unsigned_abs() % count;
            if Some(color) != left_color
                && Some(color) != right_color
                && Some(color) != derived_from
            {
                return color;
            }
            seed = seed.wrapping_add(1);
        }
    }

    /// C# `new LaneInfo(startSegment, segmentToTheLeft, segmentToTheRight)`.
    pub fn new_lane_info(
        &mut self,
        start: SegIdx,
        left: Option<SegIdx>,
        right: Option<SegIdx>,
    ) -> LaneInfoIdx {
        let (child, parent) = (self.seg(start).child, self.seg(start).parent);
        let seed = self.rev(child).color_seed ^ self.rev(parent).color_seed;
        let color = self.pick_color(seed, left, right, None);
        self.push_lane_info(LaneInfo {
            color,
            start_revision: child,
        })
    }

    /// C# `new LaneInfo(startSegment, left, right, derivedFrom)`.
    pub fn new_derived_lane_info(
        &mut self,
        start: SegIdx,
        left: Option<SegIdx>,
        right: Option<SegIdx>,
        derived_from: LaneInfoIdx,
    ) -> LaneInfoIdx {
        let parent = self.seg(start).parent;
        let derived_color = self.lane_infos[derived_from.0 as usize].color;
        let color = self.pick_color(
            self.rev(parent).color_seed,
            left,
            right,
            Some(derived_color),
        );
        self.push_lane_info(LaneInfo {
            color,
            start_revision: parent,
        })
    }

    fn push_lane_info(&mut self, info: LaneInfo) -> LaneInfoIdx {
        let idx = LaneInfoIdx(self.lane_infos.len() as u32);
        self.lane_infos.push(info);
        idx
    }

    /// C# `LaneInfo.StartScore`.
    pub fn lane_info_start_score(&self, li: LaneInfoIdx) -> i32 {
        self.rev(self.lane_infos[li.0 as usize].start_revision)
            .score
    }
}
