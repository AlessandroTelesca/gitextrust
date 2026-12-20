//! Hover highlighting of a branch (C# `HoverHighlightCalculator`, the graph part).
//!
//! Hovering a ref label highlights the ancestry of the ref (and of its tracked remote / tracking
//! local branch) in the visible rows. The C# class also debounces by 100 ms and works on
//! `IGitRef`; here the caller debounces and describes the ref through [`HoverQuery`].

use std::collections::HashSet;
use std::hash::Hash;

use crate::graph::RevisionGraph;
use crate::model::RevIdx;

/// The visible rows of the grid (C# `VisibleRowRange`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibleRowRange {
    /// First visible row.
    pub from_index: usize,
    /// Number of visible rows.
    pub count: usize,
}

/// What is hovered.
pub struct HoverQuery<'a, Id> {
    /// The row of the hovered ref label.
    pub row: usize,
    /// The visible rows; limits the search.
    pub visible: VisibleRowRange,
    /// Whether to also look for the related ref of the hovered one (its tracked remote or its
    /// tracking local branch). C#:
    /// `ref is NestledVirtualRef r ? !r.TrackingBranchIsGone
    ///  : (ref.IsRemote || (ref.IsHead && !MergeWith.IsNullOrEmpty())) && !hovered_revision_has_group_ref`.
    pub check_other_refs: bool,
    /// Whether the revision has a ref in the hovered ref's branch group (C# `IsInBranchGroup`:
    /// the hovered ref tracks it, it tracks the hovered ref, or it is the same virtual ref).
    pub has_group_ref: &'a dyn Fn(&Id) -> bool,
}

/// The computation was superseded or has nothing to change (C# `OperationCanceledException`):
/// the rows needed are not available, or the result equals the current highlight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// Owns the highlight state (C# `HoverHighlightCalculator`).
#[derive(Debug)]
pub struct HoverHighlight<Id> {
    highlighted: Option<HashSet<Id>>,
    dirty: bool,
}

impl<Id> Default for HoverHighlight<Id> {
    fn default() -> Self {
        HoverHighlight {
            highlighted: None,
            dirty: false,
        }
    }
}

impl<Id: Copy + Eq + Hash> HoverHighlight<Id> {
    /// Creates a calculator with nothing highlighted.
    pub fn new() -> Self {
        Self::default()
    }

    /// The highlighted revisions, `None` if nothing is highlighted. Pass it as
    /// [`crate::PaintOptions::hover_highlighted`].
    pub fn highlighted_ids(&self) -> Option<&HashSet<Id>> {
        self.highlighted.as_ref()
    }

    /// Whether the highlight changed since the last [`consume_is_dirty`](Self::consume_is_dirty).
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Returns the dirty state and resets it.
    pub fn consume_is_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Clears the highlight and marks the state dirty (if something was highlighted).
    pub fn clear(&mut self) {
        if self.highlighted.is_none() {
            return;
        }
        self.highlighted = None;
        self.dirty = true;
    }

    /// C# `Compute`: updates the highlight for `query`, or clears it for `None`.
    ///
    /// Returns `Err(Cancelled)` if the needed rows are not available or the highlight did not
    /// change (the dirty flag is then untouched).
    pub fn compute(
        &mut self,
        graph: &mut RevisionGraph<Id>,
        query: Option<&HoverQuery<'_, Id>>,
    ) -> Result<(), Cancelled> {
        let Some(query) = query else {
            self.clear();
            return Ok(());
        };

        let hovered = graph.rev_for_row(query.row).ok_or(Cancelled)?;
        let visible = query.visible;
        let max_children_above = 50.max(visible.count);
        let mut visible_ids: HashSet<Id> =
            HashSet::with_capacity(max_children_above + 2 * visible.count);
        let mut ancestor_ids: HashSet<Id> = HashSet::new();

        // The visible ids below the current row (and some parents/children); find if a tracked
        // branch is in the set.
        add_id_and_parents(graph, query.row, &mut visible_ids)?;

        let mut below: Option<RevIdx> = None;
        let visible_to = visible.from_index + visible.count; // exclusive
        for row in (query.row + 1)..visible_to {
            let rev = add_id_and_parents(graph, row, &mut visible_ids)?;
            if query.check_other_refs && (query.has_group_ref)(graph.id(rev)) {
                below = Some(rev);
            }
        }

        walk_ancestors(graph, hovered, &mut ancestor_ids, &visible_ids);

        if let Some(below) = below {
            walk_ancestors(graph, below, &mut ancestor_ids, &visible_ids);
        } else if query.check_other_refs {
            // Rows above are only needed for the upward search.
            let search_from = visible.from_index.saturating_sub(max_children_above);
            for row in (search_from..query.row).rev() {
                let rev = add_id_and_parents(graph, row, &mut visible_ids)?;
                if (query.has_group_ref)(graph.id(rev)) {
                    walk_ancestors(graph, rev, &mut ancestor_ids, &visible_ids);
                    break;
                }
            }
        }

        let highlighted = (!ancestor_ids.is_empty()).then_some(ancestor_ids);
        if self.highlighted == highlighted {
            return Err(Cancelled);
        }
        self.highlighted = highlighted;
        self.dirty = true;
        Ok(())
    }
}

/// C# local function `AddIdAndParents`.
///
/// A segment whose child is above the visible area still crosses visible rows and must be
/// highlighted, so the parent end of every segment leaving the row is included.
fn add_id_and_parents<Id: Copy + Eq + Hash>(
    graph: &mut RevisionGraph<Id>,
    row: usize,
    visible_ids: &mut HashSet<Id>,
) -> Result<RevIdx, Cancelled> {
    let rev = graph.rev_for_row(row).ok_or(Cancelled)?;
    visible_ids.insert(*graph.id(rev));
    if let Some(info) = graph.row_info(row) {
        for segment in &info.segments {
            visible_ids.insert(*graph.id(segment.parent));
        }
    }
    Ok(rev)
}

/// C# local function `WalkAncestors`.
fn walk_ancestors<Id: Copy + Eq + Hash>(
    graph: &RevisionGraph<Id>,
    revision: RevIdx,
    result: &mut HashSet<Id>,
    visible_ids: &HashSet<Id>,
) {
    let mut stack = vec![revision];
    let mut visited: HashSet<RevIdx> = HashSet::new();
    while let Some(current) = stack.pop() {
        if !visited.insert(current) {
            continue;
        }
        let id = *graph.id(current);
        // Already in the result from a previous walk: all its ancestors were processed.
        if result.contains(&id) {
            continue;
        }
        // Only revisions in the visible set (nodes, or segment ends crossing the viewport
        // boundary) are stored.
        if visible_ids.contains(&id) {
            result.insert(id);
        }
        stack.extend(graph.parents_of(current));
    }
}
