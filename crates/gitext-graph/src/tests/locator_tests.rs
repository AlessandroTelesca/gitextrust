//! Port of `LaneNodeLocatorTests.cs`. The C# test mocks `IRevisionGraphRow`; here a mock
//! [`LaneRowSource`] plays that role.

use std::collections::HashMap;

use crate::{LaneNode, LaneNodeLocator, LaneRowSource, RevIdx};

/// Revision, node lane and the segments of the row by lane as `(parent, child)`.
type MockRow = (RevIdx, i32, HashMap<i32, Vec<(RevIdx, RevIdx)>>);

#[derive(Default)]
struct MockRows {
    rows: HashMap<usize, MockRow>,
}

impl LaneRowSource for MockRows {
    fn row_revision_lane(&mut self, row: usize) -> Option<(RevIdx, i32)> {
        self.rows.get(&row).map(|(rev, lane, _)| (*rev, *lane))
    }

    fn segments_for_lane(&mut self, row: usize, lane: i32) -> Vec<(RevIdx, RevIdx)> {
        self.rows
            .get(&row)
            .and_then(|(_, _, lanes)| lanes.get(&lane).cloned())
            .unwrap_or_default()
    }
}

/// The node of `SetupLaneRow` (`new RevisionGraphRevision(ObjectId.WorkTreeId, 0)`).
const NODE: RevIdx = RevIdx(100);
/// Stands for the `null` child of the C# test, which a [`crate::RevisionGraph`] segment cannot
/// have: the expected `single_child` is this revision instead of `null`.
const NO_CHILD: RevIdx = RevIdx(101);

/// C# `SetupLaneRow`.
fn setup_lane_row(
    rows: &mut MockRows,
    row: usize,
    lane: i32,
    lane_count: i32,
    node_lane: i32,
    first_segment: Option<(RevIdx, RevIdx)>,
    child: Option<RevIdx>,
) -> RevIdx {
    let node = NODE;
    let mut segments: Vec<(RevIdx, RevIdx)> = first_segment.into_iter().collect();
    if lane != node_lane {
        segments.push((node, child.unwrap_or(NO_CHILD)));
    }
    let mut lanes = HashMap::new();
    if lane < lane_count {
        lanes.insert(lane, segments);
    }
    rows.rows.insert(row, (node, node_lane, lanes));
    node
}

#[test]
fn find_prev_node_should_return_null_if_lane_negative() {
    let mut rows = MockRows::default();
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(0, -1),
        LaneNode::NOT_FOUND
    );
}

#[test]
fn find_prev_node_should_return_null_if_row_index_negative() {
    let mut rows = MockRows::default();
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(-1, 0),
        LaneNode::NOT_FOUND
    );
}

#[test]
fn find_prev_node_should_return_null_if_model_does_not_have_row() {
    let mut rows = MockRows::default();
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 0),
        LaneNode::NOT_FOUND
    );
}

#[test]
fn find_prev_node_should_return_null_if_row_index_exceeds_model_row_count() {
    // It is not up to FindPrevNode() to check this, because the model does not provide a
    // property "Count". Though it returns null in this case.
    find_prev_node_should_return_null_if_model_does_not_have_row();
}

#[test]
fn find_prev_node_should_return_the_node_if_it_is_at_the_node_lane_although_lane_count_is_0() {
    let mut rows = MockRows::default();
    let node = setup_lane_row(&mut rows, 100, 0, 0, 0, None, None);
    // row.GetCurrentRevisionLane() == lane
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 0),
        LaneNode {
            revision: Some(node),
            is_at_node: true,
            single_child: None
        }
    );
}

#[test]
fn find_prev_node_should_return_null_if_lane_exceeds_lane_count_and_lane_is_not_the_node_lane() {
    let mut rows = MockRows::default();
    setup_lane_row(&mut rows, 100, 10, 10, -1, None, None);
    // lane >= lane count
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 10),
        LaneNode::NOT_FOUND
    );
}

#[test]
fn find_prev_node_should_return_null_if_there_is_no_lane_info() {
    let mut rows = MockRows::default();
    setup_lane_row(&mut rows, 100, 3, 4, -1, None, None);
    rows.rows.get_mut(&100).unwrap().2.insert(3, Vec::new());
    // segmentsForLane.Count() <= 0
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 3),
        LaneNode::NOT_FOUND
    );
}

#[test]
fn find_prev_node_should_return_the_parent_node_of_the_single_segment() {
    let mut rows = MockRows::default();
    let lane_node = setup_lane_row(&mut rows, 100, 3, 4, -1, None, None);
    // innermost "return"; C# has a null child here, see NO_CHILD
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 3),
        LaneNode {
            revision: Some(lane_node),
            is_at_node: false,
            single_child: Some(NO_CHILD)
        }
    );
}

#[test]
fn find_prev_node_should_return_the_parent_and_child_nodes_of_the_single_segment() {
    let mut rows = MockRows::default();
    let child_node = RevIdx(7);
    let lane_node = setup_lane_row(&mut rows, 100, 3, 4, -1, None, Some(child_node));
    // innermost "return"
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 3),
        LaneNode {
            revision: Some(lane_node),
            is_at_node: false,
            single_child: Some(child_node)
        }
    );
}

fn two_segments_with_different_parents(rows: &mut MockRows) -> (RevIdx, RevIdx) {
    let parent_node = RevIdx(8);
    let child_node = RevIdx(7);
    setup_lane_row(rows, 100, 3, 4, -1, Some((parent_node, child_node)), None);
    (parent_node, child_node)
}

#[test]
#[cfg(not(debug_assertions))]
fn find_prev_node_should_return_the_parent_node_of_the_first_segment_and_throw_in_debug_build() {
    let mut rows = MockRows::default();
    let (parent_node, child_node) = two_segments_with_different_parents(&mut rows);
    // innermost "return" in RELEASE build
    assert_eq!(
        LaneNodeLocator::new(&mut rows).find_prev_node(100, 3),
        LaneNode {
            revision: Some(parent_node),
            is_at_node: false,
            single_child: Some(child_node)
        }
    );
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(
    expected = "All segments for a lane should have the same parent.\nNot fulfilled for rowIndex 100 lane 3 with 2 segments."
)]
fn find_prev_node_should_return_the_parent_node_of_the_first_segment_and_throw_in_debug_build() {
    // Exception before innermost "return" in DEBUG build.
    let mut rows = MockRows::default();
    two_segments_with_different_parents(&mut rows);
    LaneNodeLocator::new(&mut rows).find_prev_node(100, 3);
}
