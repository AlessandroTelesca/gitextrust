//! Revision graph lane layout for gitextrust.
//!
//! This crate is a Rust port of the GitExtensions revision graph (`GitUI/UserControls/
//! RevisionGrid/Graph/` in the C# sources, the version compiled into `GitUI.Avalonia`). It has no
//! UI dependencies: it takes revisions (id + parent ids) and answers, for any row, in which lane
//! the node and every passing segment are, which colour slot they have, and how to stroke them.
//!
//! # C# origins
//!
//! | Rust | C# |
//! | --- | --- |
//! | [`RevisionGraph`] (`add`, `insert`, `cache_to`, ...), [`GraphConfig`] | `RevisionGraph`, `RevisionGraphConfig` |
//! | `model` (revision score, parents, relatives) | `RevisionGraphRevision`, `RevisionGraphSegment`, `LaneInfo` |
//! | [`Lane`], [`LaneSharing`], [`RowInfo`] | `RevisionGraphRow`, `Lane`, `LaneSharing` |
//! | [`PaintRow`], [`SegmentLanesInfo`], [`DiagonalSegmentInfo`], [`geometry`] | `Rendering/GraphRenderer`, `SegmentLanesInfo`, `DiagonalSegmentInfo`, `SegmentRenderer` (geometry only) |
//! | [`LaneNodeLocator`], [`get_lane_info`], [`BranchFinder`] | `LaneNodeLocator`, `LaneInfoProvider`, `BranchFinder` |
//! | [`HoverHighlight`] | `HoverHighlightCalculator` |
//! | lane colour slots (`LaneColor`) | `RevisionGraphLaneColor` (palette removed) |
//!
//! Not ported: GDI/Avalonia drawing, `GraphCache` (bitmap ring buffer), `Context`.
//!
//! # Driving it
//!
//! 1. Create a [`RevisionGraph`] with a [`GraphConfig`], call
//!    [`set_head_id`](RevisionGraph::set_head_id) with the checked out commit.
//! 2. Feed revisions from the log reader with [`add`](RevisionGraph::add), in log order (git
//!    default order, topo order or anything else: out of order revisions are fixed up, which may
//!    invalidate rows, signalled by the return value). Call
//!    [`loading_completed`](RevisionGraph::loading_completed) at the end of the stream.
//! 3. For the visible rows `first..=last`, call
//!    [`cache_to(last, last)`](RevisionGraph::cache_to), then show only rows below
//!    [`cached_count`](RevisionGraph::cached_count) (the tail needs look-ahead rows).
//! 4. For each visible row call [`paint_row`](RevisionGraph::paint_row) (or
//!    [`row_info`](RevisionGraph::row_info) for plain lanes) and stroke the result.
//!
//! Everything is incremental and lazy: `add` is O(parents), `cache_to` only builds rows not built
//! before, and lane assignment of a row is computed on first access.
//!
//! The graph is single threaded (`&mut self`); share it with a `Mutex` if the log reader runs on
//! another thread.

mod config;
pub mod geometry;
mod graph;
mod hover;
mod id;
mod lane_info;
mod layout;
mod locator;
mod model;
mod paint;
mod row;

pub use config::{GraphConfig, MAX_LANES, RevisionGraphDrawStyle};
pub use geometry::{CellMetrics, PathCmd, PointF};
pub use graph::{RevisionGraph, RowInfo, RowSegment};
pub use hover::{Cancelled, HoverHighlight, HoverQuery, VisibleRowRange};
pub use id::ObjectId;
pub use lane_info::{
    BranchFinder, LaneInfoTexts, RefDetails, RevisionDetails, RevisionDetailsSource, get_lane_info,
};
pub use locator::{LaneNode, LaneNodeLocator, LaneRowSource};
pub use model::RevIdx;
pub use paint::{
    DiagonalSegmentInfo, LaneColor, NO_LANE, PaintNode, PaintOptions, PaintRow, PaintSegment,
    SegmentLanesInfo,
};
pub use row::{Lane, LaneSharing};

#[cfg(test)]
mod tests;
