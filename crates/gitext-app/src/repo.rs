//! A loaded repository: the streamed history, the revision graph, refs and the selection.
//!
//! This is the app side of `gitext-git`'s [`LogTask`]: events are drained once per frame
//! ([`RepoView::pump`]), revisions are added to the graph in log order, and rows are built lazily
//! for the visible range only ([`RepoView::prepare_rows`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gitext_git::{
    BisectState, CommandCache, GitRef, GitRunner, LogEvent, LogFilter, LogOptions, LogTask,
    ObjectId, OperationPaths, OperationState, RefKind, RefsSnapshot, RepoInfo, Revision, SortOrder,
    Stash, StatusOptions, WorkTreeStatus, bisect_state, disabled_remotes, list_branches,
    list_remotes, list_stashes, operation_paths, operation_state_in, read_revision, status,
};
use gitext_graph::{GraphConfig, RevisionGraph};
use gitext_ui::theme::LANE_COLOR_COUNT;

use crate::artificial::{Artificial, ChangeCounts, INDEX_ID, is_artificial};
use crate::browse::Browse;
use crate::config::strip_password;
use crate::submodule_tree::Submodules;
use crate::tag_notes::TagNotes;

/// Rows built beyond the last visible one. The graph needs up to 60 look-ahead rows while the log
/// is still loading (`cached_count` lags `cache_to` by that much), so keep a margin above it.
pub const ROW_MARGIN: usize = 100;
/// Most rows built in one frame when jumping far down (keeps a frame short).
pub const ROWS_PER_FRAME: usize = 1000;

/// The ancestors of HEAD and of the selection that a filtered list is asked about, to put the
/// working directory rows and the selection next to the nearest one listed (as GE).
#[derive(Debug, Default)]
struct Ancestors {
    head: Vec<ObjectId>,
    selected: Vec<ObjectId>,
}

/// A filtered log that has arrived, waiting for the [`Ancestors`].
struct Finishing {
    count: usize,
    parse_errors: usize,
    rx: Receiver<Ancestors>,
}

/// `id` and what it descends from, nearest first. GE asks for no more than these.
fn ancestors_of(runner: &GitRunner, id: ObjectId) -> Vec<ObjectId> {
    let args = ["rev-list", "--max-count=50", &id.to_hex(), "--"];
    let out = runner.run_ok(args).map(|o| o.stdout).unwrap_or_default();
    out.split(|&b| b == b'\n')
        .filter_map(ObjectId::from_hex)
        .collect()
}

/// How far the log reading got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadState {
    /// git is still delivering commits.
    Loading,
    /// All commits arrived.
    Finished {
        /// Number of commits.
        count: usize,
        /// Malformed records that were skipped.
        parse_errors: usize,
    },
    /// Reading failed (message for the status bar).
    Failed(String),
}

/// A node of the ref tree in the left panel.
#[derive(Clone, Debug, Default)]
pub struct RefNode {
    /// Last path segment shown for the node.
    pub name: String,
    /// Child folders and leaves (folders first, then by name).
    pub children: Vec<RefNode>,
    /// For leaves: the ref.
    pub leaf: Option<Arc<GitRef>>,
    /// Number of leaves in this subtree (1 for a leaf), computed once by `RefTree::build`.
    leaves: usize,
}

impl RefNode {
    fn insert(&mut self, path: &[&str], r: &Arc<GitRef>) {
        let Some((first, rest)) = path.split_first() else {
            return;
        };
        let idx = match self
            .children
            .iter()
            .position(|c| c.name == *first && (rest.is_empty() == c.leaf.is_some()))
        {
            Some(i) => i,
            None => {
                self.children.push(RefNode {
                    name: (*first).to_owned(),
                    ..Default::default()
                });
                self.children.len() - 1
            }
        };
        if rest.is_empty() {
            self.children[idx].leaf = Some(Arc::clone(r));
        } else {
            self.children[idx].insert(rest, r);
        }
    }

    /// Sort children (folders first, then by name) and cache the leaf counts, recursively.
    fn finish(&mut self) {
        self.children
            .sort_by(|a, b| (a.leaf.is_some(), &a.name).cmp(&(b.leaf.is_some(), &b.name)));
        for c in &mut self.children {
            c.finish();
        }
        self.leaves = if self.leaf.is_some() {
            1
        } else {
            self.children.iter().map(|c| c.leaves).sum()
        };
    }

    /// Number of leaves below (or 1 for a leaf); cached when the tree is built.
    pub fn leaf_count(&self) -> usize {
        self.leaves
    }
}

/// Branches, remotes and tags of a repository as trees, for the left panel.
#[derive(Clone, Debug, Default)]
pub struct RefTree {
    /// Local branches.
    pub branches: RefNode,
    /// Remote-tracking branches, grouped by remote (first level = remote name).
    pub remotes: RefNode,
    /// Tags.
    pub tags: RefNode,
}

impl RefTree {
    /// Build the trees from a snapshot. Remote `HEAD` symrefs, stashes and other refs are left out.
    pub fn build(refs: &RefsSnapshot) -> Self {
        let mut tree = RefTree::default();
        for r in &refs.refs {
            let target = match r.kind {
                RefKind::LocalBranch => &mut tree.branches,
                RefKind::RemoteBranch if !r.is_remote_head() => &mut tree.remotes,
                RefKind::Tag => &mut tree.tags,
                _ => continue,
            };
            let parts: Vec<&str> = r.short_name().split('/').collect();
            target.insert(&parts, r);
        }
        tree.branches.finish();
        tree.remotes.finish();
        tree.tags.finish();
        tree
    }
}

/// How far a local branch is from its upstream (`git for-each-ref`'s `upstream:track`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracking {
    /// The local branch, without `refs/heads/`.
    pub branch: String,
    /// Its upstream, e.g. `origin/main`.
    pub upstream: String,
    /// `None` if the upstream no longer exists.
    pub ahead_behind: Option<(u32, u32)>,
}

impl Tracking {
    /// GE's `AheadBehindData.ToDisplay`: `2↑ 1↓`, `0↑↓` when level, `✖` when gone (GE writes
    /// U+2717, which none of the bundled fonts has). `reverse` is the view from the remote
    /// branch.
    pub fn display(&self, reverse: bool) -> String {
        let Some((ahead, behind)) = self.ahead_behind else {
            return "✖".to_owned();
        };
        let (up, down) = if reverse {
            ('↓', '↑')
        } else {
            ('↑', '↓')
        };
        match (ahead, behind) {
            (0, 0) => format!("0{up}{down}"),
            (ahead, 0) => format!("{ahead}{up}"),
            (0, behind) => format!("{behind}{down}"),
            (ahead, behind) => format!("{ahead}{up} {behind}{down}"),
        }
    }
}

/// What the tracking thread reads.
#[derive(Clone, Debug, Default)]
pub struct Upstreams {
    /// The local branches that have an upstream.
    pub branches: Vec<Tracking>,
    /// How many remotes are configured.
    pub remotes: usize,
    /// The active and the inactive remotes, for the menus of the side panel.
    pub remote_nodes: Vec<RemoteNode>,
}

/// A remote as the side panel shows it.
#[derive(Clone, Debug)]
pub struct RemoteNode {
    pub name: String,
    /// Inactive: hidden from git (GE's "Inactive" folder).
    pub disabled: bool,
    /// Its fetch URL without any password, if a browser can open it.
    pub web_url: Option<String>,
}

/// Whether a remote may be deactivated (`[-remote "name"]`). [`disabled_remotes`] asks the
/// repository's own `config` without its includes, so that file says it all; git need not be
/// started when it has no such section.
fn may_have_disabled_remotes(info: &RepoInfo) -> bool {
    std::fs::read(info.common_dir.join("config")).is_ok_and(|text| {
        text.to_ascii_lowercase()
            .windows(7)
            .any(|w| w == b"-remote")
    })
}

/// Whether there can be a stash to list: `refs/stash`, loose or packed. A reftable repository
/// has neither file, so git is asked.
fn may_have_stash(info: &RepoInfo) -> bool {
    let common = &info.common_dir;
    common.join("reftable").is_dir()
        || common.join("refs/stash").exists()
        || std::fs::read(common.join("packed-refs")).is_ok_and(|refs| {
            refs.split(|&b| b == b'\n')
                .any(|line| line.ends_with(b" refs/stash"))
        })
}

fn read_upstreams(runner: &GitRunner, info: &RepoInfo) -> Option<Upstreams> {
    let branches = list_branches(runner)
        .ok()?
        .into_iter()
        .filter(|b| !b.is_remote)
        .filter_map(|b| {
            Some(Tracking {
                branch: b.name,
                upstream: b.upstream?,
                ahead_behind: b.ahead_behind,
            })
        })
        .collect();
    let remotes = list_remotes(runner).ok()?;
    let mut remote_nodes: Vec<RemoteNode> = remotes
        .iter()
        .map(|r| RemoteNode {
            name: r.name.clone(),
            disabled: false,
            web_url: ["http://", "https://"]
                .iter()
                .any(|scheme| r.fetch_url.starts_with(scheme))
                .then(|| strip_password(&r.fetch_url)),
        })
        .collect();
    let disabled = if may_have_disabled_remotes(info) {
        disabled_remotes(runner).unwrap_or_default()
    } else {
        Vec::new()
    };
    remote_nodes.extend(disabled.into_iter().map(|name| RemoteNode {
        name,
        disabled: true,
        web_url: None,
    }));
    Some(Upstreams {
        branches,
        remotes: remotes.len(),
        remote_nodes,
    })
}

/// What the status thread reads: the changes, and who a new commit would be by.
struct WorkState {
    status: Result<WorkTreeStatus, String>,
    user: (String, String),
    /// `None` if git could not list them.
    stashes: Option<Vec<Stash>>,
    operation: Option<OperationState>,
    autostash: bool,
    bisect: Option<BisectState>,
}

/// Whether an autostash waits that no merge in progress will apply.
fn autostash_waits(runner: &GitRunner, info: &RepoInfo) -> bool {
    // Asked on every refresh: git only when a file says so. A repository with the reftable
    // format has no such file.
    (info.git_dir.join("MERGE_AUTOSTASH").exists() || info.common_dir.join("reftable").is_dir())
        && gitext_git::pending_autostash(runner).is_ok_and(|id| id.is_some())
}

/// The bisect in progress. Asked on every refresh: git only when its file says so.
fn read_bisect(runner: &GitRunner, info: &RepoInfo) -> Option<BisectState> {
    if !info.git_dir.join("BISECT_START").exists() {
        return None;
    }
    bisect_state(runner).ok().flatten()
}

/// `user.name` and `user.email`, with one call.
fn read_user(runner: &GitRunner) -> (String, String) {
    let out = runner.run(["config", "-z", "--get-regexp", r"^user\.(name|email)$"]);
    let out = out.map(|out| out.stdout).unwrap_or_default();
    let mut user = (String::new(), String::new());
    // `key LF value NUL`, the one that counts last.
    for record in String::from_utf8_lossy(&out).split('\0') {
        let (key, value) = record.split_once('\n').unwrap_or((record, ""));
        match key {
            "user.name" => value.trim_end().clone_into(&mut user.0),
            "user.email" => value.trim_end().clone_into(&mut user.1),
            _ => {}
        }
    }
    user
}

/// The operation in progress. Where git keeps the files that tell is asked once.
fn read_operation(runner: &GitRunner, paths: &OnceLock<OperationPaths>) -> Option<OperationState> {
    if paths.get().is_none()
        && let Ok(found) = operation_paths(runner)
    {
        let _ = paths.set(found);
    }
    operation_state_in(runner, paths.get()?).ok().flatten()
}

fn read_work_state(
    runner: &GitRunner,
    info: &RepoInfo,
    paths: &OnceLock<OperationPaths>,
) -> WorkState {
    // A bare repository has no status, stash or operation, only the configured user.
    if info.is_bare() {
        return WorkState {
            status: Err(String::new()),
            user: read_user(runner),
            stashes: None,
            autostash: false,
            operation: None,
            bisect: None,
        };
    }
    let operation = read_operation(runner, paths);
    WorkState {
        status: status(runner, &StatusOptions::default()).map_err(|e| e.to_string()),
        user: read_user(runner),
        stashes: if may_have_stash(info) {
            list_stashes(runner).ok()
        } else {
            Some(Vec::new())
        },
        autostash: operation.is_none() && autostash_waits(runner, info),
        operation,
        bisect: read_bisect(runner, info),
    }
}

/// The status of the work tree and what the grid shows of it.
#[derive(Default)]
struct Work {
    /// The last one read; `None` until then, or if git failed.
    status: Option<Arc<WorkTreeStatus>>,
    /// Change counts of the working directory and the index.
    counts: Option<[ChangeCounts; 2]>,
    /// `user.name` and `user.email`.
    user: (String, String),
    /// The merge, rebase, cherry-pick or revert in progress.
    operation: Option<OperationState>,
    /// An autostash waits that nothing in progress will apply.
    autostash: bool,
    /// The bisect in progress.
    bisect: Option<BisectState>,
    /// The read in progress.
    rx: Option<Receiver<WorkState>>,
    /// Asked for again while reading: what is being read may be old already.
    again: bool,
}

/// Result of loading one commit with its full message.
type DetailResult = (ObjectId, Result<Option<Revision>, String>);

/// Loads the full commit (`git log -1`) of the selected revision off the UI thread.
pub struct DetailLoader {
    cache: Arc<CommandCache>,
    tx: Sender<DetailResult>,
    rx: Receiver<DetailResult>,
    /// The most recently completed load.
    pub loaded: Option<DetailResult>,
}

impl DetailLoader {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            cache: Arc::new(CommandCache::default()),
            tx,
            rx,
            loaded: None,
        }
    }

    fn request(&self, runner: &GitRunner, id: ObjectId, wake: impl Fn() + Send + 'static) {
        let runner = runner.clone();
        let cache = Arc::clone(&self.cache);
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("git-detail".into())
            .spawn(move || {
                let result = read_revision(&runner, &cache, &id, true).map_err(|e| e.to_string());
                let _ = tx.send((id, result));
                wake();
            });
        drop(spawned);
    }

    fn poll(&mut self) {
        while let Ok(item) = self.rx.try_recv() {
            self.loaded = Some(item);
        }
    }

    /// The full revision for `id`, if it has been loaded.
    pub fn full(&self, id: &ObjectId) -> Option<&Revision> {
        match &self.loaded {
            Some((loaded_id, Ok(Some(rev)))) if loaded_id == id => Some(rev),
            _ => None,
        }
    }
}

/// One open repository and everything shown for it.
pub struct RepoView {
    /// Where the repository is.
    pub info: RepoInfo,
    runner: GitRunner,
    task: Option<LogTask>,
    /// What the log is read with: the revision filters and the limit.
    options: LogOptions,
    /// The order of the list and whether the stashes are in it, from the View menu; they go
    /// into `options` when the log is read.
    list_view: (SortOrder, bool),
    /// "Highlight selected branch" is in effect, until the history is read again.
    pub(crate) highlighted: bool,
    finishing: Option<Finishing>,
    reveal_selection: bool,
    rx: Receiver<LogEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Refs of the last load.
    pub refs: Option<Arc<RefsSnapshot>>,
    /// Ref trees for the left panel.
    pub ref_tree: RefTree,
    /// Ahead and behind counts; those of the previous load until the new ones arrive.
    pub upstreams: Option<Upstreams>,
    /// The stash list, newest first; read with the status.
    pub(crate) stashes: Arc<Vec<Stash>>,
    /// The messages of the annotated tags of the selected commit.
    pub(crate) tag_notes: TagNotes,
    upstreams_rx: Receiver<Upstreams>,
    /// Revisions in arrival (log) order.
    pub revisions: Vec<Revision>,
    index: HashMap<ObjectId, usize>,
    /// Whether the history gets the working directory and commit index rows.
    show_artificial: bool,
    /// Whether this load has them already.
    artificial_added: bool,
    work: Work,
    /// Kept for the reads of the status.
    operation_paths: Arc<OnceLock<OperationPaths>>,
    /// The lane layout.
    pub graph: RevisionGraph<ObjectId>,
    /// Loading progress.
    pub state: LoadState,
    /// The selected commit.
    pub selected: Option<ObjectId>,
    selected_row: Option<usize>,
    selected_row_stale: bool,
    /// Full-message loader for the Commit tab.
    pub detail: DetailLoader,
    /// What the Diff and File tree tabs have read and selected.
    pub(crate) browse: Browse,
    /// The submodules, read with the log.
    pub(crate) submodules: Submodules,
    /// Rows `0..built` were passed to `cache_to`.
    built: usize,
    started: Instant,
    /// Time from start until the first batch arrived.
    pub first_batch_after: Option<Duration>,
    /// The list being read beside the one shown ([`Self::reload_quietly`]).
    quiet: Option<Box<RepoView>>,
    /// The list was swapped for that one: the grid keeps its place.
    replaced: bool,
}

pub(crate) fn new_graph() -> RevisionGraph<ObjectId> {
    RevisionGraph::new(GraphConfig {
        lane_color_count: LANE_COLOR_COUNT as u32,
        ..Default::default()
    })
}

impl RepoView {
    /// Start loading `info`. `wake` is called from background threads when there is something to
    /// draw. With `show_artificial` the working directory and commit index are listed above the
    /// checked-out commit.
    pub fn open(
        info: RepoInfo,
        show_artificial: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::open_filtered(info, show_artificial, LogOptions::default(), wake)
    }

    /// [`Self::open`] with the revision filters that are already set.
    pub(crate) fn open_filtered(
        info: RepoInfo,
        show_artificial: bool,
        options: LogOptions,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let mut view = Self::unread(info, show_artificial, options, Arc::new(wake));
        view.start_log();
        view
    }

    /// A view that has read nothing yet.
    fn unread(
        info: RepoInfo,
        show_artificial: bool,
        options: LogOptions,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let runner = info.runner();
        // The rows are about the working directory and the index.
        let show_artificial = show_artificial && !info.is_bare();
        let (_, rx) = mpsc::channel();
        let browse = Browse::new(runner.clone(), Arc::clone(&wake));
        RepoView {
            browse,
            submodules: Submodules::default(),
            info,
            runner,
            task: None,
            list_view: (options.sort, options.stashes),
            highlighted: false,
            options,
            finishing: None,
            reveal_selection: false,
            rx,
            wake,
            refs: None,
            ref_tree: RefTree::default(),
            upstreams: None,
            stashes: Arc::default(),
            tag_notes: TagNotes::default(),
            upstreams_rx: mpsc::channel().1,
            revisions: Vec::new(),
            index: HashMap::new(),
            show_artificial,
            artificial_added: false,
            work: Work::default(),
            operation_paths: Arc::default(),
            graph: new_graph(),
            state: LoadState::Loading,
            selected: None,
            selected_row: None,
            selected_row_stale: false,
            detail: DetailLoader::new(),
            built: 0,
            started: Instant::now(),
            first_batch_after: None,
            quiet: None,
            replaced: false,
        }
    }

    /// Read the commits, the upstreams and the status.
    fn start_log(&mut self) {
        self.start_list();
        self.start_upstreams();
        self.submodules.load(&self.info, &self.runner, &self.wake);
        // A read that is under way may be older than what made the log be read again.
        self.work.rx = None;
        self.refresh_status();
    }

    /// Read how far the branches are from their upstreams.
    fn start_upstreams(&mut self) {
        // A fresh channel, so stale upstreams can never arrive.
        let (tx, rx) = mpsc::channel();
        self.upstreams_rx = rx;
        let (runner, wake) = (self.runner.clone(), Arc::clone(&self.wake));
        let info = self.info.clone();
        let spawned = std::thread::Builder::new()
            .name("git-upstreams".into())
            .spawn(move || {
                if let Some(upstreams) = read_upstreams(&runner, &info) {
                    let _ = tx.send(upstreams);
                    wake();
                }
            });
        drop(spawned);
    }

    /// Read the commits again while the list stays as it is: what a background fetch brought.
    /// [`Self::take_quiet_reload`] shows it once it is read.
    pub(crate) fn reload_quietly(&mut self) {
        let mut next = Self::unread(
            self.info.clone(),
            self.show_artificial,
            self.options.clone(),
            Arc::clone(&self.wake),
        );
        next.selected = self.selected;
        next.start_list();
        self.quiet = Some(Box::new(next));
    }

    pub(crate) fn quiet_reload_ready(&self) -> bool {
        self.quiet
            .as_ref()
            .is_some_and(|q| !q.is_loading() && q.finishing.is_none())
    }

    /// Put the list read quietly in the place of the one shown. The selection stays.
    pub(crate) fn take_quiet_reload(&mut self) {
        let Some(mut next) = self.quiet.take() else {
            return;
        };
        // A read that failed leaves what there is.
        if matches!(next.state, LoadState::Failed(_)) {
            return;
        }
        std::mem::swap(&mut self.graph, &mut next.graph);
        std::mem::swap(&mut self.revisions, &mut next.revisions);
        std::mem::swap(&mut self.index, &mut next.index);
        std::mem::swap(&mut self.state, &mut next.state);
        self.refs = next.refs.take();
        self.ref_tree = std::mem::take(&mut next.ref_tree);
        self.artificial_added = next.artificial_added;
        // As far down as the old rows were built, at once: the view may be there.
        self.built = self.built.min(self.graph.count().saturating_sub(1));
        self.graph.cache_to(self.built, self.built);
        self.selected_row = None;
        self.selected_row_stale = self.selected.is_some();
        self.start_upstreams();
        self.refresh_status();
        if self.is_filtered() {
            self.keep_selection_listed(&Ancestors::default());
        }
        self.replaced = true;
    }

    /// Whether the list was just swapped by [`Self::take_quiet_reload`]. True once.
    pub(crate) fn take_replaced(&mut self) -> bool {
        std::mem::take(&mut self.replaced)
    }

    /// Read the commits, with the refs, in the background.
    fn start_list(&mut self) {
        // Cancel the old reader, then use a fresh channel so stale events can never arrive.
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        self.finishing = None;
        let (tx, rx) = mpsc::channel();
        self.rx = rx;
        let wake = Arc::clone(&self.wake);
        let mut options = self.options.clone();
        (options.sort, options.stashes) = self.list_view;
        self.task = Some(LogTask::spawn(
            self.runner.clone(),
            options,
            tx,
            move || wake(),
        ));
        self.state = LoadState::Loading;
        self.started = Instant::now();
        self.first_batch_after = None;
    }

    /// List the commits `options` asks for. The refs, the status and the selection stay.
    pub(crate) fn set_log_options(&mut self, options: LogOptions) {
        self.options = options;
        self.quiet = None;
        self.clear_list();
        self.reveal_selection = true;
        self.start_list();
    }

    /// Order the list by `sort`, with or without the stash entries.
    pub(crate) fn set_list_view(&mut self, sort: SortOrder, stashes: bool) {
        if self.list_view != (sort, stashes) {
            self.list_view = (sort, stashes);
            self.clear_list();
            self.reveal_selection = true;
            self.start_list();
        }
    }

    /// Gray everything but the branch of the selected commit.
    pub(crate) fn highlight_selected_branch(&mut self) {
        if let Some(id) = self.selected {
            self.graph.highlight_branch(&id);
            self.highlighted = true;
        }
    }

    /// Whether commits may be missing from the list because of a filter or the limit.
    pub fn is_filtered(&self) -> bool {
        self.options.max_count.is_some() || self.options.filter != LogFilter::default()
    }

    /// Whether the list has just been filtered anew and its selection wants to be scrolled to.
    /// True once, when the list is complete.
    pub(crate) fn take_reveal(&mut self) -> bool {
        !self.is_loading() && std::mem::take(&mut self.reveal_selection)
    }

    /// Read the status of the work tree again (the rows' counts, their files and patches and the
    /// Commit button). The history stays as it is.
    pub fn refresh_status(&mut self) {
        if self.work.rx.is_some() {
            self.work.again = true;
            return;
        }
        self.work.again = false;
        let (tx, rx) = mpsc::channel();
        let (runner, wake) = (self.runner.clone(), Arc::clone(&self.wake));
        let info = self.info.clone();
        let paths = Arc::clone(&self.operation_paths);
        let spawned = std::thread::Builder::new()
            .name("git-status".into())
            .spawn(move || {
                let _ = tx.send(read_work_state(&runner, &info, &paths));
                wake();
            });
        self.work.rx = spawned.is_ok().then_some(rx);
    }

    /// Take over a finished status read.
    fn poll_status(&mut self) -> bool {
        let Some(read) = self.work.rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return false;
        };
        self.work.rx = None;
        let (status, error) = match read.status {
            Ok(status) => (Some(Arc::new(status)), None),
            Err(error) => (None, Some(error)),
        };
        self.work.status = status;
        self.work.counts = self.work.status.as_deref().map(|s| {
            [Artificial::WorkTree, Artificial::Index].map(|which| ChangeCounts::of(s, which))
        });
        self.work.user = read.user;
        if let Some(stashes) = read.stashes {
            self.stashes = Arc::new(stashes);
        }
        self.work.operation = read.operation;
        self.work.autostash = read.autostash;
        self.work.bisect = read.bisect;
        let shown = self.work.status.as_deref();
        self.browse
            .set_status(shown.ok_or_else(|| error.unwrap_or_default()));
        if self.work.again {
            self.refresh_status();
        }
        true
    }

    /// The status of the work tree as last read.
    pub fn status(&self) -> Option<&WorkTreeStatus> {
        self.work.status.as_deref()
    }

    /// The operation in progress, as of the last read of the status.
    pub(crate) fn operation(&self) -> Option<&OperationState> {
        self.work.operation.as_ref()
    }

    /// The bisect in progress, as of the last read of the status.
    pub(crate) fn bisect(&self) -> Option<&BisectState> {
        self.work.bisect.as_ref()
    }

    /// Whether changes set aside by an autostash wait with nothing in progress.
    pub(crate) fn pending_autostash(&self) -> bool {
        self.work.autostash
    }

    /// The change counts of an artificial row, once the status is known.
    pub fn change_counts(&self, which: Artificial) -> Option<&ChangeCounts> {
        let counts = self.work.counts.as_ref()?;
        Some(&counts[usize::from(which == Artificial::Index)])
    }

    /// `user.name` and `user.email`, who the artificial commits are by.
    pub fn user(&self) -> (&str, &str) {
        (&self.work.user.0, &self.work.user.1)
    }

    /// Add one revision to the list and the graph.
    fn add(&mut self, rev: Revision) {
        let has_refs = !rev.refs.is_empty();
        if self.graph.add(rev.id, rev.graph_parents(), has_refs) {
            self.selected_row_stale = true;
        }
        self.index.insert(rev.id, self.revisions.len());
        self.revisions.push(rev);
    }

    /// GE's `AddArtificialRevisions`: the working directory, then the index, whose parent is
    /// `head` (none on an unborn branch).
    fn add_artificial(&mut self, head: Option<ObjectId>) {
        self.artificial_added = true;
        self.add(Artificial::WorkTree.revision(vec![INDEX_ID]));
        self.add(Artificial::Index.revision(head.into_iter().collect()));
    }

    /// The same two rows once all commits are there and HEAD was not one of them: above the
    /// nearest listed ancestor of HEAD, or above everything.
    fn insert_artificial(&mut self, head: Option<ObjectId>, ancestors: &[ObjectId]) {
        self.artificial_added = true;
        let work_tree = Artificial::WorkTree.revision(vec![INDEX_ID]);
        let index = Artificial::Index.revision(head.into_iter().collect());
        let listed: Vec<ObjectId> = ancestors
            .iter()
            .copied()
            .filter(|id| self.index.contains_key(id))
            .collect();
        let has_refs = |r: &Revision| !r.refs.is_empty();
        if self.graph.insert(
            (work_tree.id, has_refs(&work_tree)),
            (index.id, has_refs(&index)),
            &listed,
        ) {
            self.selected_row_stale = true;
        }
        for rev in [work_tree, index] {
            self.index.insert(rev.id, self.revisions.len());
            self.revisions.push(rev);
        }
    }

    /// The log is complete. A filtered one may lack HEAD or the selection: their ancestors are
    /// asked for first, so that both can be placed.
    fn log_finished(&mut self, count: usize, parse_errors: usize) {
        if !self.is_filtered() {
            return self.complete(count, parse_errors, &Ancestors::default());
        }
        let missing = |id: &ObjectId| !is_artificial(*id) && !self.index.contains_key(id);
        let head = self.refs.as_ref().and_then(|r| r.head.id);
        let head = head.filter(missing);
        let selected = self.selected.filter(missing);
        if head.is_none() && selected.is_none() {
            return self.complete(count, parse_errors, &Ancestors::default());
        }
        let (tx, rx) = mpsc::channel();
        let (runner, wake) = (self.runner.clone(), Arc::clone(&self.wake));
        let spawned = std::thread::Builder::new()
            .name("git-ancestors".into())
            .spawn(move || {
                let of =
                    |id: Option<ObjectId>| id.map_or_else(Vec::new, |id| ancestors_of(&runner, id));
                let _ = tx.send(Ancestors {
                    head: of(head),
                    selected: of(selected),
                });
                wake();
            });
        if spawned.is_ok() {
            self.finishing = Some(Finishing {
                count,
                parse_errors,
                rx,
            });
        } else {
            self.complete(count, parse_errors, &Ancestors::default());
        }
    }

    fn complete(&mut self, count: usize, parse_errors: usize, ancestors: &Ancestors) {
        let head = self.refs.as_ref().and_then(|r| r.head.id);
        // An empty repository, or HEAD is not among the listed commits.
        if self.show_artificial && !self.artificial_added {
            self.insert_artificial(head, &ancestors.head);
        }
        self.graph.loading_completed();
        self.selected_row_stale = true;
        self.state = LoadState::Finished {
            count,
            parse_errors,
        };
        if self.is_filtered() {
            self.keep_selection_listed(ancestors);
        }
    }

    /// GE's selection after a filtered reload: a commit that is gone gives way to its nearest
    /// listed ancestor, or to the first commit.
    fn keep_selection_listed(&mut self, ancestors: &Ancestors) {
        let listed = |id: &ObjectId| self.index.contains_key(id);
        if self
            .selected
            .is_some_and(|id| listed(&id) || is_artificial(id))
        {
            return;
        }
        let near = if self.selected.is_some() {
            ancestors.selected.iter().copied().find(listed)
        } else {
            // With nothing selected yet, HEAD is what would be.
            let head = self.refs.as_ref().and_then(|r| r.head.id);
            head.into_iter()
                .chain(ancestors.head.iter().copied())
                .find(listed)
        };
        let first = || {
            self.revisions
                .iter()
                .map(|r| r.id)
                .find(|&id| !is_artificial(id))
        };
        if let Some(id) = near.or_else(first) {
            let wake = Arc::clone(&self.wake);
            self.select(id, None, move || wake());
        }
    }

    /// Show or hide the working directory and commit index rows.
    pub(crate) fn set_show_artificial(&mut self, show: bool) {
        let show = show && !self.is_bare();
        if self.show_artificial != show {
            self.show_artificial = show;
            self.reload();
        }
    }

    /// Reload the log and refs; the selection is kept if the commit still exists.
    pub fn reload(&mut self) {
        self.quiet = None;
        self.browse.clear_cache();
        self.clear_list();
        self.refs = None;
        self.ref_tree = RefTree::default();
        self.start_log();
    }

    fn clear_list(&mut self) {
        self.graph.clear();
        self.highlighted = false;
        self.revisions.clear();
        self.index.clear();
        self.artificial_added = false;
        self.built = 0;
        self.selected_row = None;
        self.selected_row_stale = self.selected.is_some();
    }

    /// Reload after a commit, a checkout or another branch action. A selection on the old HEAD
    /// (or none) moves to the new one.
    pub fn reload_after_commit(&mut self) {
        let head = self.refs.as_ref().and_then(|r| r.head.id);
        if head.is_some() && self.selected == head {
            self.selected = None;
            self.selected_row = None;
        }
        self.reload();
    }

    /// Display name of the repository (its directory name).
    pub fn name(&self) -> String {
        let root = self.info.root();
        root.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string())
    }

    /// The checked out branch, or `HEAD` text for a detached head, once the refs are known.
    pub fn branch_name(&self) -> Option<String> {
        let head = &self.refs.as_ref()?.head;
        match (&head.branch, head.id) {
            (Some(_), _) => head.branch_short_name().map(str::to_owned),
            (None, Some(_)) => Some("(no branch)".to_owned()),
            (None, None) => None,
        }
    }

    /// The tracking data of the local branch `name`.
    pub fn tracking(&self, name: &str) -> Option<&Tracking> {
        let upstreams = self.upstreams.as_ref()?;
        upstreams.branches.iter().find(|t| t.branch == name)
    }

    /// The tracking data of the checked-out branch.
    pub fn current_tracking(&self) -> Option<&Tracking> {
        self.tracking(self.refs.as_ref()?.head.branch_short_name()?)
    }

    /// What the left panel writes after the name of `r`: a local branch's counts, or a remote
    /// branch's as seen from the local branch that tracks it.
    pub fn ahead_behind_of(&self, r: &GitRef) -> Option<String> {
        match r.kind {
            RefKind::LocalBranch => Some(self.tracking(r.short_name())?.display(false)),
            RefKind::RemoteBranch => {
                let upstreams = self.upstreams.as_ref()?;
                let name = r.short_name();
                let tracked = upstreams.branches.iter().find(|t| t.upstream == name)?;
                Some(tracked.display(true))
            }
            _ => None,
        }
    }

    /// Drain the log channel. Returns `true` if anything changed.
    pub fn pump(&mut self) -> bool {
        self.detail.poll();
        self.browse.poll();
        let mut changed = self.poll_status();
        changed |= self.submodules.poll(&self.info, &self.runner, &self.wake);
        changed |= self.tag_notes.sync(
            &self.runner,
            self.refs.as_deref(),
            self.selected,
            &self.wake,
        );
        while let Ok(upstreams) = self.upstreams_rx.try_recv() {
            self.upstreams = Some(upstreams);
            changed = true;
        }
        if let Some(quiet) = &mut self.quiet {
            changed |= quiet.pump_log();
        }
        changed | self.pump_log()
    }

    /// Take over the commits read so far. Returns `true` if anything changed.
    fn pump_log(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            changed = true;
            match event {
                LogEvent::Refs(refs) => {
                    // The head must be known before the first revision is added.
                    self.graph.set_head_id(refs.head.id);
                    self.ref_tree = RefTree::build(&refs);
                    self.refs = Some(refs);
                }
                LogEvent::Batch(batch) => {
                    if self.first_batch_after.is_none() {
                        self.first_batch_after = Some(self.started.elapsed());
                    }
                    self.revisions.reserve(batch.len() + 2);
                    let head = self.refs.as_ref().and_then(|r| r.head.id);
                    for rev in batch {
                        // As GE: just above the checked-out commit, or above everything if
                        // there is none.
                        if self.show_artificial
                            && !self.artificial_added
                            && head.is_none_or(|head| head == rev.id)
                        {
                            self.add_artificial(head);
                        }
                        self.add(rev);
                    }
                }
                LogEvent::Finished {
                    count,
                    parse_errors,
                } => self.log_finished(count, parse_errors),
                LogEvent::Failed(err) => {
                    self.graph.loading_completed();
                    self.state = LoadState::Failed(err.to_string());
                }
            }
        }
        if let Some(finishing) = &self.finishing
            && let Ok(ancestors) = finishing.rx.try_recv()
        {
            let (count, parse_errors) = (finishing.count, finishing.parse_errors);
            self.finishing = None;
            self.complete(count, parse_errors, &ancestors);
            changed = true;
        }
        changed
    }

    /// `true` until the log is finished or failed.
    pub fn is_loading(&self) -> bool {
        self.state == LoadState::Loading
    }

    /// Number of commits received so far (the artificial rows are none).
    pub fn commit_count(&self) -> usize {
        self.revisions.len() - if self.artificial_added { 2 } else { 0 }
    }

    /// Build graph rows up to `last_visible` plus a margin, at most [`ROWS_PER_FRAME`] new rows.
    /// Returns the number of rows that may be shown (`cached_count`). `true` in the second field
    /// means more rows still have to be built (ask for another frame).
    pub fn prepare_rows(&mut self, last_visible: usize) -> (usize, bool) {
        let total = self.graph.count();
        if total == 0 {
            return (0, false);
        }
        let target = (last_visible + ROW_MARGIN).min(total - 1);
        let step_to = target.min(self.built.saturating_add(ROWS_PER_FRAME));
        // Always re-ask for the target's neighbourhood: new revisions may have invalidated rows.
        self.graph.cache_to(step_to, step_to);
        self.built = step_to;
        (self.graph.cached_count(), step_to < target)
    }

    /// The index into [`Self::revisions`] of the commit shown in `row`.
    pub fn revision_at_row(&mut self, row: usize) -> Option<usize> {
        let id = *self.graph.id_for_row(row)?;
        self.index.get(&id).copied()
    }

    /// The index of a commit in [`Self::revisions`].
    pub fn index_of(&self, id: &ObjectId) -> Option<usize> {
        self.index.get(id).copied()
    }

    /// Select a commit by id (does not scroll). `row` is its grid row if the caller knows it.
    pub fn select(&mut self, id: ObjectId, row: Option<usize>, wake: impl Fn() + Send + 'static) {
        if self.selected == Some(id) {
            if row.is_some() {
                self.selected_row = row;
                self.selected_row_stale = false;
            }
            return;
        }
        self.selected = Some(id);
        self.selected_row = row;
        self.selected_row_stale = row.is_none();
        if !is_artificial(id) {
            self.detail.request(&self.runner, id, wake);
        }
    }

    /// Select `id` once it is listed, and scroll there: the commit a submodule is opened at.
    pub(crate) fn preselect(&mut self, id: ObjectId) {
        let wake = Arc::clone(&self.wake);
        self.select(id, None, move || wake());
        self.reveal_selection = true;
    }

    /// The grid row of the selection (looked up lazily; `None` if the commit is not in the list).
    pub fn selected_row(&mut self) -> Option<usize> {
        let id = self.selected?;
        if self.selected_row_stale || self.selected_row.is_none() {
            self.selected_row = if self.index.contains_key(&id) {
                self.graph.try_get_row_index(&id)
            } else {
                None
            };
            self.selected_row_stale = false;
        }
        self.selected_row
    }

    /// The selected revision from the loaded list.
    pub fn selected_revision(&self) -> Option<&Revision> {
        self.selected
            .and_then(|id| self.index.get(&id))
            .map(|&i| &self.revisions[i])
    }

    /// Child commit ids of `id` among the loaded revisions.
    pub fn children_of(&self, id: &ObjectId) -> Vec<ObjectId> {
        let Some(rev) = self.graph.rev_idx(id) else {
            return Vec::new();
        };
        self.graph
            .children_of(rev)
            .iter()
            .map(|&c| *self.graph.id(c))
            .collect()
    }

    /// Request the full message of the selection again (used when a repo is first shown).
    pub fn wake(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::clone(&self.wake)
    }

    /// The folder of the repository: the working tree, or a bare repository itself.
    pub fn root(&self) -> PathBuf {
        self.info.root().to_owned()
    }

    /// Whether the repository has no working directory (see `bare`).
    pub fn is_bare(&self) -> bool {
        self.info.is_bare()
    }
}

impl Drop for RepoView {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}
