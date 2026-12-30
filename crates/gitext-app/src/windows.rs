//! The Blame, File history, Commit, Stash, Git command log and View patch file windows (GE's
//! `FormBlame`, `FormFileHistory`, `FormCommit`, `FormStash`, `FormGitCommandLog` and
//! `FormViewPatch`), and those of the plugins Statistics and Impact Graph.
//!
//! Each is an egui viewport with its own state and background reads: a native window in the app,
//! an `egui::Window` inside the main one where the backend has no viewports (the headless tests).
//! They belong to the app, not to the repository view, so they stay open when the main window
//! shows another repository.
//!
//! A window closes itself from its own frames (see `release`): a main window that it covers
//! completely gets no frames to drop it with.

use gitext_i18n::{tr, tr_in, trf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use egui::{
    CentralPanel, Context, IconData, Key, LayerId, Modifiers, Popup, Ui, ViewportBuilder,
    ViewportClass, ViewportCommand, ViewportId,
};
use gitext_git::{GitRunner, ObjectId, RefsSnapshot, RepoInfo};
use gitext_ui::widgets;

use crate::blame_view::{BlameCommand, BlameKey, BlameView};
use crate::browse::{Loaded, Loader, display};
use crate::command_log_window::{self, LogWindow};
use crate::commit_view;
use crate::commit_window::{Busy, CommitWindow};
use crate::config::ConfigDir;
use crate::history_tools::view_patch::PatchView;
use crate::history_window::HistoryWindow;
use crate::plugins::impact::ImpactWindow;
use crate::plugins::statistics::{StatisticsPrefs, StatisticsWindow};
use crate::stash_ops::StashStart;
use crate::stash_view;
use crate::stash_window::{Links, StashWindow};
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
/// `FormStash.axaml`: `Width="708" Height="520" MinWidth="627" MinHeight="443"`.
const STASH_SIZE: [f32; 2] = [708.0, 520.0];
const STASH_MIN_SIZE: [f32; 2] = [627.0, 443.0];
/// `FormViewPatch.axaml`: `Width="689" Height="501"`.
const PATCH_SIZE: [f32; 2] = [689.0, 501.0];
const PATCH_TITLE: &str = "View patch file";
/// `FormGitStatistics.axaml`: `Width="751" Height="465" MinWidth="350" MinHeight="250"`.
const STATISTICS_SIZE: [f32; 2] = [751.0, 465.0];
const STATISTICS_MIN_SIZE: [f32; 2] = [350.0, 250.0];
/// `FormImpact.axaml`: `Width="863" Height="484"`.
const IMPACT_SIZE: [f32; 2] = [863.0, 484.0];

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
    Stash(Box<StashWindow>),
    Log(Box<LogWindow>),
    Patch(Box<PatchView>),
    Statistics(Box<StatisticsWindow>),
    Impact(Box<ImpactWindow>),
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

/// How a window's threads ask for a repaint.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// A new window's viewport: its id, how its threads ask for a repaint, and the flag that stops
/// them doing so once it is closed.
struct NewViewport {
    id: ViewportId,
    wake: Wake,
    gone: Arc<AtomicBool>,
}

/// Destroy the native window that is being drawn, without a frame of the root viewport.
///
/// egui drops a deferred viewport only in a pass of its parent that does not show it, and eframe
/// runs no ui pass for a window the compositor sends no frames to, such as a main window that a
/// child covers completely. So the window becomes its own parent, and its next pass, which does
/// not show it again, drops it.
fn release(ctx: &Context) {
    let id = ctx.viewport_id();
    ctx.show_viewport_deferred(id, ViewportBuilder::default(), |_, _| {});
    ctx.request_repaint_of(id);
}

fn blame_title(path: &Path) -> String {
    trf("Blame ({0})", &[&display(path)])
}

/// Set by a command of another window: what this one shows is out of date. It reads again in its
/// own next frame, as the main window may get none while this one covers it.
#[derive(Default)]
struct Outdated {
    /// The work tree or the index changed.
    files: AtomicBool,
    /// A commit was made.
    history: AtomicBool,
}

/// The windows that hear of each other's commands: viewport, work tree and the flags.
type Peers = Arc<Mutex<Vec<(ViewportId, PathBuf, Weak<Outdated>)>>>;

/// How a command of a window tells the other ones of the same work tree, and the main window;
/// `true` for a new commit.
fn wrote(
    ctx: &Context,
    writer: ViewportId,
    work_tree: &Path,
    peers: &Peers,
    written: &Arc<Mutex<Vec<(PathBuf, bool)>>>,
) -> Arc<dyn Fn(bool) + Send + Sync> {
    let (ctx, peers) = (ctx.clone(), Arc::clone(peers));
    let work_tree = work_tree.to_path_buf();
    let written = Arc::clone(written);
    Arc::new(move |committed| {
        written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((work_tree.clone(), committed));
        for (id, tree, outdated) in &*peers.lock().unwrap_or_else(PoisonError::into_inner) {
            if *id != writer
                && *tree == work_tree
                && let Some(outdated) = outdated.upgrade()
            {
                outdated.files.store(true, Ordering::Relaxed);
                if committed {
                    outdated.history.store(true, Ordering::Relaxed);
                }
                ctx.request_repaint_of(*id);
            }
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    })
}

/// One open window.
struct FileWindow {
    outdated: Arc<Outdated>,
    /// `None` until the window had the focus once, then whether it has it.
    was_focused: Option<bool>,
    title: String,
    size: [f32; 2],
    min_size: [f32; 2],
    loader: Loader,
    page: Page,
    closed: bool,
    /// The layer of an embedded window, as last drawn: a native one has input of its own.
    layer: Option<LayerId>,
    /// Set with `closed`; a repaint request for a viewport that egui has dropped would bring it
    /// back as an empty window.
    gone: Arc<AtomicBool>,
}

impl FileWindow {
    /// Take over finished background reads.
    fn poll(&mut self) {
        let files = self.outdated.files.swap(false, Ordering::Relaxed);
        let history = self.outdated.history.swap(false, Ordering::Relaxed);
        // Blame and File history show commits only.
        if match self.page {
            Page::Commit(_) | Page::Stash(_) => files,
            Page::Blame(_) | Page::History(_) => history,
            // It reads the log itself, and a patch file is not the repository's. The counts of
            // the plugins are of the moment their window was opened.
            Page::Log(_) | Page::Patch(_) | Page::Statistics(_) | Page::Impact(_) => false,
        } {
            self.reload();
        }
        while let Some(loaded) = self.loader.try_recv() {
            match &mut self.page {
                Page::Blame(b) => b.view.store(loaded),
                Page::History(h) => match loaded {
                    Loaded::Blame(..) | Loaded::Revision(..) => h.blame.store(loaded),
                    other => h.store(other),
                },
                Page::Stash(s) => s.store(loaded),
                // They read for themselves.
                Page::Commit(_)
                | Page::Log(_)
                | Page::Patch(_)
                | Page::Statistics(_)
                | Page::Impact(_) => {}
            }
        }
        match &mut self.page {
            Page::History(h) => h.poll(),
            Page::Commit(c) => c.poll(),
            Page::Stash(s) => s.poll(),
            Page::Statistics(s) => s.poll(),
            Page::Impact(i) => i.poll(),
            // The patch view polls when it is drawn.
            Page::Blame(_) | Page::Log(_) | Page::Patch(_) => {}
        }
    }

    fn show(&mut self, ui: &mut Ui, class: ViewportClass) {
        let ctx = ui.ctx().clone();
        let native = class != ViewportClass::EmbeddedWindow;
        if self.closed {
            // A second pass of the frame that closed it must not drop it yet: eframe would get
            // the first pass's viewport list, which still has it.
            if native && ctx.current_pass_index() > 0 {
                release(&ctx);
            }
            return;
        }
        self.poll();
        // Coming back to the commit dialog: files may have changed meanwhile.
        if ctx.input(|i| i.focused) {
            if self.was_focused == Some(false)
                && let Page::Commit(c) = &mut self.page
            {
                c.refresh_on_focus();
            }
            self.was_focused = Some(true);
        } else if self.was_focused.is_some() {
            self.was_focused = Some(false);
        }
        // Embedded windows share the root's input: only the one on top takes the window's keys.
        self.layer = (!native).then(|| ui.layer_id());
        let keys = native || ctx.top_layer_id() == Some(ui.layer_id());
        // Escape closes an open menu first, not the window behind it.
        let menu_open = Popup::is_any_open(&ctx);
        // A dialog over the window takes Escape itself.
        let resolving = matches!(&self.page, Page::Commit(c) if c.is_covered());
        // A commit in progress keeps its window, and so does a stash command.
        let busy = match &self.page {
            Page::Commit(c) => {
                c.busy.is_some_and(|b| b == Busy::Committing)
                    || c.has_merge_tool()
                    || c.is_working()
            }
            Page::Stash(s) => s.is_busy(),
            _ => false,
        };
        // The boxes of the Stash window take the keyboard.
        let modal = matches!(&self.page, Page::Stash(s) if s.is_modal());
        if native && !busy && ui.input(|i| i.viewport().close_requested()) {
            self.closed = true;
        }
        if keys && !modal && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            self.reload();
            ctx.request_repaint();
        }
        // The commit dialog draws up to the edges of its window.
        let frame = match self.page {
            Page::Commit(_) | Page::Stash(_) | Page::Log(_) => egui::Frame::NONE,
            _ => widgets::content_frame(),
        };
        CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match &mut self.page {
                Page::Blame(b) => b.show(ui, &mut self.loader),
                Page::History(h) => h.show(ui, &mut self.loader, keys),
                Page::Commit(c) => commit_view::show(ui, c, keys),
                Page::Stash(s) => stash_view::show(ui, s, &mut self.loader, keys),
                Page::Log(l) => l.show(ui, keys),
                Page::Patch(p) => p.show(ui),
                Page::Statistics(s) => s.show(ui),
                Page::Impact(i) => i.show(ui),
            });
        // Each window names what it shows, which moves across renames.
        let title = match &self.page {
            Page::Blame(b) => blame_title(&b.key.path),
            Page::History(h) => h.title(),
            Page::Commit(c) => c.title(),
            Page::Stash(_) => tr_in("FormStash", "Stash").to_owned(),
            Page::Log(_) => tr(command_log_window::TITLE).to_owned(),
            Page::Patch(_) => tr(PATCH_TITLE).to_owned(),
            Page::Statistics(_) => tr("Statistics").to_owned(),
            Page::Impact(_) => tr("Impact").to_owned(),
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
            && !modal
            && !busy
            && !resolving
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
            self.stop_counting();
            self.gone.store(true, Ordering::Relaxed);
            if native {
                release(&ctx);
            }
            // The root forgets the window when it gets a frame.
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    /// What the plugins' windows read in the background is not needed any more.
    fn stop_counting(&self) {
        match &self.page {
            Page::Statistics(s) => s.cancel(),
            Page::Impact(i) => i.cancel(),
            _ => {}
        }
    }

    /// [`HistoryWindow::lanes`] of a File history window.
    fn lanes(&mut self) -> Option<Vec<(String, i32, i32)>> {
        match &mut self.page {
            Page::History(h) => h.lanes(),
            _ => None,
        }
    }

    fn reload(&mut self) {
        match &mut self.page {
            Page::Blame(b) => b.view.clear(),
            Page::History(h) => h.reload(),
            Page::Commit(c) => c.refresh(),
            Page::Stash(s) => s.refresh(),
            Page::Log(_) | Page::Patch(_) | Page::Statistics(_) | Page::Impact(_) => {}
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
    /// Work trees a commit dialog wrote to, for the main window to read again.
    written: Arc<Mutex<Vec<(PathBuf, bool)>>>,
    peers: Peers,
    /// The stash messages typed in Stash windows that were closed, by work tree: the next one
    /// starts with it.
    drafts: HashMap<PathBuf, String>,
    /// Whether the main window has an operation dialog up.
    blocked: Arc<AtomicBool>,
    /// What git and ssh ask for passwords in the commit windows' push, if not this program.
    askpass: Option<PathBuf>,
}

impl Windows {
    /// Open a window on the repository `info`.
    pub(crate) fn open(
        &mut self,
        ctx: &Context,
        info: &RepoInfo,
        refs: Option<Arc<RefsSnapshot>>,
        request: OpenRequest,
        config_dir: Option<ConfigDir>,
    ) {
        let viewport = self.new_viewport(ctx);
        let wake = Arc::clone(&viewport.wake);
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
                let history =
                    HistoryWindow::new(runner, info.root(), refs, request, config_dir, wake);
                (
                    history.title(),
                    HISTORY_SIZE,
                    Page::History(Box::new(history)),
                )
            }
        };
        let tree = info.root();
        self.push(ctx, viewport, title, size, MIN_SIZE, loader, page, tree);
    }

    /// Open a "View patch file" window, with `file` if one is given.
    pub(crate) fn open_patch(&mut self, ctx: &Context, info: &RepoInfo, file: Option<PathBuf>) {
        let viewport = self.new_viewport(ctx);
        let wake = Arc::clone(&viewport.wake);
        let loader = Loader::new(info.runner(), Arc::clone(&wake));
        let tree = info.root();
        let page = Page::Patch(Box::new(PatchView::new(tree, file, wake)));
        let title = tr(PATCH_TITLE).to_owned();
        self.push(
            ctx, viewport, title, PATCH_SIZE, MIN_SIZE, loader, page, tree,
        );
    }

    /// Open the commit dialog of the repository `info`, or bring the open one to the front.
    pub(crate) fn open_commit(
        &mut self,
        ctx: &Context,
        info: &RepoInfo,
        config_dir: Option<ConfigDir>,
    ) {
        let Some(work_tree) = info.work_tree.as_deref() else {
            return;
        };
        let open = self.open.iter().find(|(_, w)| {
            let w = lock(w);
            !w.closed && matches!(&w.page, Page::Commit(c) if c.work_tree() == work_tree)
        });
        if let Some((id, _)) = open {
            ctx.send_viewport_cmd_to(*id, ViewportCommand::Focus);
            return;
        }
        let viewport = self.new_viewport(ctx);
        let wake = Arc::clone(&viewport.wake);
        let written = wrote(ctx, viewport.id, work_tree, &self.peers, &self.written);
        let runner = info.runner();
        let loader = Loader::new(runner.clone(), Arc::clone(&wake));
        let askpass = self.askpass.clone();
        let commit = CommitWindow::new(runner, work_tree, config_dir, askpass, wake, written);
        let title = commit.title();
        let page = Page::Commit(Box::new(commit));
        self.push(
            ctx,
            viewport,
            title,
            COMMIT_SIZE,
            COMMIT_MIN_SIZE,
            loader,
            page,
            work_tree,
        );
    }

    /// Open the Stash window of the repository `info`, or show `start` in the open one and bring
    /// it to the front.
    pub(crate) fn open_stash(
        &mut self,
        ctx: &Context,
        info: &RepoInfo,
        config_dir: Option<ConfigDir>,
        start: StashStart,
    ) {
        let Some(work_tree) = info.work_tree.as_deref() else {
            return;
        };
        self.drop_closed();
        let open = self.open.iter().find(|(_, w)| {
            let w = lock(w);
            !w.closed && matches!(&w.page, Page::Stash(s) if s.work_tree() == work_tree)
        });
        if let Some((id, window)) = open {
            if let Page::Stash(s) = &mut lock(window).page
                && !s.is_modal()
            {
                s.go_to(start);
            }
            ctx.send_viewport_cmd_to(*id, ViewportCommand::Focus);
            ctx.request_repaint_of(*id);
            return;
        }
        let viewport = self.new_viewport(ctx);
        let wake = Arc::clone(&viewport.wake);
        let loader = Loader::new(info.runner(), Arc::clone(&wake));
        // Staged, stashed and applied changes move no ref: the status says it all.
        let changed: Wake = {
            let wrote = wrote(ctx, viewport.id, work_tree, &self.peers, &self.written);
            Arc::new(move || wrote(false))
        };
        let runner = info.runner();
        let links = Links {
            wake,
            changed,
            blocked: Arc::clone(&self.blocked),
        };
        let mut stash = StashWindow::new(runner, work_tree, config_dir, start, links);
        if let Some(draft) = self.drafts.remove(work_tree) {
            stash.message = draft;
        }
        let page = Page::Stash(Box::new(stash));
        self.push(
            ctx,
            viewport,
            tr_in("FormStash", "Stash").to_owned(),
            STASH_SIZE,
            STASH_MIN_SIZE,
            loader,
            page,
            work_tree,
        );
    }

    /// Open the Git command log, or bring the open one to the front. It belongs to no
    /// repository.
    pub(crate) fn open_command_log(&mut self, ctx: &Context) {
        let open = self.open.iter().find(|(_, w)| {
            let w = lock(w);
            !w.closed && matches!(w.page, Page::Log(_))
        });
        if let Some((id, _)) = open {
            ctx.send_viewport_cmd_to(*id, ViewportCommand::Focus);
            ctx.request_repaint_of(*id);
            return;
        }
        let viewport = self.new_viewport(ctx);
        // It reads nothing from a repository.
        let loader = Loader::new(GitRunner::new("/"), Arc::clone(&viewport.wake));
        self.push(
            ctx,
            viewport,
            tr(command_log_window::TITLE).to_owned(),
            command_log_window::SIZE,
            MIN_SIZE,
            loader,
            Page::Log(Box::default()),
            Path::new(""),
        );
    }

    /// Bring the open window that `is_it` to the front; `false` if there is none.
    fn focus(&self, ctx: &Context, is_it: impl Fn(&Page) -> bool) -> bool {
        let open = self.open.iter().find(|(_, w)| {
            let w = lock(w);
            !w.closed && is_it(&w.page)
        });
        if let Some((id, _)) = open {
            ctx.send_viewport_cmd_to(*id, ViewportCommand::Focus);
            ctx.request_repaint_of(*id);
        }
        open.is_some()
    }

    /// Open the Statistics window of the repository `info`, or bring the open one to the front.
    pub(crate) fn open_statistics(
        &mut self,
        ctx: &Context,
        info: &RepoInfo,
        runner: GitRunner,
        prefs: StatisticsPrefs,
    ) {
        let tree = info.root();
        if self.focus(
            ctx,
            |page| matches!(page, Page::Statistics(s) if s.work_tree() == tree),
        ) {
            return;
        }
        let viewport = self.new_viewport(ctx);
        let wake = Arc::clone(&viewport.wake);
        let loader = Loader::new(runner.clone(), Arc::clone(&wake));
        let bare = info.work_tree.is_none();
        let window = StatisticsWindow::new(runner, tree, bare, prefs, wake);
        self.push(
            ctx,
            viewport,
            tr("Statistics").to_owned(),
            STATISTICS_SIZE,
            STATISTICS_MIN_SIZE,
            loader,
            Page::Statistics(Box::new(window)),
            tree,
        );
    }

    /// Open the Impact window of the repository `info`, or bring the open one to the front.
    pub(crate) fn open_impact(&mut self, ctx: &Context, info: &RepoInfo, runner: GitRunner) {
        let tree = info.root();
        if self.focus(
            ctx,
            |page| matches!(page, Page::Impact(i) if i.work_tree() == tree),
        ) {
            return;
        }
        let viewport = self.new_viewport(ctx);
        let wake = Arc::clone(&viewport.wake);
        let loader = Loader::new(runner.clone(), Arc::clone(&wake));
        let bare = info.work_tree.is_none();
        let window = ImpactWindow::new(runner, tree, bare, wake);
        self.push(
            ctx,
            viewport,
            tr("Impact").to_owned(),
            IMPACT_SIZE,
            MIN_SIZE,
            loader,
            Page::Impact(Box::new(window)),
            tree,
        );
    }

    /// Whether the window of a plugin reads in the background.
    pub(crate) fn is_counting(&self) -> bool {
        self.open.iter().any(|(_, w)| match &lock(w).page {
            Page::Statistics(s) => s.is_counting(),
            Page::Impact(i) => i.is_reading(),
            _ => false,
        })
    }

    /// Forget the closed windows, but keep what was typed in a Stash window.
    fn drop_closed(&mut self) {
        let drafts = &mut self.drafts;
        self.open.retain(|(_, w)| {
            let w = lock(w);
            if w.closed
                && let Page::Stash(s) = &w.page
            {
                drafts.insert(s.work_tree().to_owned(), s.message.clone());
            }
            !w.closed
        });
    }

    /// Whether an embedded window lies on top: the keys they share with the main window are
    /// its own then.
    pub(crate) fn is_on_top(&self, ctx: &Context) -> bool {
        let top = ctx.top_layer_id();
        self.open
            .iter()
            .any(|(_, window)| lock(window).layer.is_some_and(|l| Some(l) == top))
    }

    /// Say whether the main window has an operation dialog up.
    pub(crate) fn set_blocked(&mut self, ctx: &Context, blocked: bool) {
        if self.blocked.swap(blocked, Ordering::Relaxed) != blocked {
            for (id, window) in &self.open {
                if matches!(lock(window).page, Page::Stash(_)) {
                    ctx.request_repaint_of(*id);
                }
            }
        }
    }

    /// The settings changed: the Stash and commit windows read theirs again.
    pub(crate) fn reload_prefs(&mut self, ctx: &Context) {
        for (id, window) in &self.open {
            match &mut lock(window).page {
                Page::Stash(stash) => stash.reload_prefs(),
                Page::Commit(commit) => commit.reload_prefs(),
                Page::Blame(_)
                | Page::History(_)
                | Page::Log(_)
                | Page::Patch(_)
                | Page::Statistics(_)
                | Page::Impact(_) => continue,
            }
            ctx.request_repaint_of(*id);
        }
    }

    /// See [`crate::GitExtApp::set_askpass_program`].
    pub(crate) fn set_askpass(&mut self, program: PathBuf) {
        self.askpass = Some(program);
    }

    /// The application ends: stop the pushes of the commit windows.
    pub(crate) fn shutdown(&mut self) {
        for (_, window) in &self.open {
            let mut window = lock(window);
            window.stop_counting();
            if let Page::Commit(c) = &mut window.page {
                c.shutdown();
            }
        }
    }

    /// Whether a Stash window runs a command or reads the repository.
    pub(crate) fn is_stash_pending(&self) -> bool {
        self.open
            .iter()
            .any(|(_, w)| matches!(&lock(w).page, Page::Stash(s) if s.is_busy() || s.is_reading()))
    }

    /// Whether the user has a commit dialog or the Stash window open.
    pub(crate) fn is_working(&self) -> bool {
        self.open.iter().any(|(_, w)| {
            let w = lock(w);
            !w.closed && matches!(w.page, Page::Commit(_) | Page::Stash(_))
        })
    }

    /// Whether a command of a Stash window is running.
    pub(crate) fn is_stash_busy(&self) -> bool {
        self.open
            .iter()
            .any(|(_, w)| matches!(&lock(w).page, Page::Stash(s) if s.is_busy()))
    }

    /// The work trees a commit dialog or the Stash window changed since the last call; `true` for
    /// a new commit, `false` if the refs are as they were.
    pub(crate) fn take_written(&mut self) -> Vec<(PathBuf, bool)> {
        std::mem::take(&mut self.written.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The app exits: keep what was typed.
    pub(crate) fn save_messages(&self) {
        for (_, window) in &self.open {
            if let Page::Commit(c) = &lock(window).page {
                c.save_message();
            }
        }
    }

    /// The viewport of the next window.
    fn new_viewport(&mut self, ctx: &Context) -> NewViewport {
        self.opened += 1;
        let id = ViewportId::from_hash_of(("gitext-file-window", self.opened));
        let ctx = ctx.clone();
        let gone = Arc::new(AtomicBool::new(false));
        let closed = Arc::clone(&gone);
        let wake: Wake = Arc::new(move || {
            if closed.load(Ordering::Relaxed) {
                return;
            }
            ctx.request_repaint_of(id);
            // An embedded window is drawn by the root.
            if ctx.embed_viewports() {
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        });
        NewViewport { id, wake, gone }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        ctx: &Context,
        viewport: NewViewport,
        title: String,
        size: [f32; 2],
        min_size: [f32; 2],
        loader: Loader,
        page: Page,
        work_tree: &Path,
    ) {
        let outdated = Arc::new(Outdated::default());
        {
            let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
            peers.retain(|(_, _, outdated)| outdated.strong_count() > 0);
            let entry = (
                viewport.id,
                work_tree.to_path_buf(),
                Arc::downgrade(&outdated),
            );
            peers.push(entry);
        }
        let window = FileWindow {
            outdated,
            layer: None,
            was_focused: None,
            title,
            size,
            min_size,
            loader,
            page,
            closed: false,
            gone: viewport.gone,
        };
        self.open.push((viewport.id, Arc::new(Mutex::new(window))));
        ctx.request_repaint();
    }

    /// Show every window; must run in each frame of the root viewport.
    pub(crate) fn show(&mut self, ctx: &Context) {
        self.drop_closed();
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
            let mut window = lock(window);
            if !window.closed {
                window.reload();
            }
        }
    }

    /// [`HistoryWindow::lanes`] of the newest File history window.
    pub(crate) fn history_lanes(&self) -> Option<Vec<(String, i32, i32)>> {
        let open = self.open.iter().rev().map(|(_, w)| lock(w));
        open.filter(|w| !w.closed).find_map(|mut w| w.lanes())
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

#[cfg(test)]
mod tests {
    use egui::{Event, RawInput, ViewportEvent, ViewportInfo};

    use super::*;

    /// One frame of the viewport `id` alone, as eframe runs it.
    fn frame(
        ctx: &Context,
        id: ViewportId,
        events: Vec<Event>,
        close: bool,
        ui: &dyn Fn(&mut Ui),
    ) -> egui::FullOutput {
        let mut info = ViewportInfo::default();
        if close {
            info.events.push(ViewportEvent::Close);
        }
        let mut input = RawInput {
            viewport_id: id,
            events,
            ..Default::default()
        };
        input.viewports.insert(ViewportId::ROOT, Default::default());
        input.viewports.insert(id, info);
        ctx.run_ui(input, |root| ui(root))
    }

    /// Open a Blame window in a root frame, then run frames of that window only, the first with
    /// `events` or a close request. Returns whether egui still has its viewport after each.
    fn child_frames(events: Vec<Event>, close: bool, discard: bool) -> Vec<bool> {
        let ctx = Context::default();
        ctx.set_embed_viewports(false);
        gitext_ui::fonts::install(&ctx);
        gitext_ui::theme::apply(&ctx, gitext_ui::theme::Theme::Light);
        let dir = std::env::temp_dir().join("gitextrust-no-such-repository");
        let info = RepoInfo {
            work_tree: Some(dir.clone()),
            git_dir: dir.join(".git"),
            common_dir: dir.join(".git"),
            object_format: gitext_git::ObjectFormat::Sha1,
        };
        let request = OpenRequest {
            kind: WindowKind::Blame,
            commit: ObjectId::from_bytes([0xab; 20]),
            path: "a.txt".into(),
            path_kind: PathKind::File,
        };
        let windows = Mutex::new(Windows::default());
        windows
            .lock()
            .unwrap()
            .open(&ctx, &info, None, request, None);
        let id = windows.lock().unwrap().open[0].0;
        let mut output = frame(&ctx, ViewportId::ROOT, Vec::new(), false, &|ui| {
            windows.lock().unwrap().show(ui.ctx());
        });
        let mut alive = Vec::new();
        for i in 0..4 {
            let Some(viewport) = output.viewport_output.get(&id) else {
                alive.push(false);
                continue;
            };
            let callback = viewport
                .viewport_ui_cb
                .clone()
                .expect("a deferred viewport");
            output.textures_delta.clear();
            let first = i == 1;
            let events = if first { events.clone() } else { Vec::new() };
            output = frame(&ctx, id, events, first && close, &|ui| {
                callback(ui);
                if first && discard {
                    ui.ctx().request_discard("test");
                }
            });
            alive.push(output.viewport_output.contains_key(&id));
        }
        output.textures_delta.clear();
        alive
    }

    fn escape() -> Vec<Event> {
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    }

    #[test]
    fn a_window_stays_while_nothing_closes_it() {
        assert_eq!(child_frames(Vec::new(), false, false), [true; 4]);
    }

    #[test]
    fn escape_drops_the_window_without_a_root_frame() {
        assert_eq!(
            child_frames(escape(), false, false),
            [true, true, false, false]
        );
    }

    #[test]
    fn a_close_request_drops_the_window_without_a_root_frame() {
        assert_eq!(
            child_frames(Vec::new(), true, false),
            [true, true, false, false]
        );
    }

    #[test]
    fn a_frame_with_two_passes_drops_the_window_in_the_next_one() {
        assert_eq!(
            child_frames(escape(), false, true),
            [true, true, false, false]
        );
    }
}
