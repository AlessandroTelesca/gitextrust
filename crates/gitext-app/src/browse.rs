//! What the Diff and File tree tabs share: their state per repository, the background git reads and
//! the two-pane layout.
//!
//! Reads are keyed by what they are for (commit, path), not by request number. Each [`Slot`] runs
//! at most one `git` job at a time; when it is done, the tab asks for whatever it shows *now*, so
//! a selection that moved on in the meantime never queues more than one outdated read. A late
//! result is only cached under its own key and can never be shown for another commit.

use std::ffi::OsStr;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Align2, Panel, Rect, ScrollArea, Stroke, Ui, pos2, vec2};
use gitext_git::{CommandCache, GitRunner, ObjectId, Revision, WorkTreeStatus};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use crate::artificial::{Artificial, is_artificial};
use crate::blame_view::{BlameContent, BlameKey};
use crate::diff_tab::{DiffContent, DiffKey, DiffTab, FileList};
use crate::tree_tab::{FileContent, Listing, TreeTab};
use crate::windows::OpenRequest;

/// Files and blobs above this size are only shown (or blamed) on request (GE's
/// `MaxDiffFileSizeMb` = 5).
pub(crate) const SIZE_LIMIT: u64 = 5 * 1024 * 1024;

/// Width of the file list / tree pane (`RevisionDiffControl.axaml`: `ColumnDefinitions="300,6,*"`).
const LIST_WIDTH: f32 = 300.0;
/// Width of the splitter between the panes.
const GAP: f32 = 6.0;
/// Narrowest either pane can be dragged.
const MIN_PANE: f32 = 100.0;

/// The page shown below the revision grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Commit,
    Diff,
    FileTree,
    /// Only there for a commit with a build, if the settings ask for it.
    BuildReport,
}

/// Which kind of read is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Files,
    Diff,
    Dirs,
    Content,
    Blame,
    Revision,
}

const SLOTS: usize = 6;

/// The result of a background read.
pub(crate) enum Loaded {
    Files(ObjectId, Result<Arc<FileList>, String>),
    Diff(DiffKey, DiffContent),
    Dirs(ObjectId, Vec<(std::path::PathBuf, Listing)>),
    Content((ObjectId, std::path::PathBuf), FileContent),
    Blame(BlameKey, BlameContent),
    Revision(ObjectId, Result<Arc<Revision>, String>),
}

/// Runs git reads on background threads.
pub(crate) struct Loader {
    runner: GitRunner,
    cache: Arc<CommandCache>,
    wake: Arc<dyn Fn() + Send + Sync>,
    tx: Sender<(Slot, Loaded)>,
    rx: Receiver<(Slot, Loaded)>,
    busy: [bool; SLOTS],
}

impl Loader {
    pub(crate) fn new(runner: GitRunner, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            runner,
            cache: Arc::new(CommandCache::default()),
            wake,
            tx,
            rx,
            busy: [false; SLOTS],
        }
    }

    /// The next finished read, freeing its slot.
    pub(crate) fn try_recv(&mut self) -> Option<Loaded> {
        let (slot, result) = self.rx.try_recv().ok()?;
        self.busy[slot as usize] = false;
        Some(result)
    }

    /// Forget the reads under way; their results never arrive.
    pub(crate) fn abandon(&mut self) {
        (self.tx, self.rx) = mpsc::channel();
        self.busy = [false; SLOTS];
    }

    /// Run `job` in the background unless `slot` is still busy (then ask again on a later frame).
    /// `true` if it was started.
    pub(crate) fn request(
        &mut self,
        slot: Slot,
        job: impl FnOnce(&GitRunner, &CommandCache) -> Loaded + Send + 'static,
    ) -> bool {
        if self.busy[slot as usize] {
            return false;
        }
        let runner = self.runner.clone();
        let cache = Arc::clone(&self.cache);
        let wake = Arc::clone(&self.wake);
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("git-browse".into())
            .spawn(move || {
                let result = job(&runner, &cache);
                // The receiver is gone when the repository was closed.
                let _ = tx.send((slot, result));
                wake();
            });
        self.busy[slot as usize] = spawned.is_ok();
        spawned.is_ok()
    }
}

/// A small least-recently-used cache.
pub(crate) struct Recent<K, V> {
    capacity: usize,
    /// Least recently used first.
    items: Vec<(K, V)>,
}

impl<K: PartialEq, V> Recent<K, V> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            items: Vec::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let i = self.items.iter().position(|(k, _)| k == key)?;
        let item = self.items.remove(i);
        self.items.push(item);
        self.items.last().map(|(_, v)| v)
    }

    pub(crate) fn take(&mut self, key: &K) -> Option<V> {
        let i = self.items.iter().position(|(k, _)| k == key)?;
        Some(self.items.remove(i).1)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        self.take(&key);
        if self.items.len() >= self.capacity {
            self.items.remove(0);
        }
        self.items.push((key, value));
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
    }

    /// Drop the items whose key `keep` rejects.
    pub(crate) fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.items.retain(|(key, _)| keep(key));
    }
}

/// The state of both tabs for one repository.
pub(crate) struct Browse {
    pub(crate) loader: Loader,
    pub(crate) diff: DiffTab,
    pub(crate) tree: TreeTab,
    /// A window one of the tabs asked for; the app opens it after drawing.
    pub(crate) open: Option<OpenRequest>,
    /// The changed files of the working directory and of the index, from the status, or why
    /// git could not tell. `None` until it was read.
    artificial: Option<Result<[Arc<FileList>; 2], String>>,
}

impl Browse {
    pub(crate) fn new(runner: GitRunner, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            loader: Loader::new(runner, wake),
            diff: DiffTab::default(),
            tree: TreeTab::default(),
            open: None,
            artificial: None,
        }
    }

    /// The changed files of an artificial commit; `None` while the status is being read.
    pub(crate) fn artificial_files(
        &self,
        which: Artificial,
    ) -> Option<Result<Arc<FileList>, String>> {
        let files = self.artificial.as_ref()?.as_ref();
        Some(
            files
                .map(|files| Arc::clone(&files[usize::from(which == Artificial::Index)]))
                .map_err(String::clone),
        )
    }

    /// The status was read (again): what was read of the work tree and the index is outdated.
    pub(crate) fn set_status(&mut self, status: Result<&WorkTreeStatus, String>) {
        self.artificial = Some(status.map(|s| {
            [Artificial::WorkTree, Artificial::Index].map(|which| Arc::new(which.files(s)))
        }));
        self.diff.contents.retain(|key| !is_artificial(key.commit));
        self.tree.listings.retain(|id| !is_artificial(*id));
        self.tree.contents.retain(|(id, _)| !is_artificial(*id));
        self.loader.abandon();
    }

    /// Take over finished reads.
    pub(crate) fn poll(&mut self) {
        while let Some(result) = self.loader.try_recv() {
            match result {
                Loaded::Files(commit, files) => self.diff.files.insert(commit, files),
                Loaded::Diff(key, content) => self.diff.contents.insert(key, content),
                Loaded::Dirs(commit, dirs) => self.tree.add_listings(commit, dirs),
                Loaded::Content(key, content) => self.tree.contents.insert(key, content),
                // Only the blame and history windows ask for these.
                Loaded::Blame(..) | Loaded::Revision(..) => {}
            }
        }
    }

    /// Forget everything that was read (F5: errors may have gone away). Selections, the filter and
    /// the expanded folders stay.
    pub(crate) fn clear_cache(&mut self) {
        self.diff.files.clear();
        self.diff.contents.clear();
        self.tree.listings.clear();
        self.tree.contents.clear();
    }
}

/// A file name or path for display.
pub(crate) fn display(path: impl AsRef<OsStr>) -> String {
    path.as_ref().to_string_lossy().into_owned()
}

/// The layout of both tabs: a resizable list pane and the viewer, with GE's 6 px splitter.
/// `list` and `viewer` share `state`.
pub(crate) fn split_panes<S>(
    ui: &mut Ui,
    id: &'static str,
    state: &mut S,
    list: impl FnOnce(&mut Ui, &mut S),
    viewer: impl FnOnce(&mut Ui, &mut S),
) {
    let p = palette();
    let area = ui.available_rect_before_wrap();
    let max = (area.width() - MIN_PANE).max(MIN_PANE);
    let panel = Panel::left(id)
        .default_size((LIST_WIDTH + GAP).min(max))
        .size_range(MIN_PANE..=max)
        .frame(
            egui::Frame::NONE
                .fill(p.window_bg)
                .outer_margin(egui::Margin {
                    right: GAP as i8,
                    ..Default::default()
                }),
        );
    // Only the splitter keeps this: both panes paint over the rest.
    ui.painter().rect_filled(area, 0.0, p.control_bg);
    let edge = widgets::splitter_panel(ui, panel, |ui| {
        list(ui, state);
        ui.max_rect().right()
    })
    .inner;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(p.window_bg))
        .show(ui, |ui| viewer(ui, state));
    let gap = Rect::from_min_max(pos2(edge, area.top()), pos2(edge + GAP, area.bottom()));
    let painter = ui.painter();
    for x in [gap.left() + 0.5, gap.right() - 0.5] {
        painter.line_segment(
            [pos2(x, gap.top()), pos2(x, gap.bottom())],
            Stroke::new(1.0, p.border),
        );
    }
}

/// A small grey note in the top left corner of the remaining space ("Loading…", "No changes").
pub(crate) fn note(ui: &mut Ui, text: &str) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, egui::Sense::hover());
    let response = ui.interact(
        Rect::from_min_size(rect.min + vec2(4.0, 2.0), vec2(rect.width() - 4.0, 16.0)),
        ui.scope_id().with(("note", text)),
        egui::Sense::hover(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().with_clip_rect(rect).text(
        rect.min + vec2(4.0, 2.0),
        Align2::LEFT_TOP,
        text,
        egui::FontId::proportional(metrics::UI_FONT_SIZE),
        palette().text_muted,
    );
}

/// Scroll position of a virtualised list, kept to bring a row into view.
#[derive(Debug, Default)]
pub(crate) struct ListScroll {
    offset: f32,
    viewport: f32,
    /// Row to bring into view at the next frame.
    pub(crate) reveal: Option<usize>,
}

impl ListScroll {
    /// Draw `rows` rows of height `row_height`, only the visible ones.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        id: &str,
        row_height: f32,
        rows: usize,
        add_rows: impl FnOnce(&mut Ui, std::ops::Range<usize>),
    ) {
        let mut area = ScrollArea::vertical()
            .id_salt(id.to_owned())
            .auto_shrink([false, false]);
        if self.viewport > 0.0
            && let Some(row) = self.reveal.take()
        {
            let top = row as f32 * row_height;
            let offset = self
                .offset
                .max(top + row_height - self.viewport)
                .min(top)
                .max(0.0);
            area = area.vertical_scroll_offset(offset);
        }
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let out = widgets::scroll_area_rows(ui, area, row_height, rows, add_rows);
        self.offset = out.state.clamped_offset().y;
        self.viewport = out.inner_rect.height();
        if self.reveal.is_some() && self.viewport > 0.0 {
            ui.ctx().request_repaint();
        }
    }

    /// Rows that fit the viewport (for Page Up / Page Down).
    pub(crate) fn page(&self, row_height: f32) -> usize {
        ((self.viewport / row_height).floor() as usize)
            .saturating_sub(1)
            .max(1)
    }
}
