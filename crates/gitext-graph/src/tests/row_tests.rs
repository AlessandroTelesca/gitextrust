//! Port of `RevisionGraphRowTests.cs`.

use crate::config::GraphConfig;
use crate::model::{Core, RevIdx, SegIdx, Segment};
use crate::row::Row;

struct Fixture {
    core: Core,
    /// `_segment`, `_segment1`, `_segment2`.
    segments: [SegIdx; 3],
    /// `_segment.Child`, the revision of the row.
    revision: RevIdx,
}

fn fixture() -> Fixture {
    let mut core = Core::new(GraphConfig::default());
    let mut segments = Vec::new();
    let mut revision = None;
    for n in 0..3 {
        let parent = core.new_rev(0, 0, false);
        let child = core.new_rev(0, 0, false);
        if n == 0 {
            revision = Some(child);
        }
        let idx = SegIdx(core.segs.len() as u32);
        core.segs.push(Segment {
            parent,
            child,
            lane_info: None,
            secondary_shared_since: i32::MAX,
        });
        segments.push(idx);
    }
    Fixture {
        core,
        segments: [segments[0], segments[1], segments[2]],
        revision: revision.unwrap(),
    }
}

/// `new RevisionGraphRow(_segment.Child, segments, mergeGraphLanesHavingCommonParent: true)`
/// with the lanes built.
fn row(f: &mut Fixture, segments: &[SegIdx]) -> Row {
    let mut row = Row::new(f.revision, segments.to_vec());
    row.ensure_built(0, &mut f.core.segs, true);
    row
}

#[test]
fn move_lanes_right_should_do_nothing_if_empty() {
    for from_lane in [-1, 0, 1] {
        let mut f = fixture();
        let mut row = row(&mut f, &[]);
        assert_eq!(row.lane_count(), 1);

        row.move_lanes_right(from_lane, 1);

        assert_eq!(row.lane_count(), 1, "fromLane={from_lane}");
        assert!(row.segments.is_empty());
    }
}

#[test]
fn move_lanes_right_should_move_single_segment() {
    for (from_lane, expected_lane) in [(-1, 1), (0, 1), (1, 0), (2, 0)] {
        let mut f = fixture();
        let segments = [f.segments[0]];
        let mut row = row(&mut f, &segments);
        assert_eq!(row.lane_count(), segments.len() as i32);

        row.move_lanes_right(from_lane, 1);

        let expected_count = if from_lane >= segments.len() as i32 {
            segments.len() as i32
        } else {
            segments.len() as i32 + 1
        };
        assert_eq!(row.lane_count(), expected_count, "fromLane={from_lane}");
        assert_eq!(
            row.lane_for_segment(segments[0]).index,
            expected_lane,
            "fromLane={from_lane}"
        );
    }
}

#[test]
fn move_lanes_right_should_move_segments() {
    let cases = [
        (-1, 1, 2, 3),
        (0, 1, 2, 3),
        (1, 0, 2, 3),
        (2, 0, 1, 3),
        (3, 0, 1, 2),
        (4, 0, 1, 2),
    ];
    for (from_lane, expected_lane, expected_lane1, expected_lane2) in cases {
        let mut f = fixture();
        let segments = f.segments;
        let mut row = row(&mut f, &segments);
        assert_eq!(row.lane_count(), 3);

        row.move_lanes_right(from_lane, 1);

        let expected_count = if from_lane >= 3 { 3 } else { 4 };
        assert_eq!(row.lane_count(), expected_count, "fromLane={from_lane}");
        assert_eq!(
            row.lane_for_segment(segments[0]).index,
            expected_lane,
            "fromLane={from_lane}"
        );
        assert_eq!(
            row.lane_for_segment(segments[1]).index,
            expected_lane1,
            "fromLane={from_lane}"
        );
        assert_eq!(
            row.lane_for_segment(segments[2]).index,
            expected_lane2,
            "fromLane={from_lane}"
        );
    }
}

#[test]
fn move_lanes_right_should_move_segments_twice() {
    // (fromLane1, fromLane2, expectedLane, expectedLane1, expectedLane2)
    let cases = [
        (-1, 4, 1, 2, 3),
        (0, 1, 2, 3, 4),
        (0, 2, 1, 3, 4),
        (0, 3, 1, 2, 4),
        (0, 4, 1, 2, 3),
        (1, 0, 1, 2, 3),
        (1, 1, 0, 3, 4),
        (1, 2, 0, 3, 4),
        (1, 3, 0, 2, 4),
        (1, 4, 0, 2, 3),
        (2, 0, 1, 2, 3),
        (2, 1, 0, 2, 3),
        (2, 2, 0, 1, 4),
        (2, 3, 0, 1, 4),
        (2, 4, 0, 1, 3),
        (3, 0, 1, 2, 3),
        (3, 1, 0, 2, 3),
        (3, 2, 0, 1, 3),
        (3, 3, 0, 1, 2),
        (4, 3, 0, 1, 2),
    ];
    for (from_lane1, from_lane2, expected_lane, expected_lane1, expected_lane2) in cases {
        let mut f = fixture();
        let segments = f.segments;
        let mut row = row(&mut f, &segments);
        assert_eq!(row.lane_count(), 3);

        row.move_lanes_right(from_lane1, 1);
        row.move_lanes_right(from_lane2, 1);

        let what = format!("fromLane1={from_lane1} fromLane2={from_lane2}");
        assert_eq!(row.lane_count(), expected_lane2 + 1, "{what}");
        assert_eq!(
            row.lane_for_segment(segments[0]).index,
            expected_lane,
            "{what}"
        );
        assert_eq!(
            row.lane_for_segment(segments[1]).index,
            expected_lane1,
            "{what}"
        );
        assert_eq!(
            row.lane_for_segment(segments[2]).index,
            expected_lane2,
            "{what}"
        );
    }
}
