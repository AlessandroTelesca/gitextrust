//! The state and behaviour of the Stash window (GE's `FormStash`); [`crate::stash_view`] draws it.
//!
//! The window shows the changes of the working directory or those of one stash. The stash list and
//! the status are read on a background thread, again after every action of the window, on F5 and
//! when the main window changed the repository.

use gitext_i18n::{tr, tr_in, trf};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::Context;
use gitext_git::{
    CommandCache, GitRunner, ObjectId, SaveStash, Stash, StatusOptions, WorkTreeStatus,
    list_stashes, stash_files, status,
};
use gitext_ui::Icon;
use gitext_ui::diff_view::DiffViewState;

use crate::artificial::Artificial;
use crate::browse::{ListScroll, Loaded, Recent};
use crate::config::ConfigDir;
use crate::conflicts_dialog::ConflictsDialog;
use crate::dialogs;
use crate::diff_tab::{DiffContent, DiffKey, compare_paths, status_icon};
use crate::ops::Target;
use crate::stash_ops::{Finished, Outcome, StashOps, StashRequest, StashStart, error_text};

/// Which part of the list a file belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    /// Changes of the index.
    Index,
    /// Changes of the work tree.
    WorkTree,
    /// Tracked files of a stash.
    Stashed,
    /// Untracked files of a stash.
    Untracked,
}

/// One file of the list.
pub(crate) struct Entry {
    pub(crate) group: Group,
    pub(crate) path: PathBuf,
    pub(crate) old_path: Option<PathBuf>,
    pub(crate) icon: Icon,
    /// The commit of its patch.
    commit: ObjectId,
    /// Not in the index yet (working directory only).
    untracked: bool,
}

impl Entry {
    pub(crate) fn id(&self) -> FileId {
        (self.group, self.path.clone())
    }

    pub(crate) fn diff_key(&self) -> DiffKey {
        DiffKey {
            commit: self.commit,
            path: self.path.clone(),
            old_path: self.old_path.clone(),
        }
    }
}

pub(crate) type FileId = (Group, PathBuf);

/// What one read of the repository returns.
struct Data {
    stashes: Result<Vec<Stash>, String>,
    worktree: Result<Vec<Entry>, String>,
}

enum Msg {
    Data(u64, Data),
    Files(ObjectId, Result<Vec<Entry>, String>),
}

/// What to show once the next read is there.
#[derive(Clone, Copy)]
enum Want {
    Start(StashStart),
    /// What is shown now.
    Same,
    WorkTree,
    /// The stash at this place of the list, or the last one.
    At(usize),
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// How the window reaches the main one.
pub(crate) struct Links {
    /// Repaints this window.
    pub(crate) wake: Wake,
    pub(crate) changed: Wake,
    pub(crate) blocked: Arc<AtomicBool>,
}

pub(crate) struct StashWindow {
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Wake,
    /// Tells the main window that an action of this one changed the repository.
    changed: Wake,
    /// The conflicts an apply or pop ran into: the question whether to solve them.
    resolve: Option<(&'static str, String)>,
    /// GE's "Resolve merge conflicts", over this window as over the commit dialog.
    conflicts: Option<Box<ConflictsDialog>>,
    /// Set by the main window while a dialog of a merge, reset or the like is up.
    blocked: Arc<AtomicBool>,
    pub(crate) ops: StashOps,
    cache: Arc<CommandCache>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    generation: u64,
    want: Option<Want>,
    /// `None` until first read.
    data: Option<Data>,
    /// The stash that is shown; `None` for the working directory.
    pub(crate) shown: Option<ObjectId>,
    /// The files of the stash that was read last.
    files: Option<(ObjectId, Result<Vec<Entry>, String>)>,
    /// The stash whose files are being read.
    reading_files: Option<ObjectId>,
    pub(crate) selected: BTreeSet<FileId>,
    /// The file whose patch is shown.
    pub(crate) focused: Option<FileId>,
    /// Where a shift-click or shift-arrow range starts.
    pub(crate) anchor: Option<FileId>,
    /// The message of the stash to be made.
    pub(crate) message: String,
    pub(crate) message_box: Option<(&'static str, String, Icon)>,
    pub(crate) scroll: ListScroll,
    pub(crate) contents: Recent<DiffKey, DiffContent>,
    pub(crate) forced: HashSet<DiffKey>,
    pub(crate) view: DiffViewState,
    /// The patches that were read are out of date.
    pub(crate) stale: bool,
}

impl StashWindow {
    pub(crate) fn new(
        runner: GitRunner,
        work_tree: &Path,
        config_dir: Option<ConfigDir>,
        start: StashStart,
        links: Links,
    ) -> Self {
        let Links {
            wake,
            changed,
            blocked,
        } = links;
        let (tx, rx) = mpsc::channel();
        let mut window = Self {
            runner,
            work_tree: work_tree.to_owned(),
            wake,
            changed,
            resolve: None,
            conflicts: None,
            blocked,
            ops: StashOps::new(config_dir),
            cache: Arc::default(),
            tx,
            rx,
            generation: 0,
            want: None,
            data: None,
            shown: None,
            files: None,
            reading_files: None,
            selected: BTreeSet::new(),
            focused: None,
            anchor: None,
            message: String::new(),
            message_box: None,
            scroll: ListScroll::default(),
            contents: Recent::new(8),
            forced: HashSet::new(),
            view: DiffViewState::default(),
            stale: false,
        };
        window.read(Want::Start(start));
        window
    }

    pub(crate) fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    /// The settings changed.
    pub(crate) fn reload_prefs(&mut self) {
        self.ops.reload_prefs();
    }

    /// Whether the window has to stay: a command is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.ops.is_busy() || self.conflicts.as_ref().is_some_and(|c| c.is_busy())
    }

    /// Whether a box is in front of the window.
    pub(crate) fn is_modal(&self) -> bool {
        self.ops.is_active()
            || self.message_box.is_some()
            || self.resolve.is_some()
            || self.conflicts.is_some()
    }

    /// Whether the main window has an operation dialog up: nothing may change the repository.
    pub(crate) fn is_blocked(&self) -> bool {
        self.blocked.load(Ordering::Relaxed)
    }

    /// Whether the repository is being read.
    pub(crate) fn is_reading(&self) -> bool {
        self.want.is_some()
    }

    /// Show something else, as asked from the main window.
    pub(crate) fn go_to(&mut self, start: StashStart) {
        self.read(Want::Start(start));
    }

    /// Read again and keep the selection.
    pub(crate) fn refresh(&mut self) {
        // A read under way already asks for something more specific.
        self.read(self.want.unwrap_or(Want::Same));
    }

    fn read(&mut self, want: Want) {
        self.want = Some(want);
        self.generation += 1;
        let (generation, runner, tx, wake) = (
            self.generation,
            self.runner.clone(),
            self.tx.clone(),
            Arc::clone(&self.wake),
        );
        let spawned = std::thread::Builder::new()
            .name("git-stash-read".into())
            .spawn(move || {
                let data = Data {
                    stashes: list_stashes(&runner).map_err(error_text),
                    worktree: status(&runner, &StatusOptions::default())
                        .map(|s| work_tree_files(&s))
                        .map_err(error_text),
                };
                let _ = tx.send(Msg::Data(generation, data));
                wake();
            });
        if let Err(e) = spawned {
            self.want = None;
            self.message_box = Some((
                tr_in("FormStash", "Stash"),
                trf("Cannot start a thread: {0}", &[&e]),
                Icon::Warning,
            ));
        }
    }

    /// Take over finished background work.
    pub(crate) fn poll(&mut self) {
        let outcome = self.ops.poll();
        self.apply(outcome);
        if let Some(conflicts) = &mut self.conflicts {
            conflicts.poll();
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Data(generation, data) if generation == self.generation => self.arrived(data),
                Msg::Data(..) => {}
                Msg::Files(id, files) => {
                    if self.reading_files == Some(id) {
                        self.reading_files = None;
                    }
                    self.files = Some((id, files));
                    if self.shown == Some(id) {
                        self.fix_selection();
                    }
                }
            }
        }
        // The files of the stash shown.
        if let Some(id) = self.shown
            && self.files.as_ref().is_none_or(|(of, _)| *of != id)
            && self.reading_files != Some(id)
        {
            self.read_files(id);
        }
    }

    fn read_files(&mut self, id: ObjectId) {
        self.reading_files = Some(id);
        let (runner, cache, tx, wake) = (
            self.runner.clone(),
            Arc::clone(&self.cache),
            self.tx.clone(),
            Arc::clone(&self.wake),
        );
        let spawned = std::thread::Builder::new()
            .name("git-stash-files".into())
            .spawn(move || {
                let files = stash_files(&runner, &cache, id)
                    .map(|files| {
                        files
                            .into_iter()
                            .map(|f| Entry {
                                group: if f.untracked {
                                    Group::Untracked
                                } else {
                                    Group::Stashed
                                },
                                icon: status_icon(&f.file),
                                path: f.file.path,
                                old_path: f.file.old_path,
                                commit: f.spec.commit,
                                untracked: f.untracked,
                            })
                            .collect()
                    })
                    .map_err(error_text);
                let _ = tx.send(Msg::Files(id, files));
                wake();
            });
        if let Err(e) = spawned {
            self.files = Some((id, Err(trf("Cannot start a thread: {0}", &[&e]))));
        }
    }

    fn arrived(&mut self, data: Data) {
        let want = self.want.take().unwrap_or(Want::Same);
        if let Err(error) = &data.stashes {
            self.message_box = Some((tr_in("FormStash", "Stash"), error.clone(), Icon::Warning));
        }
        let stashes: &[Stash] = data.stashes.as_deref().unwrap_or(&[]);
        let present = |id: ObjectId| stashes.iter().any(|s| s.id == id).then_some(id);
        let at = |i: usize| stashes.get(i).or(stashes.last()).map(|s| s.id);
        // A message typed before the first read, or kept from an earlier window, stays in sight:
        // the box would show a stash's own message instead.
        let pending = self.data.is_none() && !self.message.is_empty();
        let shown = match want {
            Want::Start(StashStart::Newest) if pending => None,
            Want::Start(StashStart::Newest) => at(0),
            Want::Start(StashStart::WorkTree) | Want::WorkTree => None,
            Want::Start(StashStart::Stash(id)) => present(id),
            Want::Same => self.shown.and_then(present),
            Want::At(i) => at(i),
        };
        self.data = Some(data);
        self.stale = true;
        if shown != self.shown {
            self.show(shown);
        } else {
            self.fix_selection();
        }
    }

    /// Show the working directory (`None`) or a stash.
    pub(crate) fn show(&mut self, shown: Option<ObjectId>) {
        self.shown = shown;
        self.selected.clear();
        self.focused = None;
        self.anchor = None;
        self.scroll = ListScroll::default();
        self.fix_selection();
        (self.wake)();
    }

    /// Keep the selection to files that are there, and have one file if there is any.
    fn fix_selection(&mut self) {
        let Some(entries) = self.entries() else {
            return;
        };
        let ids: BTreeSet<FileId> = entries.iter().map(Entry::id).collect();
        let first = entries.first().map(Entry::id);
        self.selected.retain(|id| ids.contains(id));
        if self.focused.as_ref().is_none_or(|id| !ids.contains(id)) {
            self.focused = self.selected.first().cloned().or(first);
            self.anchor = self.focused.clone();
        }
        if self.selected.is_empty() {
            self.selected.extend(self.focused.clone());
        }
    }

    /// The stash list, once read.
    pub(crate) fn stashes(&self) -> &[Stash] {
        self.data
            .as_ref()
            .and_then(|d| d.stashes.as_deref().ok())
            .unwrap_or(&[])
    }

    pub(crate) fn shown_stash(&self) -> Option<&Stash> {
        let id = self.shown?;
        self.stashes().iter().find(|s| s.id == id)
    }

    /// Why the files cannot be listed.
    pub(crate) fn error(&self) -> Option<&str> {
        match self.shown {
            None => self.data.as_ref()?.worktree.as_ref().err(),
            Some(id) => {
                let (of, files) = self.files.as_ref()?;
                if *of != id {
                    return None;
                }
                files.as_ref().err()
            }
        }
        .map(String::as_str)
    }

    /// The files of what is shown; `None` while they are read, or after an error.
    pub(crate) fn entries(&self) -> Option<&[Entry]> {
        match self.shown {
            None => self.data.as_ref()?.worktree.as_deref().ok(),
            Some(id) => match &self.files {
                Some((of, files)) if *of == id => files.as_deref().ok(),
                _ => None,
            },
        }
    }

    /// Click or keyboard move to `id`.
    pub(crate) fn select(&mut self, id: FileId, shift: bool, ctrl: bool) {
        if shift && let Some(entries) = self.entries() {
            let at = |id: &FileId| entries.iter().position(|e| &e.id() == id);
            if let (Some(a), Some(b)) = (self.anchor.as_ref().and_then(at), at(&id)) {
                let range: Vec<FileId> =
                    entries[a.min(b)..=a.max(b)].iter().map(Entry::id).collect();
                if !ctrl {
                    self.selected.clear();
                }
                self.selected.extend(range);
                self.focused = Some(id);
                return;
            }
        }
        if ctrl {
            if !self.selected.remove(&id) {
                self.selected.insert(id.clone());
            }
        } else {
            self.selected.clear();
            self.selected.insert(id.clone());
        }
        self.focused = Some(id.clone());
        self.anchor = Some(id);
    }

    pub(crate) fn select_all(&mut self) {
        if let Some(entries) = self.entries() {
            self.selected = entries.iter().map(Entry::id).collect();
        }
    }

    /// The selected files of the working directory, with the old names of renames.
    fn selected_paths(&self) -> (Vec<PathBuf>, bool) {
        let mut paths = BTreeSet::new();
        let mut untracked = false;
        for entry in self.entries().unwrap_or(&[]) {
            if self.selected.contains(&entry.id()) {
                paths.extend(entry.old_path.clone());
                paths.insert(entry.path.clone());
                untracked |= entry.untracked;
            }
        }
        (paths.into_iter().collect(), untracked)
    }

    /// The staged files that "Stash selected changes" records as well, being staged in git's eyes.
    pub(crate) fn staged_but_not_selected(&self) -> bool {
        self.shown.is_none()
            && !self.selected.is_empty()
            && self.entries().unwrap_or(&[]).iter().any(|e| {
                e.group == Group::Index && !self.selected.iter().any(|(_, path)| *path == e.path)
            })
    }

    fn save_options(&self) -> SaveStash {
        // While a stash is shown the box holds its message, not the one typed for a new one.
        let message = match self.shown {
            None => self.message.trim().to_owned(),
            Some(_) => String::new(),
        };
        SaveStash {
            message,
            ..SaveStash::default()
        }
    }

    pub(crate) fn stash_all(&mut self) {
        let prefs = self.ops.prefs();
        self.run(StashRequest::Save(SaveStash {
            include_untracked: prefs.include_untracked,
            keep_index: prefs.keep_index,
            ..self.save_options()
        }));
    }

    pub(crate) fn stash_selected(&mut self) {
        let (paths, untracked) = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let prefs = self.ops.prefs();
        self.run(StashRequest::Save(SaveStash {
            // git refuses a path it does not track unless it is told to take such files.
            include_untracked: prefs.include_untracked || untracked,
            keep_index: prefs.keep_index,
            paths: Some(paths),
            ..self.save_options()
        }));
    }

    pub(crate) fn stash_staged(&mut self) {
        self.run(StashRequest::Save(SaveStash {
            staged: true,
            ..self.save_options()
        }));
    }

    pub(crate) fn apply_shown(&mut self) {
        if let Some(stash) = self.shown_stash().cloned() {
            self.run(StashRequest::Apply(Some(stash)));
        }
    }

    pub(crate) fn drop_shown(&mut self) {
        if let Some(stash) = self.shown_stash().cloned() {
            self.run(StashRequest::Drop(stash));
        }
    }

    fn run(&mut self, request: StashRequest) {
        if self.is_blocked() {
            return;
        }
        let outcome = self.ops.run(
            self.runner.clone(),
            self.work_tree.clone(),
            Arc::clone(&self.wake),
            request,
        );
        self.apply(outcome);
    }

    pub(crate) fn apply(&mut self, outcome: Outcome) {
        if let Some(message) = outcome.message {
            self.message_box = Some(message);
        }
        if let Some((title, text)) = outcome.resolve {
            let text = trf("{0}\n\nSolve the merge conflicts now?", &[&text]);
            self.resolve = Some((title, text));
        }
        let Some(finished) = outcome.finished else {
            return;
        };
        let want = match finished {
            Finished::Saved => {
                self.message.clear();
                Want::WorkTree
            }
            Finished::Applied => Want::WorkTree,
            Finished::Dropped(index) => Want::At(index),
            Finished::Failed => Want::Same,
        };
        self.read(want);
        (self.changed)();
    }

    /// Draw the question about conflicts, or the dialog that solves them. Both belong to this
    /// window: it need not be the main one that has the screen's attention.
    pub(crate) fn show_conflicts(&mut self, ctx: &Context) {
        if let Some(dialog) = &mut self.conflicts {
            let result = dialog.show(ctx);
            if result.close {
                self.conflicts = None;
                (self.wake)();
            }
            if result.changed || result.close {
                self.refresh();
                // The browse window reads again too.
                (self.changed)();
            }
            return;
        }
        // A message box of the same action goes first.
        if self.message_box.is_some() {
            return;
        }
        let Some((title, text)) = &self.resolve else {
            return;
        };
        let buttons = [(tr("Yes"), true), (tr("No"), true)];
        let answer = dialogs::choose(ctx, title, text, Icon::Warning, None, &buttons, 0);
        let Some(answer) = answer else {
            return;
        };
        self.resolve = None;
        if answer == Some(0) {
            let target = Target {
                runner: self.runner.clone(),
                work_tree: self.work_tree.clone(),
                wake: Arc::clone(&self.wake),
            };
            self.conflicts = Some(Box::new(ConflictsDialog::new(target, true)));
        }
        (self.wake)();
    }

    /// Store a patch that was read.
    pub(crate) fn store(&mut self, loaded: Loaded) {
        if let Loaded::Diff(key, content) = loaded {
            self.contents.insert(key, content);
        }
    }
}

/// The changes of the index, then those of the work tree.
fn work_tree_files(status: &WorkTreeStatus) -> Vec<Entry> {
    let mut entries = Vec::new();
    for (which, group) in [
        (Artificial::Index, Group::Index),
        (Artificial::WorkTree, Group::WorkTree),
    ] {
        let mut files = which.files(status);
        files.sort_by(|a, b| compare_paths(&a.path, &b.path));
        entries.extend(files.into_iter().map(|file| {
            let entry = status.entry(&file.path);
            Entry {
                group,
                icon: if entry.is_some_and(|e| e.conflict.is_some()) {
                    Icon::Warning
                } else {
                    status_icon(&file)
                },
                untracked: group == Group::WorkTree && entry.is_some_and(|e| e.untracked),
                commit: which.id(),
                path: file.path,
                old_path: file.old_path,
            }
        }));
    }
    entries
}
