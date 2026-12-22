//! The Blame, File history and Commit windows (GE's `FormBlame`, `FormFileHistory` and
//! `FormCommit`).
//!
//! Each is an egui viewport with its own state and background reads: a native window in the app,
//! an `egui::Window` inside the main one where the backend has no viewports (the headless tests).
//! They belong to the app, not to the repository view, so they stay open when the main window
//! shows another repository.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use egui::{
    CentralPanel, Context, IconData, Key, Modifiers, Popup, Ui, ViewportBuilder, ViewportClass,
    ViewportCommand, ViewportId,
};
use gitext_git::{ObjectId, RefsSnapshot, RepoInfo};
use gitext_ui::widgets;

use crate::blame_view::{BlameCommand, BlameKey, BlameView};
use crate::browse::{Loaded, Loader, display};
use crate::commit_view;
use crate::commit_window::{Busy, CommitWindow};
use crate::history_window::HistoryWindow;
use crate::{APP_ID, WINDOW_ICON};

/// `FormBlame.axaml`: `Width="784" Height="762"`.
const BLAME_SIZE: [f32; 2] = [784.0, 762.0];
/// Larger than `FormFileHistory.axaml`'s 748x444: GE remembers the size the user gave it, we do
/// not, and the Blame tab needs the room.
const HISTORY_SIZE: [f32; 2] = [923.0, 700.0];
const MIN_SIZE: [f32; 2] = [480.0, 320.0];
/// `FormCommit.axaml`: `Width="918" Height="644" MinWidth="600" MinHeight="297"`.
const COMMIT_SIZE: [f32; 2] = [918.0, 644.0];
const COMMIT_MIN_SIZE: [f32; 2] = [600.0, 297.0];

/// Which window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowKind {
    Blame,
    History,
}

/// What the path names in the commit the window is opened from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    File,
    Folder,
    Submodule,
}

/// A tab's wish for a window.
#[derive(Clone, Debug)]
pub(crate) struct OpenRequest {
    pub(crate) kind: WindowKind,
    /// The commit that was shown.
    pub(crate) commit: ObjectId,
    /// The path in that commit, relative to the work tree.
    pub(crate) path: PathBuf,
    pub(crate) path_kind: PathKind,
}

/// The content of one window.
enum Page {
    Blame(Box<BlameWindow>),
    History(Box<HistoryWindow>),
    Commit(Box<CommitWindow>),
}

struct BlameWindow {
    /// What is blamed now ("blame previous revision" moves it).
    key: BlameKey,
    view: BlameView,
}

impl BlameWindow {
    fn show(&mut self, ui: &mut Ui, loader: &mut Loader) {
        let key = self.key.clone();
        match self.view.show(ui, loader, &key) {
            Some(BlameCommand::Blame { key, line })
            | Some(BlameCommand::Previous { key, line, .. }) => {
                self.key = key;
                self.view.go_to(line);
                ui.ctx().request_repaint();
            }
            Some(BlameCommand::GoTo(id)) => {
                self.view.show_info(id);
                ui.ctx().request_repaint();
            }
            None => {}
        }
    }
}

fn blame_title(path: &Path) -> String {
    format!("Blame ({})", display(path))
}

/// One open window.
struct FileWindow {
    title: String,
    size: [f32; 2],
    min_size: [f32; 2],
    loader: Loader,
    page: Page,
    closed: bool,
}

impl FileWindow {
    /// Take over finished background reads.
    fn poll(&mut self) {
        while let Some(loaded) = self.loader.try_recv() {
            match &mut self.page {
                Page::Blame(b) => b.view.store(loaded),
                Page::History(h) => match loaded {
                    Loaded::Blame(..) | Loaded::Revision(..) => h.blame.store(loaded),
                    other => h.store(other),
                },
                // It reads for itself.
                Page::Commit(_) => {}
            }
        }
        match &mut self.page {
            Page::History(h) => h.poll(),
            Page::Commit(c) => c.poll(),
            Page::Blame(_) => {}
        }
    }

    fn show(&mut self, ui: &mut Ui, class: ViewportClass) {
        self.poll();
        let ctx = ui.ctx().clone();
        let native = class != ViewportClass::EmbeddedWindow;
        // Embedded windows share the root's input: only the one on top takes the window's keys.
        let keys = native || ctx.top_layer_id() == Some(ui.layer_id());
        // Escape closes an open menu first, not the window behind it.
        let menu_open = Popup::is_any_open(&ctx);
        // A commit in progress keeps its window.
        let busy =
            matches!(&self.page, Page::Commit(c) if c.busy.is_some_and(|b| b == Busy::Committing));
        if native && !busy && ui.input(|i| i.viewport().close_requested()) {
            self.closed = true;
        }
        if keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            self.reload();
            ctx.request_repaint();
        }
        // The commit dialog draws up to the edges of its window.
        let frame = match self.page {
            Page::Commit(_) => egui::Frame::NONE,
            _ => widgets::content_frame(),
        };
        CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match &mut self.page {
                Page::Blame(b) => b.show(ui, &mut self.loader),
                Page::History(h) => h.show(ui, &mut self.loader),
                Page::Commit(c) => commit_view::show(ui, c, keys),
            });
        // Each window names what it shows, which moves across renames.
        let title = match &self.page {
            Page::Blame(b) => blame_title(&b.key.path),
            Page::History(h) => h.title(),
            Page::Commit(c) => c.title(),
        };
        if title != self.title {
            if native {
                ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            }
            self.title = title;
        }
        // GE's `EscapePressed += Close`. A text view with a selection takes the first Escape.
        if keys
            && !menu_open
            && !busy
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.closed = true;
        }
        if let Page::Commit(c) = &mut self.page {
            self.closed |= c.done;
            if self.closed {
                c.save_message();
            }
        }
        if self.closed {
            // The root stops showing the viewport, which destroys the window.
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    fn reload(&mut self) {
        match &mut self.page {
            Page::Blame(b) => b.view.clear(),
            Page::History(h) => h.reload(),
            Page::Commit(c) => c.refresh(),
        }
    }
}

fn lock(window: &Mutex<FileWindow>) -> MutexGuard<'_, FileWindow> {
    window.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The open windows.
#[derive(Default)]
pub(crate) struct Windows {
    open: Vec<(ViewportId, Arc<Mutex<FileWindow>>)>,
    /// Windows ever opened, for unique viewport ids.
    opened: u64,
    icon: Option<Arc<IconData>>,
    /// Work trees a commit dialog committed in, for the main window to read again.
    committed: Arc<Mutex<Vec<PathBuf>>>,
}

impl Windows {
    /// Open a window on the repository `info`.
    pub(crate) fn open(
        &mut self,
        ctx: &Context,
        info: &RepoInfo,
        refs: Option<Arc<RefsSnapshot>>,
        request: OpenRequest,
    ) {
        let (id, wake) = self.new_viewport(ctx);
        let runner = info.runner();
        let loader = Loader::new(runner.clone(), Arc::clone(&wake));
        let (title, size, page) = match request.kind {
            WindowKind::Blame => (
                blame_title(&request.path),
                BLAME_SIZE,
                Page::Blame(Box::new(BlameWindow {
                    key: BlameKey {
                        commit: request.commit,
                        path: request.path,
                    },
                    view: BlameView::default(),
                })),
            ),
            WindowKind::History => {
                let history = HistoryWindow::new(runner, &info.work_tree, refs, request, wake);
                (
                    history.title(),
                    HISTORY_SIZE,
                    Page::History(Box::new(history)),
                )
            }
        };
        self.push(ctx, id, title, size, MIN_SIZE, loader, page);
    }

    /// Open the commit dialog of the repository `info`, or bring the open one to the front.
    pub(crate) fn open_commit(&mut self, ctx: &Context, info: &RepoInfo) {
        let open = self.open.iter().find(|(_, w)| {
            let w = lock(w);
            !w.closed && matches!(&w.page, Page::Commit(c) if c.work_tree() == info.work_tree)
        });
        if let Some((id, _)) = open {
            ctx.send_viewport_cmd_to(*id, ViewportCommand::Focus);
            return;
        }
        let (id, wake) = self.new_viewport(ctx);
        let committed: Arc<dyn Fn() + Send + Sync> = {
            let (ctx, committed) = (ctx.clone(), Arc::clone(&self.committed));
            let work_tree = info.work_tree.clone();
            Arc::new(move || {
                let mut list = committed.lock().unwrap_or_else(PoisonError::into_inner);
                list.push(work_tree.clone());
                ctx.request_repaint_of(ViewportId::ROOT);
            })
        };
        let runner = info.runner();
        let loader = Loader::new(runner.clone(), Arc::clone(&wake));
        let commit = CommitWindow::new(runner, &info.work_tree, wake, committed);
        let title = commit.title();
        let page = Page::Commit(Box::new(commit));
        self.push(ctx, id, title, COMMIT_SIZE, COMMIT_MIN_SIZE, loader, page);
    }

    /// The work trees with a new commit since the last call.
    pub(crate) fn take_committed(&mut self) -> Vec<PathBuf> {
        std::mem::take(
            &mut self
                .committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// The app exits: keep what was typed.
    pub(crate) fn save_messages(&self) {
        for (_, window) in &self.open {
            if let Page::Commit(c) = &lock(window).page {
                c.save_message();
            }
        }
    }

    /// The id of the next window and how its threads ask for a repaint.
    fn new_viewport(&mut self, ctx: &Context) -> (ViewportId, Arc<dyn Fn() + Send + Sync>) {
        self.opened += 1;
        let id = ViewportId::from_hash_of(("gitext-file-window", self.opened));
        let ctx = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ctx.request_repaint_of(id);
            // An embedded window is drawn by the root.
            if ctx.embed_viewports() {
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        });
        (id, wake)
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        ctx: &Context,
        id: ViewportId,
        title: String,
        size: [f32; 2],
        min_size: [f32; 2],
        loader: Loader,
        page: Page,
    ) {
        let window = FileWindow {
            title,
            size,
            min_size,
            loader,
            page,
            closed: false,
        };
        self.open.push((id, Arc::new(Mutex::new(window))));
        ctx.request_repaint();
    }

    /// Show every window; must run in each frame of the root viewport.
    pub(crate) fn show(&mut self, ctx: &Context) {
        self.open.retain(|(_, w)| !lock(w).closed);
        if self.open.is_empty() {
            return;
        }
        // The same `Arc` every frame, or the icon would be set again each time.
        if self.icon.is_none() {
            self.icon = eframe::icon_data::from_png_bytes(WINDOW_ICON)
                .ok()
                .map(Arc::new);
        }
        for (id, window) in &self.open {
            let (title, size, min_size) = {
                let w = lock(window);
                (w.title.clone(), w.size, w.min_size)
            };
            let mut builder = ViewportBuilder::default()
                .with_title(title)
                .with_app_id(APP_ID)
                .with_inner_size(size)
                .with_min_inner_size(min_size);
            if let Some(icon) = &self.icon {
                builder = builder.with_icon(Arc::clone(icon));
            }
            let window = Arc::clone(window);
            ctx.show_viewport_deferred(*id, builder, move |ui, class| {
                lock(&window).show(ui, class);
            });
        }
    }

    /// Read every open window again.
    pub(crate) fn reload(&mut self) {
        for (_, window) in &self.open {
            lock(window).reload();
        }
    }

    /// The titles of the open windows, oldest first.
    pub(crate) fn titles(&self) -> Vec<String> {
        self.open
            .iter()
            .map(|(_, w)| lock(w))
            .filter(|w| !w.closed)
            .map(|w| w.title.clone())
            .collect()
    }
}
