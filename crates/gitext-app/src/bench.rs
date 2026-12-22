//! Headless load benchmark: runs the app's own history pipeline without a window.

use std::path::Path;
use std::time::{Duration, Instant};

use gitext_graph::{PaintOptions, RevisionGraphDrawStyle};

use crate::graph_paint::cell_metrics;
use crate::repo::{LoadState, RepoView};

/// Timings of one benchmark run.
#[derive(Clone, Debug)]
pub struct BenchReport {
    /// Commits loaded.
    pub commits: usize,
    /// Until the first batch of 100 commits arrived.
    pub first_batch: Duration,
    /// Until the log was fully received and added to the graph.
    pub log_and_add: Duration,
    /// Of which spent in `pump` (draining events, `graph.add`) on the "UI" thread.
    pub pump: Duration,
    /// Building the lane layout of all rows (`cache_to` in per-frame chunks).
    pub layout: Duration,
    /// Number of simulated frames used for the layout.
    pub layout_frames: usize,
    /// The slowest simulated layout frame.
    pub layout_max_frame: Duration,
    /// Computing the paint data of every row (`paint_row`).
    pub paint_all: Duration,
}

/// Load the history of `path` through the app pipeline and time each stage.
pub fn bench_load(path: &Path) -> Result<BenchReport, String> {
    let info = gitext_git::discover(path).map_err(|e| e.to_string())?;
    let start = Instant::now();
    let mut view = RepoView::open(info, true, || {});
    let mut pump = Duration::ZERO;
    let mut first_batch = None;
    loop {
        let t = Instant::now();
        view.pump();
        pump += t.elapsed();
        if first_batch.is_none() && !view.revisions.is_empty() {
            first_batch = Some(start.elapsed());
        }
        match &view.state {
            LoadState::Loading => std::thread::sleep(Duration::from_millis(1)),
            LoadState::Finished { .. } => break,
            LoadState::Failed(e) => return Err(e.clone()),
        }
    }
    let log_and_add = start.elapsed();
    let commits = view.commit_count();
    // With the two artificial rows.
    let total = view.graph.count();

    // Simulate a jump to the very bottom: rows are built in chunks, one chunk per frame.
    let layout_start = Instant::now();
    let mut frames = 0;
    let mut slowest = Duration::ZERO;
    if total > 0 {
        loop {
            let t = Instant::now();
            let (_, more) = view.prepare_rows(total - 1);
            slowest = slowest.max(t.elapsed());
            frames += 1;
            if !more {
                break;
            }
        }
    }
    let layout = layout_start.elapsed();
    let cached = view.graph.cached_count();
    if cached != total {
        return Err(format!("only {cached} of {total} rows were built"));
    }

    let paint_start = Instant::now();
    let opts = PaintOptions {
        metrics: cell_metrics(23.0),
        draw_style: RevisionGraphDrawStyle::DrawNonRelativesGray,
        hover_highlighted: None,
    };
    let mut painted = 0usize;
    for row in 0..total {
        if view.graph.paint_row(row, &opts).is_some() {
            painted += 1;
        }
    }
    let paint_all = paint_start.elapsed();
    if painted != total {
        return Err(format!("only {painted} of {total} rows could be painted"));
    }
    Ok(BenchReport {
        commits,
        first_batch: first_batch.unwrap_or_default(),
        log_and_add,
        pump,
        layout,
        layout_frames: frames,
        layout_max_frame: slowest,
        paint_all,
    })
}
