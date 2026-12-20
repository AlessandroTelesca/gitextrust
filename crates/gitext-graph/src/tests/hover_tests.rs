//! Port of `HoverHighlightCalculatorTests.cs`. The C# tests go through
//! `RevisionGraphColumnProvider` (a WinForms column); here the calculator is used directly, and
//! `RenderGraphToCache` (which consumes the dirty flag) is `consume_is_dirty`.

use std::collections::HashSet;

use crate::{Cancelled, GraphConfig, HoverHighlight, HoverQuery, RevisionGraph, VisibleRowRange};

const TIP: u32 = 1;
const PARENT: u32 = 2;
const ROOT: u32 = 3;
const OTHER_TIP: u32 = 4;

fn row_for_id(graph: &mut RevisionGraph<u32>, row_count: usize, id: u32) -> usize {
    (0..row_count)
        .find(|&row| graph.id_for_row(row) == Some(&id))
        .expect("row found for revision")
}

fn query<'a>(
    row: usize,
    visible: VisibleRowRange,
    has_group_ref: &'a dyn Fn(&u32) -> bool,
) -> HoverQuery<'a, u32> {
    // `main` is a local branch without MergeWith: the C# check for other refs is false.
    HoverQuery {
        row,
        visible,
        check_other_refs: false,
        has_group_ref,
    }
}

fn ids(values: &[u32]) -> HashSet<u32> {
    values.iter().copied().collect()
}

#[test]
fn set_hover_highlight_should_include_tip_and_ancestors_within_visible_range() {
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    graph.add(TIP, &[PARENT], true);
    graph.add(OTHER_TIP, &[ROOT], true);
    graph.add(PARENT, &[ROOT], false);
    graph.add(ROOT, &[], false);

    let row_count = 4;
    graph.cache_to(row_count - 1, row_count - 1);

    let no_group = |_: &u32| false;
    let mut hover = HoverHighlight::new();
    let row = row_for_id(&mut graph, row_count, TIP);
    let visible = VisibleRowRange {
        from_index: 0,
        count: row_count,
    };
    hover
        .compute(&mut graph, Some(&query(row, visible, &no_group)))
        .unwrap();

    assert_eq!(hover.highlighted_ids(), Some(&ids(&[TIP, PARENT, ROOT])));
}

#[test]
fn set_hover_highlight_should_include_one_ancestor_outside_visible_range() {
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    graph.add(TIP, &[PARENT], true);
    graph.add(PARENT, &[ROOT], false);
    graph.add(ROOT, &[], false);

    let row_count = 3;
    graph.cache_to(row_count - 1, row_count - 1);

    // Visible range covers only tip and parent; root is scrolled out of view.
    let no_group = |_: &u32| false;
    let mut hover = HoverHighlight::new();
    let row = row_for_id(&mut graph, row_count, TIP);
    let visible = VisibleRowRange {
        from_index: 0,
        count: 2,
    };
    hover
        .compute(&mut graph, Some(&query(row, visible, &no_group)))
        .unwrap();

    assert_eq!(hover.highlighted_ids(), Some(&ids(&[TIP, PARENT, ROOT])));
}

#[test]
fn set_hover_highlight_should_clear_highlighted_ids_when_git_ref_is_null() {
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    graph.add(TIP, &[PARENT], true);
    graph.add(PARENT, &[], false);

    let row_count = 2;
    graph.cache_to(row_count - 1, row_count - 1);

    let no_group = |_: &u32| false;
    let mut hover = HoverHighlight::new();
    let row = row_for_id(&mut graph, row_count, TIP);
    let visible = VisibleRowRange {
        from_index: 0,
        count: row_count,
    };
    hover
        .compute(&mut graph, Some(&query(row, visible, &no_group)))
        .unwrap();
    assert!(hover.highlighted_ids().is_some());

    hover.consume_is_dirty(); // RenderGraphToCache
    assert!(!hover.is_dirty());

    hover.compute(&mut graph, None).unwrap();
    assert!(hover.highlighted_ids().is_none());
    assert!(hover.is_dirty());
}

#[test]
fn set_hover_highlight_should_not_mark_cache_dirty_when_hover_selection_is_unchanged() {
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    graph.add(TIP, &[PARENT], true);
    graph.add(PARENT, &[], false);

    let row_count = 2;
    graph.cache_to(row_count - 1, row_count - 1);

    let no_group = |_: &u32| false;
    let mut hover = HoverHighlight::new();
    let tip_row = row_for_id(&mut graph, row_count, TIP);
    let visible = VisibleRowRange {
        from_index: 0,
        count: row_count,
    };

    hover
        .compute(&mut graph, Some(&query(tip_row, visible, &no_group)))
        .unwrap();
    assert!(hover.is_dirty());

    hover.consume_is_dirty(); // RenderGraphToCache
    assert!(!hover.is_dirty());

    // Assert.Throws<OperationCanceledException>
    assert_eq!(
        hover.compute(&mut graph, Some(&query(tip_row, visible, &no_group))),
        Err(Cancelled)
    );
    assert!(!hover.is_dirty());
}
