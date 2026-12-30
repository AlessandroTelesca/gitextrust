//! GE's two "artificial commits" at the top of the history: the working directory (its changes
//! against the index) and the commit index (the staged changes against HEAD).
//!
//! Port of `ObjectId.WorkTreeId` / `IndexId`, `RevisionGridControl`'s `AddArtificialRevisions`,
//! `ArtificialCommitChangeCount`, `RepoStateVisualiser` (the toolbar's Commit button) and the
//! entries `UpdateContextMenuItems` shows for these rows.
//!
//! Both rows are built from one [`status`](gitext_git::status()) of the work tree.

use gitext_i18n::{tr, trf};
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, FontId, Painter, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use gitext_git::{ChangeStatus, ChangedFile, ObjectId, Revision, StatusEntry, WorkTreeStatus};
use gitext_ui::theme::RefKind;
use gitext_ui::{Icon, icons, widgets};

use crate::Action;
use crate::commit_window::Side;
use crate::diff_tab::{FileList, compare_paths};
use crate::stash_ops::StashCommand;
use crate::ui_chrome::{menu_item, menu_separator};

/// The id of the working directory row (`ObjectId.WorkTreeId`); no commit has it.
pub const WORK_TREE_ID: ObjectId = ObjectId::from_bytes([0x11; 20]);
/// The id of the commit index row (`ObjectId.IndexId`).
pub const INDEX_ID: ObjectId = ObjectId::from_bytes([0x22; 20]);

/// How many files of each kind a tooltip names.
const SUMMARY_FILES: usize = 5;
/// Size of the icons in front of the change counts.
const COUNT_ICON: f32 = 12.0;

/// One of the two artificial commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Artificial {
    /// The work tree against the index.
    WorkTree,
    /// The index against HEAD.
    Index,
}

impl Artificial {
    /// Which artificial commit `id` stands for, if any.
    pub fn of(id: ObjectId) -> Option<Self> {
        match id {
            WORK_TREE_ID => Some(Self::WorkTree),
            INDEX_ID => Some(Self::Index),
            _ => None,
        }
    }

    /// The id of its row.
    pub fn id(self) -> ObjectId {
        match self {
            Self::WorkTree => WORK_TREE_ID,
            Self::Index => INDEX_ID,
        }
    }

    /// GE's `TranslatedStrings.Workspace` / `Index`.
    pub fn subject(self) -> &'static str {
        match self {
            Self::WorkTree => tr("Working directory"),
            Self::Index => tr("Commit index"),
        }
    }

    /// The side of the status it shows.
    pub(crate) fn side(self) -> Side {
        match self {
            Self::WorkTree => Side::Unstaged,
            Self::Index => Side::Staged,
        }
    }

    /// The revision the grid lists, between `parents` and its children. Who the author is comes
    /// from the repository's configuration when it is shown.
    pub(crate) fn revision(self, parents: Vec<ObjectId>) -> Revision {
        let nobody: Arc<str> = Arc::from("");
        Revision {
            id: self.id(),
            tree: ObjectId::from_bytes([0; 20]),
            parents,
            rewritten_parents: None,
            author_time: 0,
            commit_time: 0,
            author: Arc::clone(&nobody),
            author_email: Arc::clone(&nobody),
            committer: Arc::clone(&nobody),
            committer_email: nobody,
            subject: self.subject().to_owned(),
            body: None,
            has_multiline_message: false,
            refs: Vec::new(),
            is_head: false,
        }
    }

    /// The changed files, as the Diff tab lists them.
    pub(crate) fn files(self, status: &WorkTreeStatus) -> FileList {
        let side = self.side();
        let mut files: FileList = status
            .entries
            .iter()
            .filter_map(|e| Some(changed_file(self, e, side.change(e)?)))
            .collect();
        files.sort_by(|a, b| compare_paths(&a.path, &b.path));
        files
    }
}

/// Whether `id` is one of the artificial rows, not a commit git knows.
pub fn is_artificial(id: ObjectId) -> bool {
    Artificial::of(id).is_some()
}

fn changed_file(which: Artificial, entry: &StatusEntry, status: ChangeStatus) -> ChangedFile {
    let (old_mode, new_mode) = match which {
        Artificial::Index => (entry.head_mode, entry.index_mode),
        Artificial::WorkTree => (entry.index_mode, entry.worktree_mode),
    };
    ChangedFile {
        status,
        path: entry.path.clone(),
        old_path: which.side().old_path(entry).map(ToOwned::to_owned),
        old_mode,
        new_mode,
        old_id: None,
        new_id: None,
        additions: None,
        deletions: None,
        is_binary: false,
        is_submodule: entry.submodule.is_some(),
    }
}

/// The changed paths of one artificial commit by kind (`ArtificialCommitChangeCount`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeCounts {
    /// Modified, renamed, ...
    pub changed: Vec<PathBuf>,
    /// Added, including untracked files.
    pub new: Vec<PathBuf>,
    /// Deleted.
    pub deleted: Vec<PathBuf>,
    /// Submodules with another commit checked out.
    pub submodules_changed: Vec<PathBuf>,
    /// Submodules with changes of their own.
    pub submodules_dirty: Vec<PathBuf>,
}

impl ChangeCounts {
    /// Count the changes `which` shows.
    pub fn of(status: &WorkTreeStatus, which: Artificial) -> Self {
        let mut counts = Self::default();
        for entry in &status.entries {
            let Some(change) = which.side().change(entry) else {
                continue;
            };
            let path = entry.path.clone();
            let Some(submodule) = entry.submodule else {
                match change {
                    ChangeStatus::Added => counts.new.push(path),
                    ChangeStatus::Deleted => counts.deleted.push(path),
                    _ => counts.changed.push(path),
                }
                continue;
            };
            let (changed, dirty) = match which {
                Artificial::Index => (
                    matches!(change, ChangeStatus::Modified | ChangeStatus::TypeChange),
                    false,
                ),
                Artificial::WorkTree => (
                    submodule.commit_changed,
                    submodule.modified || submodule.untracked,
                ),
            };
            if dirty {
                counts.submodules_dirty.push(path.clone());
            }
            if changed {
                counts.submodules_changed.push(path);
            }
        }
        counts
    }

    /// The non-empty kinds in GE's order: icon, name for the screen reader, paths, and the
    /// singular of the tooltip.
    fn kinds(&self) -> impl Iterator<Item = (Icon, &'static str, &[PathBuf], &'static str)> {
        [
            (
                Icon::Modified,
                tr("Changed"),
                &self.changed,
                "{0} {0:changed file|changed files}",
            ),
            (
                Icon::Added,
                tr("New"),
                &self.new,
                "{0} {0:new file|new files}",
            ),
            (
                Icon::Removed,
                tr("Deleted"),
                &self.deleted,
                "{0} {0:deleted file|deleted files}",
            ),
            (
                Icon::SubmoduleRevisionDown,
                tr("Changed submodules"),
                &self.submodules_changed,
                "{0} {0:changed submodule|changed submodules}",
            ),
            (
                Icon::SubmoduleDirty,
                tr("Dirty submodules"),
                &self.submodules_dirty,
                "{0} {0:dirty submodule|dirty submodules}",
            ),
        ]
        .into_iter()
        .filter(|(_, _, paths, _)| !paths.is_empty())
        .map(|(icon, name, paths, noun)| (icon, name, paths.as_slice(), noun))
    }

    /// Whether there is nothing to commit on this side.
    pub(crate) fn is_empty(&self) -> bool {
        self.kinds().next().is_none()
    }

    /// The tooltip (`GetSummary`): the files by kind, at most five of each. Empty without changes.
    pub fn summary(&self) -> String {
        let mut kinds: Vec<_> = self.kinds().collect();
        // GE lists the deleted files before the new ones here.
        kinds.sort_by_key(|(icon, ..)| match icon {
            Icon::Modified => 0,
            Icon::Removed => 1,
            _ => 2,
        });
        let blocks: Vec<String> = kinds
            .into_iter()
            .map(|(_, _, paths, noun)| {
                let mut text = trf(noun, &[&paths.len()]);
                for path in paths.iter().take(SUMMARY_FILES) {
                    text.push_str(&format!("\n- {}", path.display()));
                }
                if let more @ 1.. = paths.len().saturating_sub(SUMMARY_FILES) {
                    text.push_str("\n- ");
                    text.push_str(&trf("({0} more {0:file|files})", &[&more]));
                }
                text
            })
            .collect();
        blocks.join("\n\n")
    }
}

/// Icon and text of the toolbar's Commit button (`RepoStateVisualiser`): the number counts a file
/// that is both staged and changed again twice, as GE does. `None` while the status is unknown.
pub fn commit_button(status: Option<&WorkTreeStatus>) -> (Icon, String) {
    let Some(status) = status else {
        return (Icon::CommitUnknown, tr("Commit").to_owned());
    };
    let staged = status.staged_files().count();
    let unstaged = status.unstaged_files().count();
    let icon = match (staged, unstaged) {
        (0, 0) => Icon::CommitClean,
        (0, _) if status.unstaged_files().all(|e| e.untracked) => Icon::CommitUntracked,
        (0, _) if status.unstaged_files().all(|e| e.submodule.is_some()) => {
            Icon::CommitDirtySubmodules
        }
        (0, _) => Icon::CommitDirty,
        (_, 0) => Icon::CommitStaged,
        _ => Icon::CommitMixed,
    };
    (icon, format!("{} ({})", tr("Commit"), staged + unstaged))
}

/// How the grid draws the text of a row.
pub(crate) struct RowText {
    pub(crate) font: FontId,
    pub(crate) color: Color32,
    /// Selected with the focus.
    pub(crate) selected: bool,
}

/// The message column of an artificial row: its name in a grey capsule, then the change counts
/// (`DrawArtificialRevision`). `counts` is `None` while the status is unknown.
pub(crate) fn paint_row(
    ui: &mut Ui,
    painter: &Painter,
    cell: Rect,
    which: Artificial,
    counts: Option<&ChangeCounts>,
    text: &RowText,
) {
    let left = cell.left() + 2.0;
    let right = cell.right() - 2.0;
    let options = widgets::RefLabelOptions {
        row_selected: text.selected,
        ..Default::default()
    };
    let label = Rect::from_min_max(pos2(left, cell.top()), pos2(right, cell.bottom()));
    widgets::paint_ref_label_at(painter, label, which.subject(), RefKind::Other, &options);
    // The counts of both rows line up behind the wider of the two names.
    let width =
        |w: Artificial| widgets::ref_label_width(painter, w.subject(), RefKind::Other, &options);
    let mut x = left
        + width(Artificial::WorkTree)
            .max(width(Artificial::Index))
            .ceil();

    let mut icon_and_count = |ui: &mut Ui, icon: Icon, name: String, count: Option<usize>| {
        x += 1.0;
        let galley =
            count.map(|n| painter.layout_no_wrap(n.to_string(), text.font.clone(), text.color));
        let text_w = galley.as_ref().map_or(0.0, |g| 3.0 + g.size().x.max(14.0));
        let area = Rect::from_min_size(
            pos2(x, cell.top()),
            vec2(COUNT_ICON + text_w, cell.height()),
        );
        x = area.right() + 5.0;
        if area.right() > right {
            return;
        }
        let icon_rect = Rect::from_min_size(
            pos2(
                area.left().round(),
                (cell.center().y - COUNT_ICON / 2.0).round(),
            ),
            vec2(COUNT_ICON, COUNT_ICON),
        );
        icons::image(ui.ctx(), icon).paint_at(ui, icon_rect);
        if let Some(galley) = galley {
            let y = (cell.center().y - galley.size().y / 2.0).round();
            painter.galley(pos2(icon_rect.right() + 3.0, y), galley, text.color);
        }
        let id = ui.scope_id().with(("count", which.id(), name.as_str()));
        ui.interact(area, id, Sense::hover())
            .widget_info(|| WidgetInfo::labeled(Role::Label, true, name.as_str()));
    };
    let subject = which.subject();
    match counts {
        None => icon_and_count(
            ui,
            Icon::CommitUnknown,
            trf("{0}: status unknown", &[&subject]),
            None,
        ),
        Some(counts) if counts.kinds().next().is_none() => icon_and_count(
            ui,
            Icon::CommitClean,
            trf("{0}: no changes", &[&subject]),
            None,
        ),
        Some(counts) => {
            for (icon, name, paths, _) in counts.kinds() {
                let name = format!("{subject}: {name} {}", paths.len());
                icon_and_count(ui, icon, name, Some(paths.len()));
            }
        }
    }
}

/// The menu of an artificial row. GE shows "Reset changes", "Commit" and "Stash" (and no Copy,
/// branch or tag entries). `can_reset` says whether there is anything to reset.
pub(crate) fn menu(ui: &mut Ui, which: Artificial, can_reset: bool, actions: &mut Vec<Action>) {
    let reset = menu_item(
        ui,
        Some(Icon::ResetWorkingDirChanges),
        tr("Reset changes..."),
        None,
        can_reset,
    );
    if reset.clicked() {
        actions.push(Action::ResetChanges(which));
        ui.close();
    }
    if menu_item(ui, Some(Icon::CommitDirty), tr("Commit..."), None, true).clicked() {
        actions.push(Action::OpenCommit);
        ui.close();
    }
    menu_separator(ui);
    if menu_item(ui, Some(Icon::Stash), tr("Stash"), None, true).clicked() {
        actions.push(Action::Stash(StashCommand::Stash));
        ui.close();
    }
}
