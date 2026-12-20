//! Port of `RevisionGraphTests.cs`.

use super::{Spec, ascii_graph, assert_layout, config, snapshot};
use crate::{ObjectId, RevIdx, RevisionGraph};

const LOOK_AHEAD: usize = 20 * 2;

/// A revision of the C# test histories: id and parents.
struct Rev {
    id: u32,
    parents: Vec<u32>,
}

/// C# `Revisions`: see the picture there.
fn revisions() -> Vec<Rev> {
    // commit1 -> commit2 -> (commit3, commit4) -> commit5 -> 1 + LookAhead more -> root
    let mut revs = vec![
        Rev {
            id: 1,
            parents: vec![2],
        },
        Rev {
            id: 2,
            parents: vec![3, 4],
        },
        Rev {
            id: 3,
            parents: vec![5],
        },
        Rev {
            id: 4,
            parents: vec![5],
        },
    ];
    let mut prev = 5u32;
    for i in 0..(1 + LOOK_AHEAD as u32) {
        let curr = 6 + i;
        revs.push(Rev {
            id: prev,
            parents: vec![curr],
        });
        prev = curr;
    }
    revs.push(Rev {
        id: prev,
        parents: vec![],
    });
    revs
}

/// C# `Setup(merge, finishLoading, revisions)`: the first revision is the checkout.
fn setup(merge: bool, finish_loading: bool, revs: Vec<Rev>) -> RevisionGraph<u32> {
    let mut graph = RevisionGraph::new(config(merge, false));
    for rev in revs {
        if graph.count() == 0 {
            graph.set_head_id(Some(rev.id));
        }
        graph.add(rev.id, &rev.parents, false);
    }
    if finish_loading {
        graph.loading_completed();
        let last = graph.count() - 1;
        graph.cache_to(last, last);
    }
    graph
}

fn expected_if(merge: bool, value: usize) -> usize {
    if merge { value } else { 0 }
}

#[test]
fn should_be_able_to_cache_graph_to() {
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        assert_eq!(g.cached_count(), 0, "merge={merge}");
        g.cache_to(4, 2);
        assert_eq!(g.cached_count(), expected_if(merge, 3), "merge={merge}");
        g.cache_to(4, 4);
        assert_eq!(g.cached_count(), expected_if(merge, 5), "merge={merge}");
        g.cache_to(400, 400);
        assert_eq!(g.cached_count(), expected_if(merge, 6), "merge={merge}");
        g.loading_completed();
        assert_eq!(
            g.cached_count(),
            expected_if(merge, 6 + LOOK_AHEAD),
            "merge={merge}"
        );
        g.cache_to(400, 400);
        assert_eq!(g.cached_count(), 6 + LOOK_AHEAD, "merge={merge}");
    }
}

#[test]
fn should_be_able_to_clear() {
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        assert_eq!(g.count(), 6 + LOOK_AHEAD);
        g.clear();
        assert_eq!(g.count(), 0);
    }
}

#[test]
fn should_be_able_to_highlight_branch() {
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        let n = g.count();
        g.cache_to(n, n);
        assert!(g.is_row_relative(0));
        assert!(g.is_row_relative(1));
        assert!(g.is_row_relative(4));
        let id1 = *g.id_for_row(1).unwrap();
        g.highlight_branch(&id1);
        assert!(!g.is_row_relative(0));
        assert!(g.is_row_relative(1));
        assert!(g.is_row_relative(4));
    }
}

#[test]
fn should_be_able_to_get_lane_count() {
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        if !merge {
            g.loading_completed();
        }
        let n = g.count();
        g.cache_to(n, n);
        let counts: Vec<i32> = (0..6).map(|r| g.row_info(r).unwrap().lane_count).collect();
        assert_eq!(counts, [1, 1, 2, 2, 1, 1], "merge={merge}");
    }
}

#[test]
fn should_reorder_in_topo_order() {
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        let n = g.count();
        g.cache_to(n, n);
        assert!(g.validate_topo_order());

        let (commit1, commit2) = (1001u32, 1002u32);
        let row4 = *g.id_for_row(4).unwrap();
        g.add(commit2, &[row4], false); // This commit is now dangling.
        let n = g.count();
        g.cache_to(n, n);
        assert!(g.validate_topo_order());

        g.add(commit1, &[commit2], false); // Add the connecting commit.
        let n = g.count();
        g.cache_to(n, n);
        assert!(g.validate_topo_order());

        // Add a new head: a commit that has the current top node as parent.
        let row0 = *g.id_for_row(0).unwrap();
        g.add(1003, &[row0], false);
        let n = g.count();
        g.cache_to(n, n); // The call to cache fixes the order.
        assert!(g.validate_topo_order());
    }
}

#[test]
fn cache_empty_graph() {
    // https://github.com/gitextensions/gitextensions/issues/6193
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        g.clear();
        g.cache_to(100, 100);
        g.cache_to(100, 100);
    }
}

#[test]
fn detached_single_revision() {
    // https://github.com/gitextensions/gitextensions/issues/6210
    for merge in [false, true] {
        let mut g = setup(merge, false, revisions());
        g.clear();

        // Commit1
        //    |
        //    |       Commit2 (detached)
        //    |
        // Commit3
        let (commit1, commit2, commit3) = (1u32, 2u32, 3u32);
        g.add(commit1, &[commit3], false);
        g.add(commit2, &[], false);
        g.add(commit3, &[], false);
        g.loading_completed();
        let n = g.count();
        g.cache_to(n, n);

        assert_eq!(g.row_info(1).unwrap().revision_lane, 1);

        let names = vec![String::new(); 4];
        let actual = ascii_graph(&mut g, &names);
        let expected = if merge {
            snapshot!("DetachedSingleRevision.merge_true")
        } else {
            snapshot!("DetachedSingleRevision.merge_false")
        };
        assert_layout(&actual, expected, "DetachedSingleRevision");
    }
}

/// Runs one of the two-snapshot tests (`[Values] bool mergeGraphLanesHavingCommonParent`).
fn verify_both(specs: &str, name: &str, false_snapshot: &str, true_snapshot: &str) {
    for merge in [false, true] {
        let spec = Spec::parse(specs);
        let mut g = spec.graph(config(merge, false));
        let actual = ascii_graph(&mut g, &spec.names);
        let expected = if merge { true_snapshot } else { false_snapshot };
        assert_layout(&actual, expected, &format!("{name} merge={merge}"));
    }
}

#[test]
fn segments_are_straightened() {
    verify_both(
        " 1  2:1  3:1  4:1,3  5:4  6:5  7:5,6  8:7,2 ",
        "SegmentsAreStraightened",
        snapshot!("SegmentsAreStraightened.merge_false"),
        snapshot!("SegmentsAreStraightened.merge_true"),
    );
}

#[test]
fn segments_with_commits_are_straightened() {
    verify_both(
        " 1  2:1  3:1  4:1,3  5:2  6:5  7:4  8:4,7  9:8,6 ",
        "SegmentsWithCommitsAreStraightened",
        snapshot!("SegmentsWithCommitsAreStraightened.merge_false"),
        snapshot!("SegmentsWithCommitsAreStraightened.merge_true"),
    );
}

#[test]
fn segments_with_outgoing_secondary_merges_are_not_straightened() {
    verify_both(
        " 1  2:1  3:1  4:1,3  5:2  6:4,5  7:6  8:6,7  9:8,5 ",
        "SegmentsWithOutgoingSecondaryMergesAreNotStraightened",
        snapshot!("SegmentsWithOutgoingSecondaryMergesAreNotStraightened.merge_false"),
        snapshot!("SegmentsWithOutgoingSecondaryMergesAreNotStraightened.merge_true"),
    );
}

#[test]
fn segments_with_incoming_merges_are_straightened() {
    verify_both(
        " 1  2:1  3:1  4:1,3  5:2,4  6:4  7:4,6  8:7,5 ",
        "SegmentsWithIncomingMergesAreStraightened",
        snapshot!("SegmentsWithIncomingMergesAreStraightened.merge_false"),
        snapshot!("SegmentsWithIncomingMergesAreStraightened.merge_true"),
    );
}

#[test]
fn segments_are_straightened_although_this_causes_width_increase() {
    verify_both(
        " 1  2:1  3:1  4:1  5:1,4  6:2  7:2,6  8:5  9:5,8,3,7 ",
        "SegmentsAreStraightenedAlthoughThisCausesWidthIncrease",
        snapshot!("SegmentsAreStraightenedAlthoughThisCausesWidthIncrease.merge_false"),
        snapshot!("SegmentsAreStraightenedAlthoughThisCausesWidthIncrease.merge_true"),
    );
}

#[test]
fn segments_with_outgoing_primary_merges_are_straightened() {
    verify_both(
        " 1  2:1  3:1  6:1  7:1,6  8:3,2  9:7  10:7,9,8 ",
        "SegmentsWithOutgoingPrimaryMergesAreStraightened",
        snapshot!("SegmentsWithOutgoingPrimaryMergesAreStraightened.merge_false"),
        snapshot!("SegmentsWithOutgoingPrimaryMergesAreStraightened.merge_true"),
    );
}

#[test]
fn segments_are_not_straightened_if_this_causes_a_shift_for_primary_segment() {
    // Two segments cross at the 'X'. The one going '/' could be straightened,
    // but then it would shift the parent node causing an unwanted gap.
    verify_both(
        " 1  a:1  b:1  2:1  3:1  4:1  5:4,1  6:3  7:5,6  8:7,2,6  c:8  d:8  e:8  9:8,e,d,c,b,a ",
        "SegmentsAreNotStraightenedIfThisCausesAShiftForPrimarySegment",
        snapshot!("SegmentsAreNotStraightenedIfThisCausesAShiftForPrimarySegment.merge_false"),
        snapshot!("SegmentsAreNotStraightenedIfThisCausesAShiftForPrimarySegment.merge_true"),
    );
}

const GRAPH_WITH_MULTI_LANE_CROSSINGS: &str = "0:C,1,2,3,4,5,6,7,8,9,A,B 1:R 2:R 3:R 4:C 5:C 6:C 7:R 8:C 9:R A:C B:R C:D D:E E:F F:G G:H,K,R H:I,R I:J,R J:R K:R R";

fn verify_top_down(specs: &str, merge: bool, diagonals: bool, expected: &str, what: &str) {
    let spec = Spec::parse_top_down(specs);
    let mut g = spec.graph(config(merge, diagonals));
    let actual = ascii_graph(&mut g, &spec.names);
    assert_layout(&actual, expected, what);
}

#[test]
fn segments_are_not_straightened_over_multi_lane_crossings() {
    // No need to straighten the segments 7:R, 9:R, B:R at rows C to G because shared.
    verify_top_down(
        GRAPH_WITH_MULTI_LANE_CROSSINGS,
        true,
        false,
        snapshot!("SegmentsAreNotStraightenedOverMultiLaneCrossings"),
        "SegmentsAreNotStraightenedOverMultiLaneCrossings",
    );
}

#[test]
fn segments_are_not_straightened_over_multi_lane_crossings_no_merge_graph_lanes_having_common_parent()
 {
    // Do not move the segments 7:R, 9:R, B:R at rows C to G.
    verify_top_down(
        GRAPH_WITH_MULTI_LANE_CROSSINGS,
        false,
        false,
        snapshot!(
            "SegmentsAreNotStraightenedOverMultiLaneCrossings_NoMergeGraphLanesHavingCommonParent"
        ),
        "..._NoMergeGraphLanesHavingCommonParent",
    );
}

#[test]
fn segments_are_not_straightened_over_multi_lane_crossings_no_merge_graph_lanes_having_common_parent_straighten_graph_diagonals()
 {
    // Do not straighten the segments 7:R, 9:R, B:R at rows C to G but create diagonals.
    verify_top_down(
        GRAPH_WITH_MULTI_LANE_CROSSINGS,
        false,
        true,
        snapshot!(
            "SegmentsAreNotStraightenedOverMultiLaneCrossings_NoMergeGraphLanesHavingCommonParent_StraightenGraphDiagonals"
        ),
        "..._StraightenGraphDiagonals",
    );
}

#[test]
fn turn_multi_lane_crossings_into_diagonals() {
    // These specs are listed oldest first (`CreateGraph`, not top-down).
    let cases = [
        (
            "R 5:R 4:R 3:R 2:R,5,4 1:2 0:1,3",
            snapshot!("TurnMultiLaneCrossingsIntoDiagonals.1"),
        ),
        (
            "R 7:R 6:R 5:R 4:R 3:R,7,6,5 2:3 1:2 0:1,4",
            snapshot!("TurnMultiLaneCrossingsIntoDiagonals.2"),
        ),
        (
            "R 8:R 7:R 6:R 5:R 4:R 3:R,8,7,6,5 2:3 1:2 0:1,4",
            snapshot!("TurnMultiLaneCrossingsIntoDiagonals.3"),
        ),
    ];
    for (specs, expected) in cases {
        let spec = Spec::parse(specs);
        let mut g = spec.graph(config(false, true));
        let actual = ascii_graph(&mut g, &spec.names);
        assert_layout(&actual, expected, specs);
    }
}

fn verify_top_down_cases(cases: &[(&str, &str)]) {
    for (specs, expected) in cases {
        verify_top_down(specs, false, true, expected, specs);
    }
}

#[test]
fn unfold_one_lane_shifts_to_diagonals() {
    verify_top_down_cases(&[
        (
            "0:1,4 1:2 2:R,3 3:R 4:R R",
            snapshot!("UnfoldOneLaneShiftsToDiagonals.1"),
        ),
        (
            "0:1,R 1:2,R 2:4,3 3:R 4:5,8 5:6 6:7,R 7:R,R 8:9 9:R R",
            snapshot!("UnfoldOneLaneShiftsToDiagonals.2"),
        ),
        (
            "0:D,1,2,3,4,5,6,B,8,9,7 1:D 2:D 3:E 4:E 5:C 6:C 7:G 8:9 9:A A:B B:C C:F D:R E:F F:R G:H H:R R",
            snapshot!("UnfoldOneLaneShiftsToDiagonals.3"),
        ),
        (
            "0:4 1:3,2 2:6 3:8,B 4:5 5:A,6 6:7 7:8 8:C,R 9:A A:B,R B:R C:R R",
            snapshot!("UnfoldOneLaneShiftsToDiagonals.4"),
        ),
    ]);
}

#[test]
fn do_not_unfold_one_lane_shift_followed_by_diagonal() {
    verify_top_down_cases(&[
        // Do not move the right lane of row 2.
        (
            "0:1,5 1:2   2:R,3 3:R,4 4:R   5:R R",
            snapshot!("DoNotUnfoldOneLaneShiftFollowedByDiagonal.1"),
        ),
        // Do not move the right lanes of row 6.
        (
            "0:1,R 1:2,R 2:4,3 3:R   4:5,R 5:6   6:7   7:8,R 8:9 9:R R",
            snapshot!("DoNotUnfoldOneLaneShiftFollowedByDiagonal.2"),
        ),
        // Do not move the right lanes of row 4.
        (
            "0:1,R 1:2,R 2:4,3 3:R 4:5,8 5:6,R 6:7,R 7:R,R 8:9 9:R R",
            snapshot!("DoNotUnfoldOneLaneShiftFollowedByDiagonal.3"),
        ),
        // Do not move segment 4:8 at row 6 & 5.
        (
            "0:5,1,2,3,4 1:5 2:5 3:6 4:8 5:R 6:7 7:8,B 8:9 9:R,A A:R   B:R     R",
            snapshot!("DoNotUnfoldOneLaneShiftFollowedByDiagonal.4"),
        ),
        // Do not move segment 7:B at row 9.
        (
            "0:5,1,2,3,4 1:5 2:5 3:6 4:8 5:R 6:7 7:8,B 8:9 9:R,A A:R,C B:R C:R R",
            snapshot!("DoNotUnfoldOneLaneShiftFollowedByDiagonal.5"),
        ),
    ]);
}

#[test]
fn join_multi_lane_crossings() {
    verify_top_down_cases(&[
        (
            "0:3,2 1:5 2:5 3:5 4:R 5:R R",
            snapshot!("JoinMultiLaneCrossings.1"),
        ),
        (
            "0:3,2 1:5 2:5 3:5 4:6 5:6 6:7,8 7:R 8:R R",
            snapshot!("JoinMultiLaneCrossings.2"),
        ),
        (
            "0:5,4 1:7 2:6 3:R 4:7 5:7 6:R 7:R R",
            snapshot!("JoinMultiLaneCrossings.3"),
        ),
        (
            "0:R,3 1:2 2:8,7 3:4,5,6 4:R 5:R 6:R 7:8 8:R R",
            snapshot!("JoinMultiLaneCrossings.4"),
        ),
    ]);
}

#[test]
fn do_not_join_multi_lane_crossings() {
    verify_top_down_cases(&[
        (
            "0:6 1:6 2:6 3:6 4:R 5:7 6:R 7:R R",
            snapshot!("DoNotJoinMultiLaneCrossings.1"),
        ),
        (
            "0:1,4,R 1:2,R 2:3,R 3:R 4:R R",
            snapshot!("DoNotJoinMultiLaneCrossings.2"),
        ),
    ]);
}

#[test]
fn move_visible_and_invisible_lanes_right() {
    for move_first_lane in [false, true] {
        // Revisions: MaxLanes + 10 lane commits with the base commit as parent, then the base.
        let lane_count = crate::MAX_LANES as u32 + 10;
        let base = 1000u32;
        let mut revs: Vec<Rev> = (0..lane_count)
            .map(|lane| Rev {
                id: lane,
                parents: vec![base],
            })
            .collect();
        revs.push(Rev {
            id: base,
            parents: vec![],
        });
        let mut g = setup(false, true, revs);

        for lane in 0..lane_count {
            let row_index = g.try_get_row_index(&lane).expect("lane commit has a row");
            let initial_lane_count = lane as i32 + 1;
            assert_eq!(
                g.row_info(row_index).unwrap().lane_count,
                initial_lane_count
            );
            assert!(g.move_lanes_right(row_index, if move_first_lane { 0 } else { lane as i32 }));
            assert_eq!(
                g.row_info(row_index).unwrap().lane_count,
                initial_lane_count + 1
            );
        }

        let names: Vec<String> = (0..=base)
            .map(|id| {
                if id == base {
                    "B".to_owned()
                } else {
                    format!("{}", id % 10)
                }
            })
            .collect();
        let actual = ascii_graph(&mut g, &names);
        let expected = if move_first_lane {
            snapshot!("MoveVisibleAndInvisibleLanesRight.move_first_true")
        } else {
            snapshot!("MoveVisibleAndInvisibleLanesRight.move_first_false")
        };
        assert_layout(&actual, expected, "MoveVisibleAndInvisibleLanesRight");
    }
}

// Silence unused warnings for helpers that only some cfgs use.
#[allow(dead_code)]
fn _types(_: RevIdx, _: ObjectId) {}
