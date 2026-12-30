//! The File history window (GE's `FormFileHistory`): the commits that touched a file, across
//! renames, with their graph, above the Commit, Diff, View and Blame pages of the selected one.
//!
//! The history streams in from `git log --follow`; closing the window kills git. It opens with
//! the commit it was opened from selected, or else that commit's nearest ancestor that touched the
//! file.
//!
//! Once the log has ended, [`HistoryGraph`] tells which of its commits git's default history
//! simplification keeps, which it passed over and how they are joined: the list is then GE's,
//! and the graph column is drawn.
//!
//! GE's filter box over the list keeps the commits that match; like `git log` with `--grep`,
//! `--committer` and `--author`, every checked field has to. "Diff contains" asks git which
//! commits changed a line that matches (`git log -G`) in the background, as that reads every
//! change. The graph joins each row to the next ones shown, through those the filter hides.

use gitext_i18n::{tr, tr_in};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{
    CentralPanel, EventFilter, FontFamily, FontId, Id, Key, Modifiers, Panel, Popup,
    PopupCloseBehavior, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2,
};
use gitext_git::{
    CancelToken, ChangeStatus, FileHistory, FileRevision, GitRunner, HistoryGraph, HistoryOptions,
    ObjectId, RefsSnapshot, Revision, commits_with_change, diff_tool_configured, history_of,
    run_diff_tool,
};
use gitext_graph::{PaintOptions, PaintRow, RevisionGraph, RevisionGraphDrawStyle};
use gitext_ui::diff_view::DiffViewState;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};
use regex::Regex;

use crate::blame_view::{BlameCommand, BlameKey, BlameView};
use crate::browse::{ListScroll, Loaded, Loader, Recent, display, note};
use crate::commit_info::{self, full_message};
use crate::config::{self, ConfigDir, FilterPrefs, Prefs};
use crate::copy_menu;
use crate::dialogs;
use crate::diff_tab::{DiffContent, DiffKey, filter_regex, patch_view};
use crate::fmt;
use crate::graph_paint::{COLUMN_LEFT_MARGIN, cell_metrics, graph_column_width, paint_graph_row};
use crate::grid::{Columns, GridState, id_chars_for_width, paint_message, paint_text, snap};
use crate::repo::new_graph;
use crate::tree_tab::{FileContent, file_view};
use crate::ui_chrome::{context_menu, join_tab, menu_item, menu_separator, popup_style, tab_strip};
use crate::windows::{OpenRequest, PathKind};

/// Share of the window the revision list takes (`FormFileHistory.axaml`:
/// `RowDefinitions="101*,6,314*"`), GE's filter toolbar at its top included.
const LIST_SHARE: f32 = 101.0 / (101.0 + 314.0);
/// The splitter between the list and the pages.
const GAP: f32 = 6.0;
/// Width of the filter box.
const FILTER_WIDTH: f32 = 200.0;
/// A shorter run of hex digits is taken as a word, not as the start of a commit id.
const HASH_MIN: usize = 4;

/// Why "Open with difftool" is greyed (GE's words).
const NO_DIFF_TOOL: &str =
    "You should configure a diff tool to show file diff in external program.";

/// What the threads about the diff tool send.
enum ToolEvent {
    /// Whether git has one configured.
    Configured(bool),
    /// It could not show the file.
    Failed(String),
}

/// What the reading thread sends.
enum HistoryEvent {
    /// The next commit; `true` for the one to select when the window opens.
    Revision(Box<FileRevision>, bool),
    /// After the last commit of the log: how the commits hang together.
    Lines(Box<Lines>),
    Finished(Result<(), String>),
}

/// What is read once the log has ended.
struct Lines {
    graph: HistoryGraph,
    /// The commits the log passed over.
    unlisted: Vec<FileRevision>,
    /// The commits that lead to HEAD, the others are drawn grey; `None`: all of them do.
    from_head: Option<HashSet<ObjectId>>,
    /// The commit to select when the window opens, if it is another than the log said.
    nearest: Option<ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Loading,
    Finished,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryTab {
    Commit,
    Diff,
    View,
    Blame,
}

/// GE's revision filter: what is typed, and what of it was last applied.
struct Filter {
    text: String,
    /// The text that was last applied.
    applied: String,
    message: bool,
    committer: bool,
    author: bool,
    /// "Diff contains (SLOW)": see [`ContentSearch`].
    content: bool,
    pattern: Option<Regex>,
    /// The start of a commit id, which passes whatever the fields say.
    hash: Option<String>,
}

impl Default for Filter {
    fn default() -> Self {
        // GE starts with "Commit message" alone checked.
        Self {
            text: String::new(),
            applied: String::new(),
            message: true,
            committer: false,
            author: false,
            content: false,
            pattern: None,
            hash: None,
        }
    }
}

impl Filter {
    fn apply(&mut self) {
        let text = self.text.trim();
        self.applied = text.to_owned();
        self.pattern = filter_regex(text);
        self.hash = (text.len() >= HASH_MIN && text.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| text.to_ascii_lowercase());
    }

    /// Whether `rev` is listed. `changed` are the commits that "Diff contains" found, once
    /// git has said.
    fn passes(&self, rev: &Revision, changed: Option<&HashSet<ObjectId>>) -> bool {
        let Some(pattern) = &self.pattern else {
            return true;
        };
        if let Some(hash) = &self.hash
            && rev.id.to_hex().starts_with(hash.as_str())
        {
            return true;
        }
        let person = |name: &str, email: &str| pattern.is_match(&format!("{name} <{email}>"));
        (!self.message || pattern.is_match(&full_message(rev)))
            && (!self.committer || person(&rev.committer, &rev.committer_email))
            && (!self.author || person(&rev.author, &rev.author_email))
            && (!self.content || changed.is_none_or(|found| found.contains(&rev.id)))
    }
}

/// The commits that "Diff contains" lists, read in the background.
struct ContentSearch {
    /// What they are searched for.
    text: String,
    cancel: CancelToken,
    answer: Receiver<Result<HashSet<ObjectId>, String>>,
    /// `None` while git is reading.
    found: Option<Result<HashSet<ObjectId>, String>>,
}

impl Drop for ContentSearch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The state of one File history window.
pub(crate) struct HistoryWindow {
    runner: GitRunner,
    work_tree: PathBuf,
    refs: Option<Arc<RefsSnapshot>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Where "Show full history" and "Simplify merges" are remembered, and what they say
    /// (shared with the advanced filter, as in GE).
    config_dir: Option<ConfigDir>,
    settings: FilterPrefs,
    /// The file as named in [`Self::from`].
    path: PathBuf,
    path_kind: PathKind,
    /// The commit the window was opened from.
    from: ObjectId,

    events: Receiver<HistoryEvent>,
    cancel: CancelToken,
    /// Newest first; once [`Self::lines`] are read, every commit before its parents.
    entries: Vec<FileRevision>,
    /// How the entries hang together and which lead to HEAD.
    lines: Option<(HistoryGraph, Option<HashSet<ObjectId>>)>,
    /// The graph of the rows shown; empty until the lines are read.
    graph: RevisionGraph<ObjectId>,
    /// The entries the filter lets through, in order: the rows of the list.
    shown: Vec<usize>,
    filter: Filter,
    search: Option<ContentSearch>,
    state: State,
    /// An index into [`Self::entries`]; it counts only while the filter shows it.
    selected: Option<usize>,
    /// Commit to select when it arrives, until the user picks one. While it is [`Self::from`],
    /// its nearest ancestor in the history counts too.
    wanted: Option<ObjectId>,
    /// The user has picked a row.
    picked: bool,
    scroll: ListScroll,
    want_focus: bool,

    tab: HistoryTab,
    diffs: Recent<DiffKey, DiffContent>,
    forced_diffs: HashSet<DiffKey>,
    diff_view: DiffViewState,
    files: Recent<(ObjectId, PathBuf), FileContent>,
    forced_files: HashSet<(ObjectId, PathBuf)>,
    file_view: DiffViewState,
    pub(crate) blame: BlameView,

    tools: (Sender<ToolEvent>, Receiver<ToolEvent>),
    /// `None` until it is known.
    diff_tool: Option<bool>,
    /// What the diff tool failed with.
    message: Option<String>,
}

/// `git merge-base --is-ancestor`: `true` if `ancestor` is `of` or leads to it.
fn is_ancestor(runner: &GitRunner, ancestor: ObjectId, of: &str) -> bool {
    let args = [
        "merge-base".to_owned(),
        "--is-ancestor".to_owned(),
        ancestor.to_hex(),
        of.to_owned(),
    ];
    runner.run(args).is_ok_and(|out| out.success())
}

/// Where to read the history from. HEAD shows the commits after `from` too, but only if it leads
/// back to `from` and still has the file under this name; otherwise start at `from`.
fn history_start(runner: &GitRunner, from: ObjectId, path: &Path) -> Option<ObjectId> {
    let mut at_head = OsString::from("HEAD:");
    at_head.push(path);
    let from_head = is_ancestor(runner, from, "HEAD")
        && runner
            .run(["cat-file".into(), "-e".into(), at_head])
            .is_ok_and(|out| out.success());
    (!from_head).then_some(from)
}

impl HistoryWindow {
    pub(crate) fn new(
        runner: GitRunner,
        work_tree: &Path,
        refs: Option<Arc<RefsSnapshot>>,
        request: OpenRequest,
        config_dir: Option<ConfigDir>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut window = Self {
            settings: config_dir
                .as_ref()
                .map(FilterPrefs::load)
                .unwrap_or_default(),
            config_dir,
            runner,
            work_tree: work_tree.to_path_buf(),
            refs,
            wake,
            path: request.path,
            path_kind: request.path_kind,
            from: request.commit,
            events: mpsc::channel().1,
            cancel: CancelToken::new(),
            entries: Vec::new(),
            lines: None,
            graph: new_graph(),
            shown: Vec::new(),
            filter: Filter::default(),
            search: None,
            state: State::Loading,
            selected: None,
            wanted: Some(request.commit),
            picked: false,
            scroll: ListScroll::default(),
            want_focus: true,
            // `FormFileHistory` opens on the Diff tab.
            tab: HistoryTab::Diff,
            diffs: Recent::new(8),
            forced_diffs: HashSet::new(),
            diff_view: DiffViewState::default(),
            files: Recent::new(8),
            forced_files: HashSet::new(),
            file_view: DiffViewState::default(),
            blame: BlameView::default(),
            tools: mpsc::channel(),
            diff_tool: None,
            message: None,
        };
        window.start();
        window
    }

    /// Read the history in the background.
    fn start(&mut self) {
        self.cancel.cancel();
        self.cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        self.events = rx;
        self.entries.clear();
        self.lines = None;
        self.graph = new_graph();
        self.shown.clear();
        self.selected = None;
        self.picked = false;
        self.state = State::Loading;
        // The commits may be others now.
        self.search = None;

        let runner = self.runner.clone();
        let token = self.cancel.clone();
        let wake = Arc::clone(&self.wake);
        let path = self.path.clone();
        let from = self.from;
        let follow_renames = self.path_kind != PathKind::Folder;
        let full_history = self.settings.full_history;
        let simplify_merges = full_history && self.settings.simplify_merges;
        // After F5 the selected commit is wanted again, which is in the history itself.
        let mut seek_ancestor = self.wanted == Some(from);
        let tools = self.tools.0.clone();
        let spawned = std::thread::Builder::new()
            .name("git-history".into())
            .spawn(move || {
                // Before the first row, whose menu needs it.
                send_configured(&tools, &runner);
                let options = HistoryOptions {
                    start: history_start(&runner, from, &path),
                    follow_renames,
                    all_bodies: true,
                    full_history,
                    simplify_merges,
                    ..HistoryOptions::default()
                };
                let mut read = || {
                    // What the log lists, the names it goes through, and where in it the commit
                    // to select is.
                    let mut listed = Vec::new();
                    let mut names = BTreeSet::from([path.clone()]);
                    let mut chosen = None;
                    let seeking = seek_ancestor;
                    for entry in FileHistory::open_with(&runner, &path, &options, token.clone())? {
                        let entry = entry?;
                        // GE's `SetToBeSelectedFromParents`: the first entry that leads to
                        // `from`. All of them do if the history starts there.
                        let id = entry.revision.id;
                        let nearest = seek_ancestor
                            && (id == from
                                || options.start.is_some()
                                || is_ancestor(&runner, id, &from.to_hex()));
                        seek_ancestor &= !nearest;
                        if nearest {
                            chosen = Some(listed.len());
                        }
                        listed.push(id);
                        if follow_renames {
                            names.insert(entry.path.clone());
                            names.extend(entry.old_path.clone());
                        }
                        // The receiver is gone when the window was closed.
                        let event = HistoryEvent::Revision(Box::new(entry), nearest);
                        if tx.send(event).is_err() {
                            return Ok(());
                        }
                        wake();
                    }
                    if listed.is_empty() {
                        return Ok(());
                    }
                    let names: Vec<PathBuf> = names.into_iter().collect();
                    let graph = HistoryGraph::read_with(&runner, &names, &options, token.clone())?;
                    let have: HashSet<ObjectId> = listed.iter().copied().collect();
                    let unlisted = graph.read_unlisted(
                        &runner,
                        &names,
                        &path,
                        |id| have.contains(id),
                        true,
                        token.clone(),
                    )?;
                    // A history from HEAD leads there as a whole. An unborn HEAD leads nowhere.
                    let from_head = options
                        .start
                        .and_then(|_| history_of(&runner, &names, "HEAD", token.clone()).ok());
                    // The log's choice may be gone, or a commit it passed over may be nearer.
                    let nearest = seeking
                        .then(|| {
                            let chosen_id = chosen.map(|at| listed[at]);
                            let not: HashSet<&ObjectId> =
                                listed[..chosen.unwrap_or(listed.len())].iter().collect();
                            let extra: HashSet<ObjectId> =
                                unlisted.iter().map(|e| e.revision.id).collect();
                            graph
                                .rows(|id| have.contains(id) || extra.contains(id))
                                .into_iter()
                                .find(|&id| {
                                    Some(id) == chosen_id
                                        || (!not.contains(&id)
                                            && !token.is_cancelled()
                                            && (id == from
                                                || options.start.is_some()
                                                || is_ancestor(&runner, id, &from.to_hex())))
                                })
                                .filter(|&id| Some(id) != chosen_id)
                        })
                        .flatten();
                    let lines = Lines {
                        graph,
                        unlisted,
                        from_head,
                        nearest,
                    };
                    let _ = tx.send(HistoryEvent::Lines(Box::new(lines)));
                    Ok::<_, gitext_git::GitError>(())
                };
                let result = read().map_err(|e| e.to_string());
                if !token.is_cancelled() {
                    let _ = tx.send(HistoryEvent::Finished(result));
                    wake();
                }
            });
        if let Err(e) = spawned {
            self.state = State::Failed(e.to_string());
        }
    }

    /// F5: read everything again, keeping the selected commit.
    pub(crate) fn reload(&mut self) {
        if let Some(dir) = &self.config_dir {
            self.settings = FilterPrefs::load(dir);
        }
        self.read_again();
    }

    fn read_again(&mut self) {
        self.wanted = self.current().map(|e| e.revision.id).or(self.wanted);
        self.diffs.clear();
        self.files.clear();
        self.blame.clear();
        self.start();
    }

    /// Ask git which commits "Diff contains" lists, unless that is known or being read.
    fn search_content(&mut self) {
        let text = self.filter.applied.as_str();
        if !self.filter.content || text.is_empty() {
            self.search = None;
            return;
        }
        if self.search.as_ref().is_some_and(|s| s.text == text) {
            return;
        }
        let text = text.to_owned();
        // The names the file has had, as far as they are read.
        let mut names = BTreeSet::from([self.path.clone()]);
        if self.path_kind != PathKind::Folder {
            for entry in &self.entries {
                names.insert(entry.path.clone());
                names.extend(entry.old_path.clone());
            }
        }
        let names: Vec<PathBuf> = names.into_iter().collect();
        let (tx, answer) = mpsc::channel();
        let cancel = CancelToken::new();
        let (runner, token) = (self.runner.clone(), cancel.clone());
        let wake = Arc::clone(&self.wake);
        let (from, path, sought) = (self.from, self.path.clone(), text.clone());
        let spawned = std::thread::Builder::new()
            .name("git-history-search".into())
            .spawn(move || {
                let start = history_start(&runner, from, &path);
                let found = commits_with_change(&runner, &names, start, &sought, token);
                let _ = tx.send(found.map_err(|e| e.to_string()));
                wake();
            });
        let found = spawned.err().map(|e| Err(e.to_string()));
        self.search = Some(ContentSearch {
            text,
            cancel,
            answer,
            found,
        });
    }

    /// What "Diff contains" found, if it has answered. A failed search lists nothing.
    fn changed(&self) -> Option<&HashSet<ObjectId>> {
        static NONE: std::sync::LazyLock<HashSet<ObjectId>> =
            std::sync::LazyLock::new(HashSet::new);
        let found = self.search.as_ref()?.found.as_ref()?;
        Some(found.as_ref().unwrap_or(&NONE))
    }

    /// Ask again whether there is a diff tool: the settings may have changed.
    fn check_diff_tool(&self) {
        let (tools, runner) = (self.tools.0.clone(), self.runner.clone());
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || {
            send_configured(&tools, &runner);
            wake();
        });
    }

    /// "Open with difftool": what the selected commit did to the file, in the background.
    fn open_with_diff_tool(&mut self) {
        if self.diff_tool == Some(false) {
            self.message = Some(tr(NO_DIFF_TOOL).to_owned());
            return;
        }
        let Some(entry) = self.current() else {
            return;
        };
        let commit = entry.revision.id;
        // A folder's history is about everything below it, whichever file the commit names.
        let (path, old_path) = if self.path_kind == PathKind::Folder {
            (self.path.clone(), None)
        } else {
            (entry.path.clone(), entry.old_path.clone())
        };
        let (tools, runner) = (self.tools.0.clone(), self.runner.clone());
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || {
            if let Err(e) = run_diff_tool(&runner, commit, &path, old_path.as_deref()) {
                let _ = tools.send(ToolEvent::Failed(e.to_string()));
                wake();
            }
        });
    }

    /// Take over the commits read so far.
    pub(crate) fn poll(&mut self) {
        while let Ok(event) = self.tools.1.try_recv() {
            match event {
                ToolEvent::Configured(is) => self.diff_tool = Some(is),
                ToolEvent::Failed(e) => self.message = Some(e),
            }
        }
        if let Some(search) = &mut self.search
            && search.found.is_none()
            && let Ok(found) = search.answer.try_recv()
        {
            search.found = Some(found);
            self.refilter();
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                HistoryEvent::Revision(mut entry, nearest) => {
                    if let Some(refs) = &self.refs {
                        entry.revision.refs = refs.refs_at(&entry.revision.id).to_vec();
                    }
                    let index = self.entries.len();
                    let shown = self.filter.passes(&entry.revision, self.changed());
                    if self.wanted == Some(entry.revision.id) || (nearest && self.wanted.is_some())
                    {
                        self.wanted = None;
                        self.selected = Some(index);
                        if shown {
                            self.scroll.reveal = Some(self.shown.len());
                        }
                    }
                    self.entries.push(*entry);
                    if shown {
                        // The first row stands in until the wanted commit arrives.
                        if self.selected.is_none() {
                            self.selected = Some(index);
                        }
                        self.shown.push(index);
                    }
                }
                HistoryEvent::Lines(lines) => self.add_lines(*lines),
                HistoryEvent::Finished(result) => {
                    self.state = match result {
                        Ok(()) => State::Finished,
                        Err(e) => State::Failed(e),
                    };
                    // All the names of the file are known only now.
                    if self.search.take().is_some() || self.filter.content {
                        self.search_content();
                        self.refilter();
                    }
                }
            }
        }
    }

    /// Make the list what git's history has, in the order the graph needs, and draw the graph.
    fn add_lines(&mut self, lines: Lines) {
        let before: Vec<ObjectId> = self.entries.iter().map(|e| e.revision.id).collect();
        let old = self.selected.and_then(|i| before.get(i).copied());
        let mut by_id: HashMap<ObjectId, FileRevision> =
            self.entries.drain(..).map(|e| (e.revision.id, e)).collect();
        for mut entry in lines.unlisted {
            if let Some(refs) = &self.refs {
                entry.revision.refs = refs.refs_at(&entry.revision.id).to_vec();
            }
            by_id.insert(entry.revision.id, entry);
        }
        let rows = lines.graph.rows(|id| by_id.contains_key(id));
        self.entries = rows.iter().filter_map(|id| by_id.remove(id)).collect();
        let at: HashMap<ObjectId, usize> = self
            .entries
            .iter()
            .map(|e| e.revision.id)
            .zip(0..)
            .collect();
        // The commit that was wanted may be one the log passed over. If the selected one has
        // gone, the next older row that is left stands in.
        let older = || {
            let from = before.iter().position(|&id| Some(id) == old)?;
            before[from..].iter().find_map(|id| at.get(id))
        };
        let nearest = lines.nearest.filter(|_| !self.picked);
        let wanted = self.wanted.take();
        self.selected = nearest
            .or(wanted)
            .and_then(|id| at.get(&id))
            .or_else(|| old.and_then(|id| at.get(&id)))
            .or_else(older)
            .copied()
            .or_else(|| self.entries.len().checked_sub(1));
        self.lines = Some((lines.graph, lines.from_head));
        self.shown = self.passing();
        if self.current().is_none() {
            self.selected = self.shown.first().copied().or(self.selected);
        }
        if !self.picked {
            self.scroll.reveal = self.selected.and_then(|i| self.row_of(i));
        }
        self.build_graph();
    }

    /// Lay out the graph of the rows shown.
    fn build_graph(&mut self) {
        self.graph = new_graph();
        let Some((lines, from_head)) = &self.lines else {
            return;
        };
        let rows = self.shown.iter().map(|&i| &self.entries[i].revision);
        let shown: HashSet<ObjectId> = rows.clone().map(|r| r.id).collect();
        for rev in rows {
            let parents = lines.parents_among(rev.id, |id| shown.contains(id));
            // The graph takes one head, which its ancestors inherit from as they are added.
            let relative = from_head.as_ref().is_none_or(|h| h.contains(&rev.id));
            self.graph.set_head_id(relative.then_some(rev.id));
            self.graph.add(rev.id, &parents, !rev.refs.is_empty());
        }
        // Outlined, if it is a row.
        self.graph
            .set_head_id(self.refs.as_ref().and_then(|r| r.head.id));
        self.graph.loading_completed();
    }

    /// For the headless tests: subject, node lane and number of lanes of every row of the graph;
    /// `None` until it is drawn.
    pub(crate) fn lanes(&mut self) -> Option<Vec<(String, i32, i32)>> {
        self.lines.as_ref()?;
        let rows = self.graph.count();
        if rows > 0 {
            self.graph.cache_to(rows - 1, rows - 1);
        }
        (0..rows)
            .map(|row| {
                let info = self.graph.row_info(row)?;
                let id = *self.graph.id_for_row(row)?;
                let subject = self.entries.iter().find(|e| e.revision.id == id)?;
                Some((
                    subject.revision.subject.clone(),
                    info.revision_lane,
                    info.lane_count,
                ))
            })
            .collect()
    }

    /// Keep a finished read of the Diff or View page.
    pub(crate) fn store(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::Diff(key, content) => self.diffs.insert(key, content),
            Loaded::Content(key, content) => self.files.insert(key, content),
            _ => {}
        }
    }

    /// The row of the entry `index`, if the filter shows it.
    fn row_of(&self, index: usize) -> Option<usize> {
        self.shown.binary_search(&index).ok()
    }

    fn current(&self) -> Option<&FileRevision> {
        let index = self.selected.filter(|&i| self.row_of(i).is_some())?;
        self.entries.get(index)
    }

    /// The entries the filter lets through.
    fn passing(&self) -> Vec<usize> {
        let changed = self.changed();
        (0..self.entries.len())
            .filter(|&i| self.filter.passes(&self.entries[i].revision, changed))
            .collect()
    }

    /// Filter by what the box holds now.
    fn apply_filter(&mut self) {
        self.filter.apply();
        self.search_content();
        self.refilter();
    }

    /// Make the list again after the filter, or what it knows, has changed.
    fn refilter(&mut self) {
        self.shown = self.passing();
        // Not a row the user picked.
        if self.current().is_none()
            && let Some(&first) = self.shown.first()
        {
            self.selected = Some(first);
            self.wanted = None;
        }
        self.scroll.reveal = self.selected.and_then(|i| self.row_of(i));
        self.build_graph();
    }

    /// `File History - <path> (<name at the selected commit>) - <repository>`.
    pub(crate) fn title(&self) -> String {
        let mut title = format!("{} - {}", tr("File History"), display(&self.path));
        if let Some(entry) = self.current()
            && self.path_kind != PathKind::Folder
            && entry.path != self.path
        {
            title.push_str(&format!(" ({})", display(&entry.path)));
        }
        format!("{title} - {}", self.work_tree.display())
    }

    /// Select the commit `id` if it is in the list.
    fn select_commit(&mut self, id: ObjectId) -> bool {
        let found = self
            .shown
            .iter()
            .copied()
            .find(|&i| self.entries[i].revision.id == id);
        if let Some(i) = found {
            self.select(i);
        }
        found.is_some()
    }

    fn select(&mut self, index: usize) {
        self.selected = Some(index);
        self.wanted = None;
        self.picked = true;
        self.scroll.reveal = self.row_of(index);
    }

    /// `keys`: the window takes the keyboard.
    pub(crate) fn show(&mut self, ui: &mut Ui, loader: &mut Loader, keys: bool) {
        if let Some(text) = &self.message {
            if dialogs::message(ui.ctx(), tr("Open with difftool"), text, Icon::Warning) {
                self.message = None;
                ui.ctx().request_repaint();
            }
        } else if keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F3)) {
            self.open_with_diff_tool();
            ui.ctx().request_repaint();
        }
        let height = ui.available_height();
        widgets::splitter_panel(
            ui,
            Panel::top("history_revisions")
                .default_size((height - GAP) * LIST_SHARE + GAP)
                .size_range(40.0..=(height - 120.0).max(40.0))
                .frame(widgets::section_frame().outer_margin(egui::Margin {
                    bottom: GAP as i8,
                    ..Default::default()
                })),
            |ui| {
                ui.take_available_space();
                self.filter_bar(ui);
                self.list(ui);
            },
        );
        CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.pages(ui, loader));
    }

    /// The pages that make sense for the selected commit (`UpdateSelectedFileViewers`).
    fn visible_tabs(&self) -> Vec<(HistoryTab, Icon, &'static str)> {
        let commit = (HistoryTab::Commit, Icon::CommitSummary, tr("Commit"));
        let diff = (HistoryTab::Diff, Icon::Diff, tr("Diff"));
        let view = (
            HistoryTab::View,
            Icon::ViewFile,
            tr_in("FormFileHistory", "View"),
        );
        let blame = (HistoryTab::Blame, Icon::Blame, tr("Blame"));
        let deleted = self
            .current()
            .is_some_and(|e| e.status == ChangeStatus::Deleted);
        match self.path_kind {
            PathKind::Folder => vec![commit],
            // GE hides the Diff page of a deletion too; its patch is worth showing.
            _ if deleted => vec![commit, diff],
            PathKind::Submodule => vec![commit, diff, view],
            PathKind::File => vec![commit, diff, view, blame],
        }
    }

    /// GE's `ToolStripFilters`: the text to look for and the fields to look in.
    fn filter_bar(&mut self, ui: &mut Ui) {
        let mut apply = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(4.0);
            let label = ui.label(tr("Filter:")).id;
            let field = ui
                .add_sized(
                    vec2(FILTER_WIDTH, metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(&mut self.filter.text),
                )
                .labelled_by(label);
            apply |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let types = widgets::toolbar_button(ui, Icon::Filter, tr("Filter type"));
            Popup::menu(&types)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .style(popup_style)
                .show(|ui| {
                    let filter = &mut self.filter;
                    for (on, text) in [
                        (&mut filter.message, tr("Commit message")),
                        (&mut filter.committer, tr("Committer")),
                        (&mut filter.author, tr("Author")),
                        (&mut filter.content, tr("Diff contains (SLOW)")),
                    ] {
                        apply |= ui.checkbox(on, text).changed();
                    }
                });
            self.full_history_button(ui);
            match self.search.as_ref().map(|s| &s.found) {
                Some(None) => {
                    ui.spinner();
                    ui.label(tr("Searching the changes..."));
                }
                Some(Some(Err(e))) => {
                    ui.colored_label(palette().error_fg, e);
                }
                Some(Some(Ok(_))) | None => {}
            }
        });
        if apply {
            self.apply_filter();
            ui.ctx().request_repaint();
        }
    }

    /// GE's "Show Full History" drop-down.
    fn full_history_button(&mut self, ui: &mut Ui) {
        let button = widgets::toolbar_button(ui, Icon::FileHistory, tr("Show Full History"));
        let mut full = self.settings.full_history;
        let mut simplify = self.settings.simplify_merges;
        Popup::menu(&button)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .style(popup_style)
            .show(|ui| {
                ui.checkbox(&mut full, tr("Show full history"));
                let checkbox = egui::Checkbox::new(&mut simplify, tr("Simplify merges"));
                ui.add_enabled(full, checkbox);
            });
        let was = &self.settings;
        if (full, simplify) == (was.full_history, was.simplify_merges) {
            return;
        }
        // "Simplify merges" changes nothing while the full history is off.
        let reread = full != was.full_history || full;
        config::remember(&mut self.settings, self.config_dir.as_ref(), |p| {
            (p.full_history, p.simplify_merges) = (full, simplify);
        });
        if reread {
            self.read_again();
        }
        ui.ctx().request_repaint();
    }

    fn pages(&mut self, ui: &mut Ui, loader: &mut Loader) {
        let tabs = self.visible_tabs();
        // The chosen page stays chosen while a commit does not offer it.
        let shown = if tabs.iter().any(|t| t.0 == self.tab) {
            self.tab
        } else {
            tabs[tabs.len().min(2) - 1].0
        };
        let (clicked, slot) = tab_strip(ui, &tabs, shown);
        CentralPanel::default()
            .frame(widgets::section_frame())
            .show(ui, |ui| self.page(ui, loader, shown));
        join_tab(ui, slot);
        if clicked != shown {
            self.tab = clicked;
            ui.ctx().request_repaint();
        }
    }

    fn page(&mut self, ui: &mut Ui, loader: &mut Loader, tab: HistoryTab) {
        let shown = self.selected.filter(|&i| self.row_of(i).is_some());
        let Some(entry) = shown.and_then(|i| self.entries.get(i)) else {
            return;
        };
        let id = entry.revision.id;
        match tab {
            HistoryTab::Commit => {
                let message = full_message(&entry.revision);
                if let Some(parent) = commit_info::show_revision(ui, &entry.revision, message, &[])
                    && self.select_commit(parent)
                {
                    ui.ctx().request_repaint();
                }
            }
            HistoryTab::Diff => {
                let key = DiffKey {
                    commit: id,
                    path: entry.path.clone(),
                    old_path: entry.old_path.clone(),
                };
                patch_view(
                    ui,
                    "history_diff",
                    loader,
                    &mut self.diffs,
                    &mut self.forced_diffs,
                    &mut self.diff_view,
                    key,
                );
            }
            HistoryTab::View => file_view(
                ui,
                "history_file",
                loader,
                &mut self.files,
                &mut self.forced_files,
                &mut self.file_view,
                (id, entry.path.clone()),
            ),
            HistoryTab::Blame => {
                let key = BlameKey {
                    commit: id,
                    path: entry.path.clone(),
                };
                if let Some(command) = self.blame.show(ui, loader, &key) {
                    self.blame_command(command);
                    ui.ctx().request_repaint();
                }
            }
        }
    }

    /// In this window the revision list is what moves (`IRevisionGridFileUpdate`).
    fn blame_command(&mut self, command: BlameCommand) {
        match command {
            BlameCommand::Blame { key, line } => {
                if self.select_commit(key.commit) {
                    self.blame.go_to(line);
                }
            }
            BlameCommand::Previous { commit, key, line } => {
                // The parent may not have touched the file: then the next older entry is it.
                let row = |id: ObjectId| {
                    self.shown
                        .iter()
                        .position(|&i| self.entries[i].revision.id == id)
                };
                let older = || self.shown.get(row(commit)? + 1).copied();
                let target = row(key.commit).map(|r| self.shown[r]).or_else(older);
                if let Some(i) = target {
                    self.select(i);
                    self.blame.go_to(line);
                }
            }
            BlameCommand::GoTo(id) => {
                if !self.select_commit(id) {
                    self.blame.show_info(id);
                }
            }
        }
    }

    /// The revision list: graph, message, author, date and commit id, like the revision grid.
    fn list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        if self.shown.is_empty() {
            let text = match &self.state {
                State::Loading => tr("Loading history…"),
                State::Finished => tr("No commits"),
                State::Failed(e) => e,
            };
            return note(ui, text);
        }
        if let State::Failed(e) = &self.state {
            ui.label(e);
        }
        let row_height = metrics::grid_row_height(metrics::text_line_height(metrics::UI_FONT_SIZE));
        let area = ui.available_rect_before_wrap();
        let list_id = ui.make_persistent_id("history_focus");
        ui.interact(area, list_id, Sense::focusable_noninteractive());
        if std::mem::take(&mut self.want_focus) {
            ui.memory_mut(|m| m.request_focus(list_id));
        }
        let focused = ui.memory(|m| m.has_focus(list_id));
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    list_id,
                    EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            let at = self.selected.and_then(|i| self.row_of(i)).unwrap_or(0);
            let last = self.shown.len() - 1;
            let page = self.scroll.page(row_height);
            let target = ui.input_mut(|i| {
                [
                    (Key::ArrowUp, at.saturating_sub(1)),
                    (Key::ArrowDown, (at + 1).min(last)),
                    (Key::PageUp, at.saturating_sub(page)),
                    (Key::PageDown, (at + page).min(last)),
                    (Key::Home, 0),
                    (Key::End, last),
                ]
                .into_iter()
                .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
                .map(|(_, row)| row)
            });
            if let Some(row) = target {
                self.select(self.shown[row]);
                ui.ctx().request_repaint();
            }
        }

        let now = fmt::now_unix();
        let selected = self.selected;
        let tabs = self.visible_tabs();
        let (entries, shown, graph) = (&self.entries, &self.shown, &mut self.graph);
        let cell = cell_metrics(row_height);
        let diff_tool = self.diff_tool;
        let mut clicked = None;
        let mut menu_opened = false;
        let mut difftool = None;
        let mut page = None;
        self.scroll.show(
            ui,
            "history_scroll",
            row_height,
            shown.len(),
            |ui, range| {
                // As in the revision grid, the column is as wide as the lanes in view need.
                let drawn = graph.count();
                if drawn > 0 && !range.is_empty() {
                    let last = (range.end - 1).min(drawn - 1);
                    graph.cache_to(last, last);
                }
                let paint = PaintOptions {
                    metrics: cell,
                    draw_style: RevisionGraphDrawStyle::DrawNonRelativesGray,
                    hover_highlighted: None,
                };
                let lines: Vec<Option<PaintRow>> = range
                    .clone()
                    .map(|row| (row < drawn).then(|| graph.paint_row(row, &paint))?)
                    .collect();
                let lanes = lines.iter().flatten().map(|l| l.lane_count).max();
                let graph_w = graph_column_width(lanes.unwrap_or(1), cell.lane_width);
                for (row, line) in range.zip(&lines) {
                    let i = shown[row];
                    let view = RowView {
                        list: list_id,
                        index: row,
                        selected: selected == Some(i),
                        focused,
                        now,
                        line: line.as_ref(),
                        graph_w,
                    };
                    let response = revision_row(ui, &entries[i], view);
                    // A right click selects too, so the menu acts on what is highlighted.
                    if response.clicked() || response.secondary_clicked() {
                        clicked = Some(i);
                    }
                    menu_opened |= response.secondary_clicked();
                    context_menu(&response, |ui| {
                        if row_menu(ui, &entries[i].revision, &tabs, diff_tool, &mut page) {
                            difftool = Some(i);
                        }
                    });
                }
            },
        );
        if let Some(i) = clicked {
            ui.memory_mut(|m| m.request_focus(list_id));
            self.selected = Some(i);
            self.wanted = None;
            self.picked = true;
            ui.ctx().request_repaint();
        }
        if let Some(page) = page {
            self.tab = page;
            ui.ctx().request_repaint();
        }
        if menu_opened {
            self.check_diff_tool();
        }
        if let Some(i) = difftool {
            self.selected = Some(i);
            self.open_with_diff_tool();
            ui.ctx().request_repaint();
        }
    }
}

impl Drop for HistoryWindow {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn send_configured(tools: &Sender<ToolEvent>, runner: &GitRunner) {
    // Unknown is left to the run itself, which says why it cannot.
    let is = diff_tool_configured(runner).unwrap_or(true);
    let _ = tools.send(ToolEvent::Configured(is));
}

/// The context menu of a row (`FileHistoryContextMenu`). The pages of this window show the
/// commit; `tabs` are those the selected one offers. `true` for "Open with difftool".
fn row_menu(
    ui: &mut Ui,
    rev: &Revision,
    tabs: &[(HistoryTab, Icon, &'static str)],
    diff_tool: Option<bool>,
    page: &mut Option<HistoryTab>,
) -> bool {
    copy_menu::revision_submenu(ui, rev, &full_message(rev));
    menu_separator(ui);
    for (tab, icon, text) in [
        (HistoryTab::Diff, Icon::Diff, tr("Diff")),
        (
            HistoryTab::View,
            Icon::ViewFile,
            tr_in("FormFileHistory", "View"),
        ),
        (HistoryTab::Blame, Icon::Blame, tr("Blame")),
    ] {
        let offered = tabs.iter().any(|t| t.0 == tab);
        if menu_item(ui, Some(icon), text, None, offered).clicked() {
            *page = Some(tab);
            ui.close();
        }
    }
    menu_separator(ui);
    let offered = diff_tool != Some(false);
    let response = menu_item(ui, None, tr("Open with difftool"), Some("F3"), offered);
    if !offered {
        response.on_hover_text(tr(NO_DIFF_TOOL));
    } else if response.clicked() {
        ui.close();
        return true;
    }
    false
}

/// How a row is to be drawn.
struct RowView<'a> {
    list: Id,
    index: usize,
    selected: bool,
    focused: bool,
    now: i64,
    /// Its part of the graph.
    line: Option<&'a PaintRow>,
    graph_w: f32,
}

/// One revision.
fn revision_row(ui: &mut Ui, entry: &FileRevision, view: RowView) -> egui::Response {
    let RowView {
        list,
        index,
        selected,
        focused,
        now,
        line,
        graph_w,
    } = view;
    let p = palette();
    let height = metrics::grid_row_height(metrics::text_line_height(metrics::UI_FONT_SIZE));
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    // On whole pixels, as in the revision grid, so that the graph's lines join.
    let ppp = ui.pixels_per_point();
    let rect = Rect::from_min_max(
        pos2(slot.left(), snap(slot.top(), ppp)),
        pos2(slot.right(), snap(slot.bottom(), ppp)),
    );
    let rev = &entry.revision;
    let response = ui.interact(rect, list.with(("row", rev.id)), Sense::CLICK);
    response.widget_info(|| WidgetInfo::selected(Role::Row, true, selected, rev.subject.clone()));

    let bg = if selected && focused {
        p.grid_row_selected
    } else if selected {
        p.grid_row_selected_inactive
    } else if index.is_multiple_of(2) {
        p.grid_row_alt
    } else {
        p.panel_bg
    };
    let color = if selected && focused {
        p.grid_row_selected_text
    } else {
        p.text
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 0.0, bg);
    let widths = GridState::default();
    let cols = Columns::layout(rect.left(), rect.right(), graph_w, &widths);
    if let Some(line) = line {
        let graph_cell = Rect::from_x_y_ranges(cols.graph.0..=cols.graph.1, rect.y_range());
        paint_graph_row(&painter, graph_cell, line, cell_metrics(height), p.text);
    }
    let font = FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional);
    let mono = FontId::new(metrics::MONO_FONT_SIZE, FontFamily::Monospace);
    paint_message(
        &painter,
        Rect::from_min_max(
            pos2(cols.message.0, rect.top()),
            pos2(cols.message.1, rect.bottom()),
        ),
        &rev.refs,
        &rev.subject,
        font.clone(),
        color,
        selected && focused,
    );
    let cy = rect.center().y;
    paint_text(
        &painter,
        cols.author.0 + COLUMN_LEFT_MARGIN,
        cy,
        cols.author.1 - 2.0,
        &rev.author,
        font.clone(),
        color,
    );
    paint_text(
        &painter,
        cols.date.0 + COLUMN_LEFT_MARGIN,
        cy,
        cols.date.1 - COLUMN_LEFT_MARGIN,
        &fmt::relative_date(now, rev.author_time),
        font,
        color,
    );
    let chars = id_chars_for_width(widths.id_w, ui.fonts_mut(|f| f.glyph_width(&mono, '8')));
    let hex = rev.id.to_hex();
    paint_text(
        &painter,
        cols.id.0 + COLUMN_LEFT_MARGIN,
        cy,
        cols.id.1,
        &hex[..chars.min(hex.len())],
        mono,
        color,
    );
    response.on_hover_text(format!("{}\n{}", rev.subject, hex))
}
