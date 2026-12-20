//! Rust specific tests: git default order, incremental building, painting data, geometry.

use std::collections::HashSet;

use super::{Spec, ascii_graph, config};
use crate::{
    CellMetrics, GraphConfig, LaneColor, LaneSharing, PaintOptions, PathCmd, RevisionGraph,
    RevisionGraphDrawStyle,
};

/// A deterministic pseudo random generator (no dependency).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % bound
    }
}

/// A random history with merges; `commits[i]` has parents with a larger index (older), so
/// index order is a valid newest-first topological order.
fn random_history(n: u32, seed: u64) -> Vec<(u32, Vec<u32>)> {
    let mut rng = Lcg(seed);
    let mut commits = Vec::new();
    for i in 0..n {
        let mut parents = Vec::new();
        if i + 1 < n {
            // The first parent is near, so there are long chains.
            parents.push((i + 1 + rng.next(3) as u32).min(n - 1));
            if rng.next(5) == 0 {
                let second = (i + 1 + rng.next(12) as u32).min(n - 1);
                if !parents.contains(&second) {
                    parents.push(second);
                }
            }
        }
        commits.push((i, parents));
    }
    commits
}

/// Simulates git's default order: a topological order that interleaves branches by "date".
fn git_default_order(commits: &[(u32, Vec<u32>)], seed: u64) -> Vec<(u32, Vec<u32>)> {
    let mut rng = Lcg(seed);
    let mut children_left: Vec<usize> = vec![0; commits.len()];
    for (_, parents) in commits {
        for &p in parents {
            children_left[p as usize] += 1;
        }
    }
    let mut ready: std::collections::BTreeSet<u32> = (0..commits.len() as u32)
        .filter(|&i| children_left[i as usize] == 0)
        .collect();
    let mut out = Vec::new();
    while !ready.is_empty() {
        let pick = rng.next(ready.len().min(3) as u64) as usize;
        let id = *ready.iter().nth(pick).unwrap();
        ready.remove(&id);
        out.push(commits[id as usize].clone());
        for &p in &commits[id as usize].1 {
            children_left[p as usize] -= 1;
            if children_left[p as usize] == 0 {
                ready.insert(p);
            }
        }
    }
    out
}

fn assert_rows_topological(graph: &mut RevisionGraph<u32>, commits: &[(u32, Vec<u32>)]) {
    let n = graph.count();
    assert_eq!(n, commits.len());
    let mut row_of = std::collections::HashMap::new();
    for row in 0..n {
        row_of.insert(*graph.id_for_row(row).unwrap(), row);
    }
    for (id, parents) in commits {
        for p in parents {
            assert!(
                row_of[id] < row_of[p],
                "child {id} must be above parent {p}"
            );
        }
    }
}

#[test]
fn git_default_order_and_non_topological_input_give_topological_rows() {
    let commits = random_history(300, 7);
    // Git default order (topological, interleaved), and a fully reversed order (parents first).
    let default_order = git_default_order(&commits, 99);
    let reversed: Vec<_> = commits.iter().rev().cloned().collect();
    for (what, order) in [("default", default_order), ("parents first", reversed)] {
        for merge in [false, true] {
            let mut graph = RevisionGraph::<u32>::new(config(merge, true));
            for (id, parents) in &order {
                graph.add(*id, parents, false);
            }
            graph.loading_completed();
            let last = graph.count() - 1;
            graph.cache_to(last, last);
            assert!(graph.validate_topo_order(), "{what} merge={merge}");
            assert_rows_topological(&mut graph, &commits);
            assert_eq!(graph.cached_count(), graph.count());
        }
    }
}

#[test]
fn layout_does_not_depend_on_stream_batches() {
    // Revisions arrive in batches (the first batch is 100) while rows are requested in between.
    let commits = random_history(450, 3);
    let order = git_default_order(&commits, 5);
    let names: Vec<String> = (0..commits.len()).map(|i| format!("{}", i % 10)).collect();
    for merge in [false, true] {
        let mut batch = RevisionGraph::<u32>::new(config(merge, true));
        for (id, parents) in &order {
            batch.add(*id, parents, false);
        }
        batch.loading_completed();
        let last = batch.count() - 1;
        batch.cache_to(last, last);
        let expected = ascii_graph(&mut batch, &names);

        let mut streamed = RevisionGraph::<u32>::new(config(merge, true));
        let mut next_batch = 100;
        for (i, (id, parents)) in order.iter().enumerate() {
            streamed.add(*id, parents, false);
            if i + 1 == next_batch {
                // A visible window of 40 rows at the top.
                streamed.cache_to(40, 40);
                let shown = streamed.cached_count().min(40);
                for row in 0..shown {
                    assert!(streamed.row_info(row).is_some());
                }
                next_batch += 150;
            }
        }
        streamed.loading_completed();
        let last = streamed.count() - 1;
        streamed.cache_to(last, last);
        assert_eq!(
            ascii_graph(&mut streamed, &names),
            expected,
            "merge={merge}"
        );
    }
}

#[test]
fn parent_added_before_child_is_fixed_up() {
    // 2 is added first (as the parent of nothing yet), then its child 1.
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    graph.add(2, &[3], false);
    graph.add(3, &[], false);
    graph.cache_to(2, 2);
    assert_eq!(graph.id_for_row(0), Some(&2));
    let invalidated = graph.add(1, &[2], false);
    assert!(
        invalidated,
        "adding a child of an existing revision invalidates the order"
    );
    graph.loading_completed();
    graph.cache_to(2, 2);
    assert!(graph.validate_topo_order());
    assert_eq!([0, 1, 2].map(|r| *graph.id_for_row(r).unwrap()), [1, 2, 3]);
    assert_eq!(graph.try_get_row_index(&3), Some(2));
    assert!(graph.row_info(0).is_some());
}

#[test]
fn only_first_parent_ignores_other_parents() {
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    graph.set_only_first_parent(true);
    graph.add(1, &[2, 3], false);
    graph.add(2, &[], false);
    graph.add(3, &[], false);
    let r1 = graph.rev_idx(&1).unwrap();
    assert_eq!(graph.parents_of(r1).len(), 1);
}

#[test]
fn insert_puts_work_tree_and_index_on_top() {
    let mut graph = RevisionGraph::<u32>::new(config(true, false));
    graph.add(10, &[11], false);
    graph.add(11, &[], false);
    graph.cache_to(1, 1);
    assert!(graph.insert((90, true), (91, true), &[10]));
    graph.loading_completed();
    graph.cache_to(3, 3);
    assert_eq!(
        [0, 1, 2, 3].map(|r| *graph.id_for_row(r).unwrap()),
        [90, 91, 10, 11]
    );
    assert!(graph.validate_topo_order());
}

#[test]
fn lane_colors_differ_from_neighbours_and_are_in_palette() {
    let spec = Spec::parse_top_down("0:3,2,1 1:R 2:R 3:R R");
    let mut graph = spec.graph(GraphConfig {
        lane_color_count: 5,
        ..config(false, false)
    });
    let row = graph.row_info(0).unwrap();
    let colors: Vec<u32> = row.segments.iter().map(|s| s.color.unwrap()).collect();
    assert!(colors.iter().all(|&c| c < 5));
    // Neighbouring lanes never share a colour.
    for pair in colors.windows(2) {
        assert_ne!(pair[0], pair[1], "{colors:?}");
    }
}

#[test]
fn linear_history_is_one_lane_and_paints_straight_lines() {
    let spec = Spec::parse("1 2:1 3:2");
    let mut graph = spec.graph(config(true, true));
    let opts = PaintOptions {
        metrics: CellMetrics::with_row_height(24),
        draw_style: RevisionGraphDrawStyle::Normal,
        hover_highlighted: None,
    };
    for row in 0..3 {
        let paint = graph.paint_row(row, &opts).unwrap();
        assert_eq!(paint.lane_count, 1);
        let node = paint.node.unwrap();
        assert_eq!(node.lane, 0);
        assert_eq!(node.center_x, 8);
        assert!(!node.is_square);
        for segment in &paint.segments {
            assert_eq!(segment.lanes.center_lane, 0);
            // Straight vertical lines only, not anti-aliased.
            for cmd in &segment.path {
                match cmd {
                    PathCmd::Line {
                        from,
                        to,
                        antialias,
                    } => {
                        assert_eq!(from.x, 8.0);
                        assert_eq!(to.x, 8.0);
                        assert!(!antialias);
                    }
                    PathCmd::Cubic { .. } => panic!("unexpected curve"),
                }
            }
        }
    }
    // The newest row has no segment above, the oldest none below.
    let top = graph.paint_row(0, &opts).unwrap();
    assert!(top.segments.iter().all(|s| !s.lanes.draw_from_start));
    let bottom = graph.paint_row(2, &opts).unwrap();
    assert!(bottom.segments.iter().all(|s| !s.lanes.draw_to_end));
}

#[test]
fn merge_paints_a_curve_and_head_has_outline() {
    // 3 merges 2 into 1's line: 1 <- 2 <- 3(merge 2, 4)... use a classic diamond.
    let spec = Spec::parse_top_down("M:A,B A:R B:R R");
    let mut graph = RevisionGraph::<u32>::new(config(true, true));
    graph.set_head_id(Some(3));
    for (id, parents) in spec.commits.iter().rev() {
        graph.add(*id, parents, *id == 0);
    }
    graph.loading_completed();
    graph.cache_to(3, 3);
    let opts = PaintOptions {
        metrics: CellMetrics::with_row_height(24),
        draw_style: RevisionGraphDrawStyle::Normal,
        hover_highlighted: None,
    };
    let top = graph.paint_row(0, &opts).unwrap();
    assert!(top.node.unwrap().has_outline, "the head is outlined");
    assert_eq!(top.lane_count, 1);
    // The second parent leaves the merge to the right (lane 1 in the next row).
    assert!(
        top.segments
            .iter()
            .any(|s| s.lanes.end_lane == 1 && !s.path.is_empty())
    );
    assert!(top.segments.iter().flat_map(|s| &s.path).any(|c| match c {
        PathCmd::Line { from, to, .. } => from.x != to.x,
        PathCmd::Cubic { .. } => true,
    }));
    assert_eq!(graph.paint_row(1, &opts).unwrap().lane_count, 2);
    // The root has refs in this setup: square node.
    let bottom = graph.paint_row(3, &opts).unwrap();
    assert!(bottom.node.unwrap().is_square);
}

#[test]
fn non_relative_lanes_are_grey_when_highlighting() {
    let spec = Spec::parse_top_down("M:A,B A:R B:R R");
    let mut graph = RevisionGraph::<u32>::new(config(true, true));
    for (id, parents) in spec.commits.iter().rev() {
        graph.add(*id, parents, false);
    }
    graph.loading_completed();
    graph.cache_to(3, 3);
    // Highlight B (id 1): only B and R are relatives.
    graph.highlight_branch(&1);
    let mut opts = PaintOptions {
        metrics: CellMetrics::with_row_height(24),
        draw_style: RevisionGraphDrawStyle::DrawNonRelativesGray,
        hover_highlighted: None,
    };
    let row = graph.paint_row(1, &opts).unwrap(); // row of A (id 2)? depends on order; just check kinds
    assert!(
        row.segments
            .iter()
            .any(|s| s.color == LaneColor::NonRelative)
    );
    opts.draw_style = RevisionGraphDrawStyle::Normal;
    let row = graph.paint_row(1, &opts).unwrap();
    assert!(
        row.segments
            .iter()
            .all(|s| matches!(s.color, LaneColor::Slot(_)))
    );

    // Hover highlighting takes priority: everything not in the set is grey.
    let hovered: HashSet<u32> = [3].into_iter().collect();
    opts.hover_highlighted = Some(&hovered);
    let row = graph.paint_row(1, &opts).unwrap();
    assert!(
        row.segments
            .iter()
            .any(|s| s.color == LaneColor::NonRelative)
    );
}

#[test]
fn lane_info_text_for_a_graph_lane() {
    use crate::{LaneInfoTexts, RevisionDetails};
    use std::collections::HashMap;

    let mut graph = RevisionGraph::<u32>::new(config(true, false));
    graph.add(1, &[2], false);
    graph.add(2, &[], false);
    graph.loading_completed();
    graph.cache_to(1, 1);
    let mut details = HashMap::new();
    for (id, subject) in [(1u32, "first"), (2, "second")] {
        details.insert(
            id,
            RevisionDetails {
                guid: format!("{id:0>40}"),
                subject: subject.to_owned(),
                ..RevisionDetails::default()
            },
        );
    }
    let texts = LaneInfoTexts::default();
    let text = graph.lane_info_text(0, 0, &details, &|b| b.to_owned(), &texts);
    assert_eq!(text, format!("* {:0>40}\n\nfirst", 1));
    // Row 1, lane 0 is the node of 2.
    let text = graph.lane_info_text(1, 0, &details, &|b| b.to_owned(), &texts);
    assert!(text.starts_with("* 000000000000000000000000000000000000000"));
    // Unknown lane.
    assert_eq!(
        graph.lane_info_text(0, 5, &details, &|b| b.to_owned(), &texts),
        ""
    );
}

#[test]
fn shared_lane_info_is_exposed() {
    // Two children of the same parent share a lane when merging lanes with a common parent.
    let spec = Spec::parse_top_down("0:R 1:R 2:R R");
    let mut graph = spec.graph(config(true, false));
    let row = graph.row_info(2).unwrap(); // the third child: two crossing segments to R
    let sharing: Vec<LaneSharing> = row.segments.iter().map(|s| s.lane.sharing).collect();
    assert!(sharing.contains(&LaneSharing::ExclusiveOrPrimary));
    assert!(row.lane_count >= 1);
}

#[test]
fn streaming_many_revisions_stays_fast() {
    let commits = random_history(100_000, 11);
    let order = git_default_order(&commits, 13);
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    let start = std::time::Instant::now();
    for (i, (id, parents)) in order.iter().enumerate() {
        graph.add(*id, parents, false);
        if (i + 1) % 1000 == 0 {
            graph.cache_to(60, 60);
            for row in 0..graph.cached_count().min(60) {
                assert!(graph.row_info(row).is_some());
            }
        }
    }
    graph.loading_completed();
    graph.cache_to(60, 60);
    assert!(graph.row_info(59).is_some());
    let elapsed = start.elapsed();
    assert!(elapsed.as_secs() < 20, "took {elapsed:?}");
}
