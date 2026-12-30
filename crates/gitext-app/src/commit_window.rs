//! The state and behaviour of the Commit dialog (GE's `FormCommit`); [`crate::commit_view`] draws
//! it.
//!
//! Every git command runs on a background thread. A write (stage, unstage, reset, commit) is
//! followed on the same thread by a fresh read of the repository, and while one of them runs the
//! dialog starts no other. Each read starts a new *generation*; the diff of the selected file is
//! read for a generation, and lines are only staged from a diff of the current one. As nothing
//! watches the files, the diff is also read again right before its lines are applied.
//!
//! The `actions` module has what goes beyond staging and committing: the push, the branch and
//! reset dialogs, the menus of the message and the options.

mod actions;

use gitext_i18n::{tr, trf};
use std::collections::{BTreeSet, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use gitext_git::{
    ChangeStatus, CommitOptions, FileDiff, FilePatch, GitError, GitRunner, LeaseBase, LineKind,
    PatchOptions, ResetMode, StatusEntry, StatusOptions, Superproject, commit, commit_template,
    last_commit_message, operation_state, prepared_message, reset_lines_worktree,
    reset_paths_worktree, stage_lines, stage_paths, staged_diff, status, superproject,
    unstage_lines, unstage_paths, unstaged_diff,
};
use gitext_ui::Icon;
use gitext_ui::diff_view::{DiffDocument, DiffViewState, ViewMessage};

use crate::browse::{ListScroll, SIZE_LIMIT, display};
use crate::commit_templates;
use crate::config::{CommitPrefs, ConfigDir, Prefs};
use crate::conflicts_dialog::ConflictsDialog;
use crate::diff_tab::{LineMap, build_document, compare_paths, filter_regex};
use crate::ops::Target;
use crate::submodule_text;
use crate::submodule_tree::may_be_submodule;
pub(crate) use actions::{Gpg, Options};

/// Changed lines of a patch, as `(hunk, line)`.
pub(crate) type Lines = Vec<(usize, usize)>;

/// Said instead of applying lines of a patch that is out of date.
const STALE_DIFF: &str = "The file changed; the diff was refreshed. Select the lines again.";

/// `stage_lines`, `unstage_lines` or `reset_lines_worktree`.
type LineCommand = fn(&GitRunner, &FileDiff, &[(usize, usize)]) -> gitext_git::Result<bool>;

/// The message git has ready for the next commit, without its notes.
fn read_prepared(runner: &GitRunner) -> Option<String> {
    let message = prepared_message(runner).ok().flatten()?;
    Some(message.trim_end().to_owned()).filter(|m| !m.is_empty())
}

/// One of the two file lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Side {
    /// Work tree against index.
    Unstaged,
    /// Index against HEAD.
    Staged,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Unstaged => Self::Staged,
            Self::Staged => Self::Unstaged,
        }
    }

    /// The change of `entry` on this side.
    pub(crate) fn change(self, entry: &StatusEntry) -> Option<ChangeStatus> {
        match self {
            Self::Unstaged => entry.unstaged,
            Self::Staged => entry.staged,
        }
    }

    /// The source of a rename or copy, if this side's change is one.
    pub(crate) fn old_path(self, entry: &StatusEntry) -> Option<&Path> {
        matches!(
            self.change(entry),
            Some(ChangeStatus::Renamed { .. } | ChangeStatus::Copied { .. })
        )
        .then_some(entry.orig_path.as_deref())
        .flatten()
    }

    /// The paths that stage, unstage or reset `entry`: with the source of a rename, but not of a
    /// copy, whose source has changes of its own.
    fn paths(self, entry: &StatusEntry) -> impl Iterator<Item = PathBuf> + '_ {
        let source = self
            .old_path(entry)
            .filter(|_| matches!(self.change(entry), Some(ChangeStatus::Renamed { .. })));
        source
            .into_iter()
            .chain(std::iter::once(entry.path.as_path()))
            .map(Path::to_path_buf)
    }

    /// Whether resetting `entry` from this list would delete a file.
    fn is_new(self, entry: &StatusEntry) -> bool {
        entry.untracked
            || matches!(
                self.change(entry),
                Some(ChangeStatus::Added | ChangeStatus::Renamed { .. })
            )
    }
}

/// Selection, filter and scroll position of one file list.
#[derive(Default)]
pub(crate) struct ListState {
    pub(crate) filter: String,
    pub(crate) selected: BTreeSet<PathBuf>,
    /// The row last clicked or moved to: its diff is shown.
    pub(crate) focused: Option<PathBuf>,
    /// Where a shift-click or shift-arrow range starts.
    anchor: Option<PathBuf>,
    pub(crate) scroll: ListScroll,
    /// Whether the list had the keyboard at the last frame.
    pub(crate) had_focus: bool,
}

/// What one read of the repository returns.
pub(crate) struct Snapshot {
    status: Result<gitext_git::WorkTreeStatus, String>,
    /// The message of HEAD; `None` on an unborn branch.
    head_message: Option<String>,
    /// HEAD has a parent for "Reset soft" to go back to.
    head_has_parent: bool,
    /// `Name <email>`.
    committer: String,
    merging: bool,
    rebasing: bool,
    /// A merge, rebase, cherry-pick or revert that did not stop to edit a commit: nothing to
    /// amend.
    no_amend: bool,
    /// The message git prepared for the next commit, if it did.
    prepared: Option<String>,
    /// What this repository is a submodule of.
    superproject: Option<Superproject>,
}

/// Read once, when the dialog opens.
struct Opening {
    /// The message git prepared (merge, squash, `-n` pick), or else the draft.
    message: Option<String>,
    template: Result<Option<String>, String>,
    message_file: PathBuf,
    merge_file: PathBuf,
}

/// The patch of one file of one list.
pub(crate) struct Shown {
    pub(crate) side: Side,
    pub(crate) path: PathBuf,
    generation: u64,
    pub(crate) content: Content,
}

pub(crate) enum Content {
    Document {
        doc: DiffDocument,
        map: LineMap,
        diff: Arc<FileDiff>,
        /// Single lines of it can be staged; otherwise only the whole file.
        partial: bool,
    },
    Message(ViewMessage),
}

/// A command that changes the repository.
enum Write {
    Stage {
        paths: Vec<PathBuf>,
        /// Conflicted files may be staged with their conflict markers.
        confirmed: bool,
    },
    Unstage {
        paths: Vec<PathBuf>,
        /// The state of a conflict may be dropped.
        confirmed: bool,
    },
    StageLines(Arc<FileDiff>, Lines),
    UnstageLines(Arc<FileDiff>, Lines),
    ResetLines(Arc<FileDiff>, Lines),
    ResetFiles {
        side: Side,
        entries: Vec<StatusEntry>,
        delete_new: bool,
    },
    Commit(CommitOptions),
    /// "Reset soft": back to the parent of HEAD, keeping the index and the files.
    SoftReset,
}

/// How a [`Write`] ended.
pub(crate) enum Written {
    Done,
    Committed,
    SoftReset,
    /// Nothing was staged: `marked` of `paths` still hold conflict markers.
    ConflictMarkers {
        paths: Vec<PathBuf>,
        marked: Vec<PathBuf>,
    },
    /// Nothing was unstaged: `conflicted` of `paths` are in a merge conflict.
    ConflictedUnstage {
        paths: Vec<PathBuf>,
        conflicted: Vec<PathBuf>,
    },
    /// A title and a text for a message box.
    Problem(&'static str, String),
}

enum Event {
    Read(Option<Box<Opening>>, Box<Snapshot>),
    Written(Written, Box<Snapshot>),
    /// A read for the focus, with the number of commands started before it.
    Quiet(u64, Box<Snapshot>),
    Diff(Box<Shown>),
    /// The messages of the last commits, for the "Commit message" menu.
    Messages(Vec<String>),
    /// The generated list of changes in submodules.
    Generated(Result<Option<String>, String>),
}

/// What is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    Reading,
    Writing,
    Committing,
}

/// A question or message in front of the dialog.
pub(crate) enum Prompt {
    Info {
        title: &'static str,
        text: String,
        icon: Icon,
    },
    ConfirmAmend,
    ConfirmSoftReset,
    ConfirmEmptyMerge,
    /// What "Commit validation" has against the message.
    Validation(String),
    /// A menu would put this message where something was typed.
    ReplaceMessage(String),
    NothingStaged,
    DetachedHead,
    ResetLines {
        diff: Arc<FileDiff>,
        lines: Lines,
    },
    ResetFiles {
        side: Side,
        entries: Vec<StatusEntry>,
        delete_new: bool,
    },
    ConflictMarkers {
        paths: Vec<PathBuf>,
        marked: Vec<PathBuf>,
        then_commit: bool,
    },
    ConflictedUnstage {
        paths: Vec<PathBuf>,
        conflicted: Vec<PathBuf>,
    },
}

/// Where the keyboard is wanted at the next frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Focus {
    List(Side),
    Message,
}

/// The state of one Commit dialog.
pub(crate) struct CommitWindow {
    runner: GitRunner,
    work_tree: PathBuf,
    /// Repaints this window.
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Tells the main window that there is a new commit.
    committed: Arc<dyn Fn(bool) + Send + Sync>,
    events: (Sender<Event>, Receiver<Event>),

    pub(crate) busy: Option<Busy>,
    pub(crate) snapshot: Option<Box<Snapshot>>,
    /// The files of each list, sorted like GE's.
    entries: [Vec<StatusEntry>; 2],
    pub(crate) lists: [ListState; 2],
    /// The list whose selection counts.
    pub(crate) current: Side,
    generation: u64,

    /// Asked to read again while a command was running, which may have read before the change.
    stale: bool,
    /// A read for the focus that came back, which leaves the buttons alone, is under way.
    reading_quietly: bool,
    /// Commands started, so that a quiet read from before one is not taken over.
    writes: u64,

    pub(crate) shown: Option<Shown>,
    reading_diff: bool,
    /// Patches above the size limit that the user asked to see.
    pub(crate) forced: HashSet<(Side, PathBuf)>,
    pub(crate) view: DiffViewState,

    pub(crate) message: String,
    pub(crate) amend: bool,
    /// "Reset author": the amended commit gets the committer as its author, now.
    pub(crate) reset_author: bool,
    /// "Reset soft" took the last commit back. As in GE, amending is off until the next commit,
    /// and pushing that one may have to be forced.
    soft_reset: bool,

    /// The last commit's message, while it is in the editor because Amend was ticked.
    prefill: Option<String>,
    template: Option<String>,
    /// The message started as the template, so its `#` lines are comments (GE's
    /// `_commitTemplate`). Not set for a draft, `MERGE_MSG` or the message of an amended commit.
    from_template: bool,
    /// `COMMITMESSAGE` and `MERGE_MSG`.
    message_files: Option<(PathBuf, PathBuf)>,
    /// Line and column of the text cursor, from 1.
    pub(crate) cursor: (usize, usize),

    pub(crate) prompt: Option<Prompt>,
    conflicts: Option<Box<ConflictsDialog>>,
    /// The prepared message of the last read.
    prepared: Option<String>,
    pub(crate) focus: Option<Focus>,
    /// "Stage and commit": commit once the files are staged.
    then_commit: bool,
    /// The dialog is done and asks to be closed.
    pub(crate) done: bool,

    config_dir: Option<ConfigDir>,
    pub(crate) prefs: CommitPrefs,
    /// What the "Options" menu says about the next commit.
    pub(crate) options: Options,
    /// The controllers and dialogs that lie over the window.
    sessions: actions::Sessions,
    /// The commit under way is to be pushed.
    then_push: bool,
    /// Where the remote-tracking branches stood before the commit being made replaced one.
    lease_base: Option<Arc<LeaseBase>>,
    /// The push that was started, until its windows are closed.
    push: Option<actions::Pushing>,
    /// The message a menu put into the box, which another one may replace.
    picked: Option<String>,
    /// The messages of the last commits, once the "Commit message" menu asked.
    pub(crate) previous: Option<Vec<String>>,
    /// Where the menus want the text cursor, in characters.
    pub(crate) cursor_to: Option<usize>,
}

/// `Name <email>` of who would commit.
fn committer(runner: &GitRunner) -> String {
    let ident = runner
        .run_ok(["var", "GIT_COMMITTER_IDENT"])
        .map(|out| out.stdout_lossy())
        .unwrap_or_default();
    ident
        .rfind('>')
        .map_or_else(String::new, |end| ident[..=end].to_owned())
}

/// Paths below the git directory, as absolute ones.
fn git_paths<const N: usize>(runner: &GitRunner, names: [&str; N]) -> [PathBuf; N] {
    let read = |names: &[&str]| {
        let args = names.iter().flat_map(|n| ["--git-path", n]);
        runner
            .run_ok(std::iter::once("rev-parse").chain(args))
            .map(|out| out.stdout_lossy())
            .unwrap_or_default()
    };
    let out = read(&names);
    // A line break in a path (of a linked work tree's git directory): one call per name.
    let broken = out.lines().count() > N;
    let mut lines = out.lines();
    names.map(|name| {
        let line = if broken {
            let one = read(&[name]);
            one.strip_suffix('\n').unwrap_or(&one).to_owned()
        } else {
            lines.next().unwrap_or_default().to_owned()
        };
        if line.is_empty() {
            runner.cwd().join(format!(".git/{name}"))
        } else {
            runner.cwd().join(line)
        }
    })
}

fn read_repository(runner: &GitRunner) -> Box<Snapshot> {
    let status = status(runner, &StatusOptions::default()).map_err(|e| e.to_string());
    let merging = runner
        .run(["rev-parse", "--quiet", "--verify", "MERGE_HEAD"])
        .is_ok_and(|out| out.success());
    let rebasing = git_paths(runner, ["rebase-merge", "rebase-apply"])
        .iter()
        .any(|p| p.is_dir());
    Box::new(Snapshot {
        status,
        head_message: last_commit_message(runner).ok().flatten(),
        head_has_parent: runner
            .run(["rev-parse", "--quiet", "--verify", "HEAD~1"])
            .is_ok_and(|out| out.success()),
        committer: committer(runner),
        merging,
        rebasing,
        no_amend: operation_state(runner)
            .ok()
            .flatten()
            .is_some_and(|s| !s.editing || s.conflicts),
        prepared: read_prepared(runner),
        superproject: may_be_submodule(runner.cwd())
            .then(|| superproject(runner).ok().flatten())
            .flatten(),
    })
}

fn read_opening(runner: &GitRunner) -> Box<Opening> {
    let [message_file, merge_file] = git_paths(runner, ["COMMITMESSAGE", "MERGE_MSG"]);
    // What a merge, squash or `-n` operation left to be committed, without git's own notes;
    // else the draft.
    let message = read_prepared(runner).or_else(|| {
        let bytes = std::fs::read(&message_file).ok()?;
        Some(String::from_utf8_lossy(&bytes).trim_end().to_owned())
    });
    Box::new(Opening {
        message,
        template: commit_template(runner).map_err(|e| e.to_string()),
        message_file,
        merge_file,
    })
}

/// What a failed write says: for git, what it and the hooks printed.
fn error_text(error: GitError) -> String {
    match error {
        GitError::Failed { stderr, .. } if !stderr.is_empty() => stderr,
        other => other.to_string(),
    }
}

/// The patch of `entry` in the list of `side`.
fn side_diff(runner: &GitRunner, side: Side, entry: &StatusEntry) -> gitext_git::Result<FileDiff> {
    let options = PatchOptions::default();
    match side {
        Side::Unstaged => unstaged_diff(runner, entry, &options),
        Side::Staged => staged_diff(runner, entry, &options),
    }
}

/// Whether git still gives the patch that lines were selected in.
fn is_current(runner: &GitRunner, side: Side, diff: &FileDiff) -> gitext_git::Result<bool> {
    let Some(path) = diff.files.first().and_then(FilePatch::path) else {
        return Ok(false);
    };
    let status = status(runner, &StatusOptions::default())?;
    let Some(entry) = status.entry(path) else {
        return Ok(false);
    };
    Ok(side_diff(runner, side, entry)?.raw == diff.raw)
}

/// Run `command` on lines of `diff`, unless the file changed since the diff was read: the patch
/// could then land on another equal block, and undo what was not selected.
fn perform_on_lines(
    runner: &GitRunner,
    title: &'static str,
    side: Side,
    command: LineCommand,
    diff: &FileDiff,
    lines: &[(usize, usize)],
) -> Written {
    let result = match is_current(runner, side, diff) {
        Ok(true) => command(runner, diff, lines).map(drop),
        Ok(false) => return Written::Problem(title, tr(STALE_DIFF).to_owned()),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => Written::Done,
        Err(e) => Written::Problem(title, error_text(e)),
    }
}

/// A file with a line that looks like a conflict marker.
pub(crate) fn has_conflict_markers(file: &Path) -> bool {
    // A link and a directory (a submodule) have no content of their own to look at.
    if !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let markers: [&[u8]; 3] = [b"<<<<<<< ", b"=======", b">>>>>>> "];
    std::fs::read(file).is_ok_and(|bytes| {
        bytes
            .split(|&b| b == b'\n')
            .any(|line| markers.iter().any(|m| line.starts_with(m)))
    })
}

/// Those of `paths` that are in a merge conflict. Asks git, as a merge may have happened since the
/// lists were read.
fn unmerged_among(runner: &GitRunner, paths: &[PathBuf]) -> gitext_git::Result<Vec<PathBuf>> {
    // `<mode> <object> <stage>\t<path>` for every stage of an unmerged path.
    let out = runner.run_ok(["ls-files", "-u", "-z"])?;
    let unmerged: HashSet<&[u8]> = out
        .stdout
        .split(|&b| b == 0)
        .filter_map(|entry| entry.splitn(2, |&b| b == b'\t').nth(1))
        .collect();
    Ok(paths
        .iter()
        .filter(|p| unmerged.contains(p.as_os_str().as_bytes()))
        .cloned()
        .collect())
}

/// Those of `paths` that are in a conflict and still hold its markers.
fn unresolved_among(runner: &GitRunner, paths: &[PathBuf]) -> gitext_git::Result<Vec<PathBuf>> {
    let mut paths = unmerged_among(runner, paths)?;
    paths.retain(|p| has_conflict_markers(&runner.cwd().join(p)));
    Ok(paths)
}

fn perform(runner: &GitRunner, write: Write) -> Written {
    let (title, result) = match write {
        Write::Stage { paths, confirmed } => {
            let marked = if confirmed {
                Ok(Vec::new())
            } else {
                unresolved_among(runner, &paths)
            };
            match marked {
                Ok(marked) if marked.is_empty() => (tr("Stage"), stage_paths(runner, &paths)),
                Ok(marked) => return Written::ConflictMarkers { paths, marked },
                Err(e) => (tr("Stage"), Err(e)),
            }
        }
        Write::Unstage { paths, confirmed } => {
            let conflicted = if confirmed {
                Ok(Vec::new())
            } else {
                unmerged_among(runner, &paths)
            };
            match conflicted {
                Ok(c) if c.is_empty() => (tr("Unstage"), unstage_paths(runner, &paths)),
                Ok(conflicted) => return Written::ConflictedUnstage { paths, conflicted },
                Err(e) => (tr("Unstage"), Err(e)),
            }
        }
        Write::StageLines(diff, lines) => {
            let title = tr("Stage selected line(s)");
            return perform_on_lines(runner, title, Side::Unstaged, stage_lines, &diff, &lines);
        }
        Write::UnstageLines(diff, lines) => {
            let title = tr("Unstage selected line(s)");
            return perform_on_lines(runner, title, Side::Staged, unstage_lines, &diff, &lines);
        }
        Write::ResetLines(diff, lines) => {
            let title = tr("Reset selected line(s)");
            let command = reset_lines_worktree;
            return perform_on_lines(runner, title, Side::Unstaged, command, &diff, &lines);
        }
        Write::ResetFiles {
            side,
            entries,
            delete_new,
        } => return reset_files(runner, side, &entries, delete_new),
        Write::SoftReset => {
            return match gitext_git::reset(runner, "HEAD~1", ResetMode::Soft) {
                Ok(_) => Written::SoftReset,
                Err(e) => Written::Problem(tr("Reset soft"), error_text(e)),
            };
        }
        Write::Commit(options) => {
            return match commit(runner, &options) {
                Ok(_) => Written::Committed,
                Err(e) => Written::Problem(tr("Commit failed"), error_text(e)),
            };
        }
    };
    match result {
        Ok(()) => Written::Done,
        Err(e) => Written::Problem(title, error_text(e)),
    }
}

/// GE's "Reset file changes": from the unstaged list back to the index, from the staged one back
/// to HEAD. New files are only deleted if `delete_new` is set.
pub(crate) fn reset_files(
    runner: &GitRunner,
    side: Side,
    entries: &[StatusEntry],
    delete_new: bool,
) -> Written {
    let paths: Vec<PathBuf> = entries.iter().flat_map(|e| side.paths(e)).collect();
    let unstaged = match side {
        Side::Staged => unstage_paths(runner, &paths),
        Side::Unstaged => Ok(()),
    };
    let report = unstaged.and_then(|()| reset_paths_worktree(runner, &paths, delete_new));
    let report = match report {
        Ok(report) => report,
        Err(e) => return Written::Problem(tr("Reset changes"), error_text(e)),
    };
    // New files that were to be kept are no surprise.
    let kept =
        |path: &Path| !delete_new && entries.iter().any(|e| e.path == path && side.is_new(e));
    let skipped: Vec<String> = report
        .skipped
        .iter()
        .filter(|p| !kept(p))
        .map(display)
        .collect();
    if skipped.is_empty() {
        Written::Done
    } else {
        let text = trf("These files were not reset:\n\n{0}", &[&skipped.join("\n")]);
        Written::Problem(tr("Reset changes"), text)
    }
}

/// Read and lay out the patch of one file.
fn load_diff(runner: &GitRunner, side: Side, entry: &StatusEntry, force: bool) -> Content {
    let diff = side_diff(runner, side, entry);
    let unstaged = side == Side::Unstaged;
    if entry.submodule.is_some()
        && entry.conflict.is_none()
        && let Ok(diff) = &diff
        && let Some(doc) = submodule_text::document(runner, &entry.path, diff, unstaged)
    {
        return Content::Document {
            doc,
            map: Vec::new(),
            diff: Arc::new(diff.clone()),
            partial: false,
        };
    }
    let size = |d: &FileDiff| d.raw.len() as u64;
    match diff {
        Err(e) => Content::Message(ViewMessage::Text(e.to_string())),
        Ok(diff) if diff.files.is_empty() => Content::Message(ViewMessage::NoChanges),
        Ok(diff) if !force && size(&diff) > SIZE_LIMIT => {
            Content::Message(ViewMessage::TooLarge(size(&diff)))
        }
        Ok(diff) if diff.files.iter().all(|f| f.is_binary) => {
            Content::Message(ViewMessage::Binary(display(&entry.path)))
        }
        Ok(diff) => {
            let (doc, map) = build_document(&diff);
            // A type change is two patches; those, symbolic links, submodules, conflicts and
            // patches without hunks are whole files only.
            let partial = entry.submodule.is_none()
                && entry.conflict.is_none()
                && matches!(&diff.files[..], [f] if !f.is_binary
                    && !f.is_combined
                    && !f.is_symlink()
                    && !f.is_submodule()
                    && !f.hunks.is_empty());
            Content::Document {
                doc,
                map,
                diff: Arc::new(diff),
                partial,
            }
        }
    }
}

impl CommitWindow {
    pub(crate) fn new(
        runner: GitRunner,
        work_tree: &Path,
        config_dir: Option<ConfigDir>,
        askpass: Option<PathBuf>,
        wake: Arc<dyn Fn() + Send + Sync>,
        committed: Arc<dyn Fn(bool) + Send + Sync>,
    ) -> Self {
        let mut window = Self {
            prefs: config_dir
                .as_ref()
                .map_or_else(CommitPrefs::default, CommitPrefs::load),
            options: Options::default(),
            sessions: actions::Sessions::new(config_dir.clone(), askpass),
            config_dir,
            then_push: false,
            lease_base: None,
            push: None,
            picked: None,
            previous: None,
            cursor_to: None,
            runner,
            work_tree: work_tree.to_path_buf(),
            wake,
            committed,
            events: mpsc::channel(),
            busy: Some(Busy::Reading),
            snapshot: None,
            entries: Default::default(),
            lists: Default::default(),
            current: Side::Unstaged,
            generation: 0,
            stale: false,
            reading_quietly: false,
            writes: 0,
            shown: None,
            reading_diff: false,
            forced: HashSet::new(),
            view: DiffViewState::default(),
            message: String::new(),
            amend: false,
            reset_author: false,
            soft_reset: false,
            prefill: None,
            template: None,
            from_template: false,
            message_files: None,
            cursor: (1, 1),
            prompt: None,
            conflicts: None,
            prepared: None,
            focus: None,
            then_commit: false,
            done: false,
        };
        window.spawn(|runner| {
            let opening = read_opening(runner);
            Event::Read(Some(opening), read_repository(runner))
        });
        window
    }

    /// Run `job` on a thread and hand its result to [`Self::poll`].
    fn spawn(&mut self, job: impl FnOnce(&GitRunner) -> Event + Send + 'static) {
        let runner = self.runner.clone();
        let tx = self.events.0.clone();
        let wake = Arc::clone(&self.wake);
        let spawned = std::thread::Builder::new()
            .name("git-commit".into())
            .spawn(move || {
                // The receiver is gone when the window was closed.
                let _ = tx.send(job(&runner));
                wake();
            });
        if let Err(e) = spawned {
            self.busy = None;
            self.reading_diff = false;
            self.inform(tr("Error"), e.to_string(), Icon::Warning);
        }
    }

    pub(crate) fn inform(&mut self, title: &'static str, text: String, icon: Icon) {
        self.prompt = Some(Prompt::Info { title, text, icon });
    }

    /// F5: read the repository again.
    pub(crate) fn refresh(&mut self) {
        if self.busy.is_none() {
            self.busy = Some(Busy::Reading);
            self.spawn(|runner| Event::Read(None, read_repository(runner)));
        } else {
            self.stale = true;
        }
    }

    /// The window has the focus again, and files may have changed meanwhile. Read them without
    /// taking the buttons away from the click that brought the focus.
    pub(crate) fn refresh_quietly(&mut self) {
        if self.busy.is_none() && !self.reading_quietly && self.snapshot.is_some() {
            self.reading_quietly = true;
            let writes = self.writes;
            self.spawn(move |runner| Event::Quiet(writes, read_repository(runner)));
        }
    }

    /// Start a command; `false` if another one is running, and nothing happens.
    fn write(&mut self, write: Write) -> bool {
        if self.busy.is_some() {
            return false;
        }
        self.busy = Some(match write {
            Write::Commit(_) => Busy::Committing,
            _ => Busy::Writing,
        });
        self.writes += 1;
        // The main window hears of a commit, or of another change, even if this one is gone by
        // then.
        let committed = Arc::clone(&self.committed);
        self.spawn(move |runner| {
            let written = perform(runner, write);
            committed(matches!(written, Written::Committed));
            Event::Written(written, read_repository(runner))
        });
        true
    }

    /// Take over finished reads and writes, then ask for the diff of the selected file.
    pub(crate) fn poll(&mut self) {
        if let Some(conflicts) = &mut self.conflicts {
            conflicts.poll();
        }
        self.poll_sessions();
        while let Ok(event) = self.events.1.try_recv() {
            match event {
                Event::Read(opening, snapshot) => {
                    self.busy = None;
                    let first = self.snapshot.is_none();
                    self.take_snapshot(snapshot);
                    if let Some(opening) = opening {
                        self.take_opening(*opening);
                    }
                    if first {
                        self.focus = Some(if self.entries(self.current).is_empty() {
                            Focus::Message
                        } else {
                            Focus::List(self.current)
                        });
                    }
                }
                Event::Written(written, snapshot) => {
                    let was = self.busy.take();
                    let staged_from = self.current;
                    self.take_snapshot(snapshot);
                    let then_commit = std::mem::take(&mut self.then_commit);
                    match written {
                        Written::Done => {
                            // As GE: with nothing left to stage, on to the message.
                            if was == Some(Busy::Writing)
                                && staged_from == Side::Unstaged
                                && self.entries(Side::Unstaged).is_empty()
                                && !self.entries(Side::Staged).is_empty()
                            {
                                self.focus = Some(Focus::Message);
                            }
                            if then_commit && !self.entries(Side::Staged).is_empty() {
                                self.check_and_commit();
                            }
                        }
                        Written::Committed => self.after_commit(),
                        Written::SoftReset => self.after_soft_reset(),
                        Written::ConflictMarkers { paths, marked } => {
                            self.prompt = Some(Prompt::ConflictMarkers {
                                paths,
                                marked,
                                then_commit,
                            });
                        }
                        Written::ConflictedUnstage { paths, conflicted } => {
                            self.prompt = Some(Prompt::ConflictedUnstage { paths, conflicted });
                        }
                        Written::Problem(title, text) => self.inform(title, text, Icon::Warning),
                    }
                }
                Event::Quiet(writes, snapshot) => {
                    self.reading_quietly = false;
                    if writes == self.writes && self.busy.is_none() {
                        self.take_snapshot(snapshot);
                    }
                }
                Event::Diff(shown) => {
                    self.reading_diff = false;
                    if shown.generation == self.generation {
                        self.show_diff(*shown);
                    }
                }
                Event::Messages(messages) => self.previous = Some(messages),
                Event::Generated(generated) => match generated {
                    Ok(Some(message)) => self.offer_message(message),
                    Ok(None) => {
                        let text = tr("No staged submodule moved from one commit to another.");
                        self.inform(tr("Commit message"), text.to_owned(), Icon::Information);
                    }
                    Err(e) => self.inform(tr("Commit message"), e, Icon::Warning),
                },
            }
            // Asked for while the command that just ended was running.
            if self.busy.is_none() && !self.done && std::mem::take(&mut self.stale) {
                self.refresh();
            }
        }
        self.request_diff();
    }

    fn show_diff(&mut self, shown: Shown) {
        // Keep the place in a file that was read again.
        let same = self
            .shown
            .as_mut()
            .filter(|s| s.side == shown.side && s.path == shown.path);
        if let Some(old) = same {
            // With the same patch, the lines that are selected stay so.
            if let (Content::Document { diff: a, .. }, Content::Document { diff: b, .. }) =
                (&old.content, &shown.content)
                && a.raw == b.raw
            {
                old.generation = shown.generation;
                return;
            }
            self.view.scroll_to_top_line(self.view.first_visible_line());
        }
        self.shown = Some(shown);
    }

    fn take_opening(&mut self, opening: Opening) {
        self.message_files = Some((opening.message_file, opening.merge_file));
        match opening.template {
            Ok(template) => self.template = template.filter(|t| !t.is_empty()),
            Err(e) => self.inform(tr("Template could not be loaded"), e, Icon::Warning),
        }
        // Unless something was typed while git was read.
        if !self.message.is_empty() {
            return;
        }
        if let Some(message) = opening.message.filter(|m| !m.is_empty()) {
            self.message = message;
        } else if let Some(template) = &self.template {
            self.message.clone_from(template);
            self.from_template = true;
        }
    }

    /// Show a new state of the repository, keeping the selection where it was.
    fn take_snapshot(&mut self, snapshot: Box<Snapshot>) {
        self.generation += 1;
        let first_read = self.snapshot.is_none();
        let focus_before = (
            self.current,
            self.lists[self.current as usize].focused.clone(),
        );
        let mut entries: [Vec<StatusEntry>; 2] = Default::default();
        if let Ok(status) = &snapshot.status {
            entries[0] = status.unstaged_files().cloned().collect();
            entries[1] = status.staged_files().cloned().collect();
        }
        for list in &mut entries {
            list.sort_by(|a, b| compare_paths(&a.path, &b.path));
        }
        for side in [Side::Unstaged, Side::Staged] {
            let i = side as usize;
            let old = &self.entries[i];
            let list = &mut self.lists[i];
            let has = |path: &PathBuf| entries[i].iter().any(|e| &e.path == path);
            list.selected.retain(has);
            list.anchor = list.anchor.take().filter(|p| has(p));
            if let Some(focused) = list.focused.take() {
                // Gone: on to the file that took its place.
                let at = old.iter().position(|e| e.path == focused).unwrap_or(0);
                list.focused = if has(&focused) {
                    Some(focused)
                } else {
                    let next = at.min(entries[i].len().saturating_sub(1));
                    entries[i].get(next).map(|e| e.path.clone())
                };
            }
        }
        self.entries = entries;

        if self.entries(self.current).is_empty() && !self.entries(self.current.other()).is_empty() {
            let had_keyboard = self.lists[self.current as usize].had_focus;
            self.current = self.current.other();
            if had_keyboard {
                self.focus = Some(Focus::List(self.current));
            }
        }
        self.lists[self.current.other() as usize].selected.clear();
        let first = self.entries(self.current).first().map(|e| e.path.clone());
        let list = &mut self.lists[self.current as usize];
        if list.focused.is_none() {
            list.focused = first;
        }
        if list.selected.is_empty() {
            list.selected.extend(list.focused.clone());
            list.anchor = list.focused.clone();
        }
        // The list stays where it was scrolled to, unless another file got the focus.
        if first_read || focus_before != (self.current, list.focused.clone()) {
            list.scroll.reveal = list.focused.as_ref().and_then(|f| {
                self.entries[self.current as usize]
                    .iter()
                    .position(|e| &e.path == f)
            });
        }
        let no_amend = snapshot.no_amend;
        let prepared = snapshot.prepared.clone();
        self.snapshot = Some(snapshot);
        // Ticked before a merge or the like started elsewhere.
        if no_amend && self.amend {
            self.set_amend(false);
        }
        self.take_prepared(prepared);
    }

    /// git has another message ready than the last time (a merge, squash or `-n` pick while
    /// the window was open): it goes into the box, unless that holds something of the user's.
    fn take_prepared(&mut self, prepared: Option<String>) {
        if prepared == self.prepared {
            return;
        }
        let untyped = self.message.is_empty()
            || self.template.as_ref() == Some(&self.message)
            || self.prepared.as_ref() == Some(&self.message);
        if let Some(message) = &prepared
            && untyped
            && !self.amend
        {
            self.message.clone_from(message);
            self.from_template = false;
        }
        self.prepared = prepared;
    }

    pub(crate) fn entries(&self, side: Side) -> &[StatusEntry] {
        &self.entries[side as usize]
    }

    /// Indices of the files of `side` that pass its filter.
    pub(crate) fn visible(&self, side: Side) -> Vec<usize> {
        let entries = self.entries(side);
        let Some(regex) = filter_regex(&self.lists[side as usize].filter) else {
            return (0..entries.len()).collect();
        };
        let matches = |p: &Path| regex.is_match(&display(p));
        (0..entries.len())
            .filter(|&i| {
                matches(&entries[i].path) || side.old_path(&entries[i]).is_some_and(matches)
            })
            .collect()
    }

    /// The selected files that the filter shows.
    pub(crate) fn selected(&self, side: Side) -> Vec<&StatusEntry> {
        let list = &self.lists[side as usize];
        let entries = self.entries(side);
        self.visible(side)
            .into_iter()
            .map(|i| &entries[i])
            .filter(|e| list.selected.contains(&e.path))
            .collect()
    }

    /// The file whose diff is wanted.
    pub(crate) fn current_entry(&self) -> Option<&StatusEntry> {
        let focused = self.lists[self.current as usize].focused.as_ref()?;
        self.entries(self.current)
            .iter()
            .find(|e| &e.path == focused)
    }

    /// The patch of the selected file, even one that is being read again.
    pub(crate) fn shows_current(&self) -> bool {
        self.current_entry().is_some_and(|e| {
            self.shown
                .as_ref()
                .is_some_and(|s| s.side == self.current && s.path == e.path)
        })
    }

    fn request_diff(&mut self) {
        // While a command runs, what it changes is not read.
        if self.busy.is_some() || self.reading_diff {
            return;
        }
        let Some(entry) = self.current_entry() else {
            return;
        };
        if self.shows_current()
            && self
                .shown
                .as_ref()
                .is_some_and(|s| s.generation == self.generation)
        {
            return;
        }
        let (side, entry, generation) = (self.current, entry.clone(), self.generation);
        let force = self.forced.contains(&(side, entry.path.clone()));
        self.reading_diff = true;
        self.spawn(move |runner| {
            let content = load_diff(runner, side, &entry, force);
            Event::Diff(Box::new(Shown {
                side,
                path: entry.path,
                generation,
                content,
            }))
        });
    }

    /// Show a patch above the size limit.
    pub(crate) fn show_anyway(&mut self) {
        if let Some(shown) = self.shown.take() {
            self.forced.insert((shown.side, shown.path));
        }
    }

    // -----------------------------------------------------------------------------------------
    // Selection
    // -----------------------------------------------------------------------------------------

    /// The list of `side` got the keyboard or a click; the other one's selection goes away.
    pub(crate) fn enter(&mut self, side: Side) {
        self.current = side;
        self.lists[side.other() as usize].selected.clear();
        let first = self.visible(side).first().copied();
        let first = first.map(|i| self.entries(side)[i].path.clone());
        let list = &mut self.lists[side as usize];
        if list.selected.is_empty() {
            if list.focused.is_none() {
                list.focused = first;
            }
            list.selected.extend(list.focused.clone());
            list.anchor = list.focused.clone();
        }
    }

    /// Make `path` the current row of `side`. `range` selects from the anchor to it (shift),
    /// `toggle` adds or removes it (ctrl).
    pub(crate) fn select(&mut self, side: Side, path: &Path, range: bool, toggle: bool) {
        self.current = side;
        self.lists[side.other() as usize].selected.clear();
        let order: Vec<PathBuf> = self
            .visible(side)
            .into_iter()
            .map(|i| self.entries(side)[i].path.clone())
            .collect();
        let list = &mut self.lists[side as usize];
        let at = |p: &Path| order.iter().position(|o| o == p);
        let anchor = list.anchor.as_deref().and_then(at);
        if range && let (Some(from), Some(to)) = (anchor, at(path)) {
            if !toggle {
                list.selected.clear();
            }
            list.selected
                .extend(order[from.min(to)..=from.max(to)].iter().cloned());
        } else if toggle {
            if !list.selected.remove(path) {
                list.selected.insert(path.to_owned());
            }
            list.anchor = Some(path.to_owned());
        } else {
            list.selected = BTreeSet::from([path.to_owned()]);
            list.anchor = Some(path.to_owned());
        }
        list.focused = Some(path.to_owned());
    }

    pub(crate) fn select_all(&mut self, side: Side) {
        let all: BTreeSet<PathBuf> = self
            .visible(side)
            .into_iter()
            .map(|i| self.entries(side)[i].path.clone())
            .collect();
        self.lists[side as usize].selected = all;
    }

    // -----------------------------------------------------------------------------------------
    // Staging
    // -----------------------------------------------------------------------------------------

    fn move_files(&mut self, side: Side, paths: Vec<PathBuf>) -> bool {
        if paths.is_empty() {
            return false;
        }
        self.write(match side {
            Side::Unstaged => Write::Stage {
                paths,
                confirmed: false,
            },
            Side::Staged => Write::Unstage {
                paths,
                confirmed: false,
            },
        })
    }

    /// The answer to [`Prompt::ConflictedUnstage`].
    pub(crate) fn unstage_conflicted(&mut self, paths: Vec<PathBuf>) {
        self.write(Write::Unstage {
            paths,
            confirmed: true,
        });
    }

    /// The answer to [`Prompt::ConflictMarkers`]: stage, marking the files resolved.
    pub(crate) fn stage_with_markers(&mut self, paths: Vec<PathBuf>, then_commit: bool) {
        let started = self.write(Write::Stage {
            paths,
            confirmed: true,
        });
        self.then_commit = then_commit && started;
    }

    /// Stage (from the unstaged list) or unstage the selected files.
    pub(crate) fn move_selected(&mut self, side: Side) {
        let paths = self
            .selected(side)
            .into_iter()
            .flat_map(|e| side.paths(e))
            .collect();
        self.move_files(side, paths);
    }

    /// "Stage all" and "Unstage all": every file the filter shows.
    pub(crate) fn move_all(&mut self, side: Side) -> bool {
        let entries = self.entries(side);
        let paths = self
            .visible(side)
            .into_iter()
            .flat_map(|i| side.paths(&entries[i]))
            .collect();
        self.move_files(side, paths)
    }

    /// The `(hunk, line)` of the changed lines selected in the diff, if single lines of the
    /// shown file can be staged.
    pub(crate) fn selected_changes(&self) -> Lines {
        let Some(Content::Document {
            map,
            diff,
            partial: true,
            ..
        }) = self.shown.as_ref().map(|s| &s.content)
        else {
            return Vec::new();
        };
        let changed = |&(h, l): &(usize, usize)| {
            matches!(
                diff.files[0].hunks[h].lines[l].kind,
                LineKind::Added | LineKind::Removed
            )
        };
        self.view
            .selected_lines()
            .iter()
            .filter_map(|&row| map.get(row).copied().flatten())
            .filter(changed)
            .collect()
    }

    /// The shown patch and the selected changes, if an action on lines may run now.
    fn line_action(&self, side: Side) -> Option<(Arc<FileDiff>, Lines)> {
        let shown = self.shown.as_ref()?;
        let current = shown.side == side
            && self.current == side
            && self.shows_current()
            && shown.generation == self.generation;
        let Content::Document { diff, .. } = &shown.content else {
            return None;
        };
        let lines = self.selected_changes();
        (current && self.busy.is_none() && !lines.is_empty()).then(|| (Arc::clone(diff), lines))
    }

    pub(crate) fn stage_selected_lines(&mut self) {
        if let Some((diff, lines)) = self.line_action(Side::Unstaged) {
            self.write(Write::StageLines(diff, lines));
        }
    }

    pub(crate) fn unstage_selected_lines(&mut self) {
        if let Some((diff, lines)) = self.line_action(Side::Staged) {
            self.write(Write::UnstageLines(diff, lines));
        }
    }

    /// Ask before discarding the selected lines of the work tree.
    pub(crate) fn ask_reset_lines(&mut self) {
        if let Some((diff, lines)) = self.line_action(Side::Unstaged) {
            self.prompt = Some(Prompt::ResetLines { diff, lines });
        }
    }

    pub(crate) fn reset_lines(&mut self, diff: Arc<FileDiff>, lines: Lines) {
        self.write(Write::ResetLines(diff, lines));
    }

    /// Ask before discarding the changes of the selected files.
    pub(crate) fn ask_reset_files(&mut self, side: Side) {
        let entries: Vec<StatusEntry> = self.selected(side).into_iter().cloned().collect();
        if !entries.is_empty() && self.busy.is_none() {
            self.prompt = Some(Prompt::ResetFiles {
                side,
                entries,
                delete_new: false,
            });
        }
    }

    /// Whether resetting `entries` would delete files.
    pub(crate) fn has_new(side: Side, entries: &[StatusEntry]) -> bool {
        entries.iter().any(|e| side.is_new(e))
    }

    pub(crate) fn reset_files(&mut self, side: Side, entries: Vec<StatusEntry>, delete_new: bool) {
        self.write(Write::ResetFiles {
            side,
            entries,
            delete_new,
        });
    }

    // -----------------------------------------------------------------------------------------
    // Committing
    // -----------------------------------------------------------------------------------------

    /// Whether there is a commit to amend, and nothing is in progress that the commit belongs
    /// to (a rebase stopped at `edit` is there to be amended).
    pub(crate) fn can_amend(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.head_message.is_some() && !s.no_amend)
            && !self.soft_reset
    }

    /// Whether "Reset soft" can take the last commit back.
    pub(crate) fn can_reset_soft(&self) -> bool {
        self.amend && self.can_amend() && self.snapshot.as_ref().is_some_and(|s| s.head_has_parent)
    }

    /// The "Reset soft" button: ask first.
    pub(crate) fn ask_soft_reset(&mut self) {
        if self.busy.is_none() && self.prompt.is_none() {
            self.prompt = Some(Prompt::ConfirmSoftReset);
        }
    }

    pub(crate) fn reset_soft(&mut self) {
        self.write(Write::SoftReset);
    }

    /// The last commit is gone: its message stays in the editor, to commit it anew.
    fn after_soft_reset(&mut self) {
        self.soft_reset = true;
        self.amend = false;
        self.reset_author = false;
        self.prefill = None;
        self.focus = Some(Focus::Message);
    }

    /// The Amend box was clicked: an empty editor gets the last message, and is empty again when
    /// the box is unticked with that message unchanged.
    pub(crate) fn set_amend(&mut self, amend: bool) {
        self.amend = amend;
        self.reset_author &= amend;
        if amend {
            let last = self.snapshot.as_ref().and_then(|s| s.head_message.clone());
            if self.message.is_empty()
                && let Some(last) = last
            {
                self.message.clone_from(&last);
                self.prefill = Some(last);
                self.from_template = false;
            }
        } else if self.prefill.take().as_ref() == Some(&self.message) {
            self.message.clear();
        }
    }

    /// The Commit and "Commit & push" buttons and Ctrl+Enter: GE's `CheckForStagedAndCommit`.
    pub(crate) fn start_commit(&mut self, push: bool) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if self.busy.is_some() || self.prompt.is_some() || snapshot.status.is_err() {
            return;
        }
        self.then_push = push;
        if self.amend {
            self.prompt = Some(Prompt::ConfirmAmend);
        } else if !self.entries(Side::Staged).is_empty() {
            self.check_and_commit();
        } else if snapshot.merging {
            self.prompt = Some(Prompt::ConfirmEmptyMerge);
        } else {
            self.prompt = Some(Prompt::NothingStaged);
        }
    }

    /// "Stage and commit all unstaged files".
    pub(crate) fn stage_all_and_commit(&mut self) {
        self.then_commit = self.move_all(Side::Unstaged);
        self.lists[Side::Unstaged as usize].filter.clear();
    }

    /// The staging area is settled: check what else stands in the way, then commit.
    pub(crate) fn check_and_commit(&mut self) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let Ok(status) = &snapshot.status else {
            return;
        };
        if status.has_conflicts() {
            let text = tr(
                "There are unresolved merge conflicts, solve merge conflicts before \
                        committing.",
            );
            self.inform(tr("Merge conflicts"), text.to_owned(), Icon::Warning);
        } else if self.message.trim().is_empty() || Some(&self.message) == self.template.as_ref() {
            let text = tr("Please enter commit message").to_owned();
            self.inform(tr("Commit message"), text, Icon::Information);
        } else {
            let found = commit_templates::violations(
                &self.message,
                self.from_template,
                &self.prefs.validation,
            );
            if found.is_empty() {
                self.commit_checked();
            } else {
                let text = trf("{0}\n\nDo you want to continue?", &[&found.join("\n\n")]);
                self.prompt = Some(Prompt::Validation(text));
            }
        }
    }

    /// The message was accepted: the last question is about a detached head.
    pub(crate) fn commit_checked(&mut self) {
        let detached = self.snapshot.as_ref().is_some_and(|s| {
            let head = s.status.as_ref().ok().map(|status| &status.branch.head);
            head.is_some_and(Option::is_none) && !s.rebasing
        });
        if detached {
            self.prompt = Some(Prompt::DetachedHead);
        } else {
            self.commit();
        }
    }

    /// Commit, everything having been checked.
    pub(crate) fn commit(&mut self) {
        // Before the commit is replaced, and before a fetch can move on.
        self.lease_base = (self.amend || self.soft_reset)
            .then(|| LeaseBase::read(&self.runner).ok().map(Arc::new))
            .flatten();
        let options = CommitOptions {
            message: self.message.clone(),
            amend: self.amend,
            reset_author: self.amend && self.reset_author,
            allow_empty: self.entries(Side::Staged).is_empty(),
            using_template: self.from_template,
            sign_off: self.options.sign_off,
            author: Some(self.options.author.trim().to_owned()).filter(|a| !a.is_empty()),
            no_verify: self.options.no_verify,
            gpg_sign: self.options.gpg_sign(),
            ..CommitOptions::default()
        };
        self.write(Write::Commit(options));
    }

    // -----------------------------------------------------------------------------------------
    // The window
    // -----------------------------------------------------------------------------------------

    /// GE's `_formTitle`.
    pub(crate) fn title(&self) -> String {
        let path = self.work_tree.display();
        let branch = self.snapshot.as_ref().and_then(|s| s.status.as_ref().ok());
        match branch {
            Some(status) => {
                let branch = status
                    .branch
                    .head
                    .as_deref()
                    .map_or_else(|| format!("({})", tr("no branch")), str::to_owned);
                trf("Commit to {0} ({1})", &[&branch, &path])
            }
            None => format!("{} ({path})", tr("Commit")),
        }
    }

    pub(crate) fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    pub(crate) fn committer(&self) -> &str {
        self.snapshot.as_ref().map_or("", |s| &s.committer)
    }

    /// The two sides of GE's `main → origin/main` in the status bar: the branch checked out and
    /// where it pushes to, if it is on one.
    pub(crate) fn push_target(&self) -> Option<(&str, &str)> {
        let status = self.snapshot.as_ref()?.status.as_ref().ok()?;
        let upstream = status.branch.upstream.as_deref();
        Some((
            status.branch.head.as_deref()?,
            upstream.unwrap_or(tr("(remote not configured)")),
        ))
    }

    /// Whether a merge (or rebase, ...) left conflicts to resolve.
    pub(crate) fn has_conflicts(&self) -> bool {
        self.snapshot
            .as_ref()
            .and_then(|s| s.status.as_ref().ok())
            .is_some_and(|s| s.has_conflicts())
    }

    /// The banner was clicked: GE's resolve-conflicts dialog, over this window.
    pub(crate) fn resolve_conflicts(&mut self) {
        let target = Target {
            runner: self.runner.clone(),
            work_tree: self.work_tree.clone(),
            wake: Arc::clone(&self.wake),
        };
        self.conflicts = Some(Box::new(ConflictsDialog::new(target, true)));
    }

    /// Draw the conflicts dialog, if it is open.
    pub(crate) fn show_conflicts(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.conflicts else {
            return;
        };
        let result = dialog.show(ctx);
        let close = result.close;
        if close {
            self.conflicts = None;
        }
        if result.changed || close {
            self.refresh();
            // The browse window reads again too.
            (self.committed)(false);
        }
    }

    /// Whether a merge tool is open, which closing this window would kill.
    pub(crate) fn has_merge_tool(&self) -> bool {
        self.conflicts.as_ref().is_some_and(|c| c.has_tool())
    }

    /// Why the status could not be read.
    pub(crate) fn status_error(&self) -> Option<&str> {
        let status = &self.snapshot.as_ref()?.status;
        status.as_ref().err().map(String::as_str)
    }

    /// The window goes away: keep the message for the next time, as GE does.
    pub(crate) fn save_message(&self) {
        let Some((message_file, merge_file)) = &self.message_files else {
            return;
        };
        let merging = merge_file.exists();
        let file = if merging { merge_file } else { message_file };
        // The last commit's message that Amend put there is not a draft of the user's.
        let amended = self.prefill.as_ref() == Some(&self.message);
        let draft = !amended && !self.message.is_empty();
        if draft && Some(&self.message) != self.template.as_ref() {
            let _ = std::fs::write(file, &self.message);
        } else if !merging {
            let _ = std::fs::remove_file(file);
        }
    }
}
