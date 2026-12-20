//! Layout configuration and draw styles (C# `RevisionGraphConfig`, `RevisionGraphDrawStyle`).

/// The most lanes that are drawn; lanes beyond this exist in the layout but are not painted
/// (C# `RevisionGraph.MaxLanes`).
pub const MAX_LANES: usize = 40;

/// Layout settings. Mirrors the GitExtensions settings of the same names (C#
/// `RevisionGraphConfig` and `AppSettings.2_RevisionGraph.cs`; the defaults are the C# defaults).
///
/// The configuration is read when a [`crate::RevisionGraph`] is created; change it with
/// [`crate::RevisionGraph::set_config`] (this discards the cached rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphConfig {
    /// `MergeGraphLanesHavingCommonParent` (default `true`): segments of different children that
    /// end in the same parent share one lane. When `false` the graph instead orders the segments
    /// of every revision to reduce crossings, which needs a 50 row look-ahead while loading.
    pub merge_graph_lanes_having_common_parent: bool,
    /// `RenderGraphWithDiagonals` (default `true`): only affects painting ([`crate::PaintRow`]).
    pub render_graph_with_diagonals: bool,
    /// `StraightenGraphDiagonals` (default `true`): second straightening pass that unfolds lane
    /// shifts into diagonals. Adds 20 rows of look-ahead.
    pub straighten_graph_diagonals: bool,
    /// `StraightenGraphSegmentsLimit` (default 80): rows with more segments are not straightened.
    pub straighten_graph_segments_limit: usize,
    /// Number of colour slots in the UI palette (the UI crate defines the palette; at least 4
    /// are needed so a lane can always avoid the colours of its neighbours; smaller values are
    /// raised to 4). C# derives this from the `GraphBranch1..n` theme colours. Default 8.
    pub lane_color_count: u32,
}

impl GraphConfig {
    /// `!merge_graph_lanes_having_common_parent` (C# `ReduceGraphCrossings`).
    pub fn reduce_graph_crossings(&self) -> bool {
        !self.merge_graph_lanes_having_common_parent
    }

    pub(crate) fn color_count(&self) -> u32 {
        self.lane_color_count.max(4)
    }
}

impl Default for GraphConfig {
    fn default() -> Self {
        GraphConfig {
            merge_graph_lanes_having_common_parent: true,
            render_graph_with_diagonals: true,
            straighten_graph_diagonals: true,
            straighten_graph_segments_limit: 80,
            lane_color_count: 8,
        }
    }
}

/// How lanes are coloured (C# `RevisionGraphDrawStyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RevisionGraphDrawStyle {
    /// Every lane in its own colour.
    #[default]
    Normal,
    /// Lanes of revisions that are not relatives of the highlighted revision are drawn grey.
    DrawNonRelativesGray,
    /// Like [`Self::DrawNonRelativesGray`], used when a branch is highlighted by selection.
    HighlightSelected,
}
