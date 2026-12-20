//! The public graph type (C# `RevisionGraph`).

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::config::GraphConfig;
use crate::model::{Core, RevIdx};
use crate::row::Lane;

/// One segment (parent link) of a row, with its lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowSegment {
    /// Identifies the segment (the link of one child to one parent). The same segment has the
    /// same id in all rows it passes, use it to follow a segment from row to row.
    pub id: u32,
    /// The child revision (the upper end of the segment).
    pub child: RevIdx,
    /// The parent revision (the lower end of the segment).
    pub parent: RevIdx,
    /// The lane the segment occupies in this row.
    pub lane: Lane,
    /// Colour slot of the segment's lane, `None` for segments without lane info (revisions
    /// without parents and children, e.g. when filtering).
    pub color: Option<u32>,
}

/// The layout of one row (C# `IRevisionGraphRow`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowInfo {
    /// The revision shown in this row.
    pub revision: RevIdx,
    /// The lane of the revision's node (C# `GetCurrentRevisionLane`).
    pub revision_lane: i32,
    /// Number of lanes needed to draw the row (C# `GetLaneCount`); use it for the column width.
    pub lane_count: i32,
    /// All segments passing through, ending in or starting at this row, in C# order
    /// (`RevisionGraphRow.Segments`).
    pub segments: Vec<RowSegment>,
}

/// An incrementally built revision graph with lazily computed lane layout.
///
/// This is the port of C# `RevisionGraph`. Revisions are [`add`](Self::add)ed in the order the
/// log produces them (git default order, topo order or anything else: a parent may arrive before
/// its child, scores are corrected as C# does). Rows are computed on demand with
/// [`cache_to`](Self::cache_to) and read with [`row_info`](Self::row_info) or
/// [`paint_row`](Self::paint_row).
///
/// # Threading
///
/// The type is a plain `&mut` API without locks. Either own it on one thread, or put it behind a
/// `Mutex` and lock it for the duration of one `add` batch / one `cache_to` + row query. Reading
/// rows needs `&mut self` because lane assignment is computed lazily.
///
/// `Id` is any cheap `Copy + Eq + Hash` revision id.
#[derive(Debug)]
pub struct RevisionGraph<Id> {
    pub(crate) core: Core,
    pub(crate) ids: Vec<Id>,
    by_id: HashMap<Id, RevIdx>,
    head_id: Option<Id>,
    only_first_parent: bool,
}

impl<Id: Copy + Eq + Hash> Default for RevisionGraph<Id> {
    fn default() -> Self {
        Self::new(GraphConfig::default())
    }
}

fn color_seed<Id: Hash>(id: &Id) -> i32 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish() as i32
}

impl<Id: Copy + Eq + Hash> RevisionGraph<Id> {
    /// Creates an empty graph.
    pub fn new(config: GraphConfig) -> Self {
        RevisionGraph {
            core: Core::new(config),
            ids: Vec::new(),
            by_id: HashMap::new(),
            head_id: None,
            only_first_parent: false,
        }
    }

    /// The layout configuration.
    pub fn config(&self) -> &GraphConfig {
        &self.core.config
    }

    /// Replaces the configuration and discards all computed rows and lane colours (revisions and
    /// their links are kept).
    pub fn set_config(&mut self, config: GraphConfig) {
        self.core.config = config;
        self.core.rows.clear();
        self.core.lane_infos.clear();
        for seg in &mut self.core.segs {
            seg.lane_info = None;
            seg.secondary_shared_since = i32::MAX;
        }
        self.core.row_cache_invalid_from_score = i32::MAX;
    }

    /// C# `Clear()`: removes all revisions. Keeps the configuration, head id and
    /// `only_first_parent`.
    pub fn clear(&mut self) {
        self.core.clear();
        self.ids.clear();
        self.by_id.clear();
    }

    /// C# `LoadingCompleted()`: call when the log stream is finished. Rows near the end are only
    /// final (and [`cached_count`](Self::cached_count) only counts them) after this.
    pub fn loading_completed(&mut self) {
        self.core.loading_completed = true;
    }

    /// Number of (complete) revisions added (C# `Count`).
    pub fn count(&self) -> usize {
        self.core.count
    }

    /// Sets the checked out revision (C# `HeadId`); revisions added later with this id (and their
    /// ancestors) are relative. Set it before adding revisions.
    pub fn set_head_id(&mut self, head: Option<Id>) {
        self.head_id = head;
    }

    /// The checked out revision.
    pub fn head_id(&self) -> Option<&Id> {
        self.head_id.as_ref()
    }

    /// C# `OnlyFirstParent`: only link the first parent of each revision (for `git log
    /// --first-parent`). Set it before adding revisions.
    pub fn set_only_first_parent(&mut self, only_first_parent: bool) {
        self.only_first_parent = only_first_parent;
    }

    /// Whether the revision has been added (parents that were only seen as parent do not count).
    pub fn contains(&self, id: &Id) -> bool {
        self.by_id
            .get(id)
            .is_some_and(|&r| self.core.rev(r).complete)
    }

    /// The handle of an added revision.
    pub fn rev_idx(&self, id: &Id) -> Option<RevIdx> {
        self.by_id
            .get(id)
            .copied()
            .filter(|&r| self.core.rev(r).complete)
    }

    /// The id of a revision handle.
    pub fn id(&self, rev: RevIdx) -> &Id {
        &self.ids[rev.index()]
    }

    /// The parents of a revision that are linked in the graph, in parent order.
    pub fn parents_of(&self, rev: RevIdx) -> Vec<RevIdx> {
        self.core.parents(rev).collect()
    }

    /// The children of a revision, in the order they were added. (C# stores them reversed:
    /// `Children.Last()` is the first element here.)
    pub fn children_of(&self, rev: RevIdx) -> &[RevIdx] {
        &self.core.rev(rev).children
    }

    /// Whether the revision is relative to the highlighted revision (C# `IsRelative`).
    pub fn is_relative(&self, rev: RevIdx) -> bool {
        self.core.rev(rev).is_relative
    }

    /// Whether the revision has refs (the node is drawn as a square).
    pub fn has_refs(&self, rev: RevIdx) -> bool {
        self.core.rev(rev).has_refs
    }

    /// The score that orders revisions (C# `Score`).
    pub fn score(&self, rev: RevIdx) -> i32 {
        self.core.rev(rev).score
    }

    fn new_node(&mut self, id: Id, score: i32, has_refs: bool, complete: bool) -> RevIdx {
        let idx = self.core.new_rev(score, color_seed(&id), has_refs);
        self.core.rev_mut(idx).complete = complete;
        self.ids.push(id);
        self.by_id.insert(id, idx);
        idx
    }

    fn make_complete(&mut self, rev: RevIdx) {
        self.core.rev_mut(rev).complete = true;
        self.core.complete.push(rev);
        self.core.pending.push(rev);
        self.core.count += 1;
    }

    /// C# `Add`: adds one revision from the log, with its segments to its parents.
    ///
    /// `parents` are the parent ids in order; they may not have been added yet (and may never
    /// be, if the log is limited). `has_refs` says whether the revision has refs (square node).
    /// Adding an id twice is ignored.
    ///
    /// Returns whether the row cache was invalidated (the revisions arrived out of order); the
    /// caller then has to re-query the visible rows.
    pub fn add(&mut self, id: Id, parents: &[Id], has_refs: bool) -> bool {
        let mut min_existing_score;
        let rev = match self.by_id.get(&id).copied() {
            Some(r) if self.core.rev(r).complete => return false,
            Some(r) => {
                // Seen as a parent before: now found in the log. Increase the score to keep the
                // order intact.
                // (C# starts `minExistingScore` at the old preliminary score here, which makes
                // nearly every completion invalidate the caches although the revision was not
                // in them; its new score is above all cached ones.)
                self.core.max_score = self.core.max_score.wrapping_add(1);
                self.core.rev_mut(r).score = self.core.max_score;
                min_existing_score = self.core.max_score;
                self.core.rev_mut(r).has_refs = has_refs;
                r
            }
            None => {
                // Not seen before: probably a root of a new branch, or not in topo order.
                self.core.max_score = self.core.max_score.wrapping_add(1);
                let score = self.core.max_score;
                min_existing_score = score;
                self.new_node(id, score, has_refs, false)
            }
        };
        if self.head_id == Some(id) {
            self.core.rev_mut(rev).is_relative = true;
        }

        let mut min_changed_score = i32::MAX;
        for parent_id in parents {
            let parent = match self.by_id.get(parent_id).copied() {
                Some(p) if !self.core.rev(p).complete => {
                    // Seen as a parent before, not in the grid (likely a separate branch). Set a
                    // new preliminary score; updated when seen in the log.
                    self.core.max_score = self.core.max_score.wrapping_add(1);
                    self.core.rev_mut(p).score = self.core.max_score;
                    p
                }
                Some(p) => {
                    // Already in the grid: this revision is out of order, which should be
                    // uncommon. Caches must be invalidated (including possible parents).
                    min_existing_score = min_existing_score.min(self.core.rev(p).score);
                    self.core.max_score = self.core.max_score.wrapping_add(1);
                    let minimal = self.core.max_score;
                    self.core.max_score =
                        self.core
                            .ensure_score_is_above(p, minimal, &mut min_changed_score);
                    p
                }
                None => {
                    // The common path: a parent not seen before. Create a partial revision.
                    self.core.max_score = self.core.max_score.wrapping_add(1);
                    let score = self.core.max_score;
                    self.new_node(*parent_id, score, false, false)
                }
            };

            self.core.add_parent(rev, parent);

            if self.only_first_parent {
                break;
            }
        }

        self.make_complete(rev);
        self.core
            .mark_cache_invalid_if_needed(min_existing_score.min(min_changed_score))
    }

    /// C# `Insert`: inserts the working tree and index pseudo revisions before the first of
    /// `parents` that is already in the graph (lowering the scores of the earlier revisions
    /// to make room), or before everything if none is.
    ///
    /// Returns whether the row cache was invalidated.
    pub fn insert(&mut self, work_tree: (Id, bool), index: (Id, bool), parents: &[Id]) -> bool {
        debug_assert!(
            !self.contains(&work_tree.0),
            "worktree revision already added"
        );
        debug_assert!(!self.contains(&index.0), "index revision already added");

        // Where to insert the revision, negative is before existing in the graph.
        let mut insert_score = i32::MIN;
        for parent_id in parents {
            if let Some(parent) = self.rev_idx(parent_id) {
                // Insert before this ancestor.
                const INSERT_RANGE: i32 = 2;
                let limit_score = self.core.rev(parent).score;
                insert_score = limit_score.wrapping_sub(INSERT_RANGE);
                for k in 0..self.core.complete.len() {
                    let r = self.core.complete[k];
                    if self.core.rev(r).score < limit_score {
                        // Lower existing scores to reserve the inserted range.
                        let s = self.core.rev(r).score.wrapping_sub(INSERT_RANGE);
                        self.core.rev_mut(r).score = s;
                    }
                }
                break;
            }
        }

        let work_tree_rev = self.new_node(work_tree.0, insert_score, work_tree.1, false);
        insert_score = insert_score.wrapping_add(1);
        let index_rev = self.new_node(index.0, insert_score, index.1, false);
        self.core.add_parent(work_tree_rev, index_rev);
        // C# adds both to the dictionary of complete revisions in this order.
        self.make_complete(work_tree_rev);
        self.make_complete(index_rev);
        let work_tree_score = self.core.rev(work_tree_rev).score;
        self.core.mark_cache_invalid_if_needed(work_tree_score)
    }

    /// C# `HighlightBranch`: marks only `id` and its ancestors as relative.
    pub fn highlight_branch(&mut self, id: &Id) {
        for k in 0..self.core.complete.len() {
            let r = self.core.complete[k];
            self.core.rev_mut(r).is_relative = false;
        }
        if let Some(r) = self.rev_idx(id) {
            self.core.make_relative(r);
        }
    }

    /// C# `CacheTo`: makes sure the revisions up to row `current_row_index` are ordered and the
    /// rows up to `last_to_cache_row_index` (plus the look-ahead needed for straightening) are
    /// built.
    ///
    /// Call this with the last visible row (twice the same value is fine). Building is
    /// incremental: only rows not built before are computed, so for a huge jump build in chunks
    /// (`last_to_cache_row_index` below the target) to keep a frame short. While loading is not
    /// completed the last rows (see [`cached_count`](Self::cached_count)) are not yet available.
    pub fn cache_to(&mut self, current_row_index: usize, last_to_cache_row_index: usize) {
        self.core
            .cache_to(current_row_index, last_to_cache_row_index);
    }

    /// C# `GetCachedCount`: the number of rows from the top that are final and can be shown.
    /// While loading, this is `cache_to` progress minus the look-ahead; after
    /// [`loading_completed`](Self::loading_completed) and a full `cache_to`, it is `count()`.
    pub fn cached_count(&mut self) -> usize {
        self.core.cached_count()
    }

    /// C# `GetNodeForRow`: the id of the revision shown in `row`.
    pub fn id_for_row(&mut self, row: usize) -> Option<&Id> {
        self.core.build_ordered_nodes_cache(row);
        let rev = *self.core.ordered_nodes.get(row)?;
        Some(&self.ids[rev.index()])
    }

    /// The revision handle shown in `row`.
    pub fn rev_for_row(&mut self, row: usize) -> Option<RevIdx> {
        self.core.build_ordered_nodes_cache(row);
        self.core.ordered_nodes.get(row).copied()
    }

    /// C# `TryGetRowIndex`: the row of a revision.
    pub fn try_get_row_index(&mut self, id: &Id) -> Option<usize> {
        let rev = self.rev_idx(id)?;
        if !self.core.loading_completed {
            // Try to use the existing ordered node cache, to avoid rebuilding it if not needed.
            self.core.build_ordered_nodes_cache(0);
            if let Some(i) = self.core.ordered_nodes.iter().position(|&r| r == rev) {
                return Some(i);
            }
        }
        self.core.build_ordered_nodes_cache(usize::MAX);
        self.core.ordered_nodes.iter().position(|&r| r == rev)
    }

    /// C# `IsRowRelative`.
    pub fn is_row_relative(&mut self, row: usize) -> bool {
        self.rev_for_row(row)
            .is_some_and(|r| self.core.rev(r).is_relative)
    }

    /// Whether the layout of `row` is available (C# `GetSegmentsForRow` returning non-null).
    pub fn row_available(&mut self, row: usize) -> bool {
        self.core.build_ordered_nodes_cache(row);
        !self.core.is_row_cache_dirty() && row < self.core.rows.len()
    }

    /// C# `GetSegmentsForRow`: the layout of a row, or `None` if it has not been built (call
    /// [`cache_to`](Self::cache_to) first) or the row cache is stale.
    pub fn row_info(&mut self, row: usize) -> Option<RowInfo> {
        if !self.row_available(row) {
            return None;
        }
        self.core.ensure_built(row);
        let r = &self.core.rows[row];
        let segments = r
            .segments
            .iter()
            .zip(r.lanes())
            .map(|(&s, &lane)| {
                let seg = self.core.seg(s);
                RowSegment {
                    id: s.0,
                    child: seg.child,
                    parent: seg.parent,
                    lane,
                    color: seg
                        .lane_info
                        .map(|li| self.core.lane_infos[li.0 as usize].color),
                }
            })
            .collect();
        Some(RowInfo {
            revision: r.revision,
            revision_lane: r.current_revision_lane(),
            lane_count: r.lane_count(),
            segments,
        })
    }

    /// C# `RevisionGraphRow.MoveLanesRight(fromLane)`: shifts the lanes of `row` from `from_lane`
    /// one to the right (used by straightening; exposed for tests and experiments).
    /// Returns `false` if the row is not available.
    pub fn move_lanes_right(&mut self, row: usize, from_lane: i32) -> bool {
        if !self.row_available(row) {
            return false;
        }
        self.core.move_lanes_right(row, from_lane, 1);
        true
    }

    /// C# `TestAccessor.ValidateTopoOrder`: checks by brute force that every parent has a higher
    /// score than its children.
    pub fn validate_topo_order(&self) -> bool {
        self.core.complete.iter().all(|&r| {
            let score = self.core.rev(r).score;
            self.core.parents(r).all(|p| self.core.rev(p).score > score)
                && self
                    .core
                    .rev(r)
                    .children
                    .iter()
                    .all(|&c| self.core.rev(c).score < score)
        })
    }
}

#[cfg(test)]
impl<Id: Copy + Eq + Hash> RevisionGraph<Id> {
    /// C# `new RevisionGraphRevision(id, guessScore)`: a standalone node, not part of the order.
    pub(crate) fn test_new_node(&mut self, id: Id, score: i32) -> RevIdx {
        self.new_node(id, score, false, true)
    }

    /// C# `RevisionGraphRevision.TestAccessor.AddParent`.
    pub(crate) fn test_add_parent_ensuring_score(&mut self, child: RevIdx, parent: RevIdx) {
        let minimal = self.core.rev(child).score + 1;
        let mut ignored = i32::MAX;
        self.core
            .ensure_score_is_above(parent, minimal, &mut ignored);
        self.core.add_parent(child, parent);
    }

    /// C# `RevisionGraphRevision.AddParent`.
    pub(crate) fn test_add_parent(&mut self, child: RevIdx, parent: RevIdx) {
        self.core.add_parent(child, parent);
    }
}
