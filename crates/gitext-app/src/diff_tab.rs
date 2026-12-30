//! The "Diff" tab: the files the selected commit changed (against its first parent) and the patch
//! of one of them, like GE's `RevisionDiffControl` with its `FileStatusList`.

use gitext_i18n::tr;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    EventFilter, FontId, Id, Key, Modifiers, Rect, Response, RichText, Role, Sense, Ui, WidgetInfo,
    pos2, vec2,
};
use gitext_git::{
    ChangeStatus, ChangedFile, CommandCache, DiffSpec, FileDiff, GitRunner, GitTextFile, LineKind,
    ObjectId, PatchOptions, StatusOptions, changed_files, file_diff, staged_diff, status,
    unstaged_diff,
};
use gitext_ui::diff_view::{
    DiffBuilder, DiffDocument, DiffLineKind, DiffView, DiffViewState, ViewMessage, show_message,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, fonts, icons, widgets};
use regex::{Regex, RegexBuilder};

use crate::artificial::{Artificial, is_artificial};
use crate::browse::{
    Browse, ListScroll, Loaded, Loader, Recent, SIZE_LIMIT, Slot, display, note, split_panes,
};
use crate::copy_menu;
use crate::submodule_text;
use crate::ui_chrome::{context_menu, menu_item, menu_separator};
use crate::windows::{OpenRequest, PathKind, WindowKind};

/// Height of one file row (a 16 px icon and 1 px above and below).
pub(crate) const ROW_HEIGHT: f32 = 18.0;
/// Left edge of the icon and of the text within a row.
const ICON_X: f32 = 3.0;
const TEXT_X: f32 = ICON_X + metrics::ICON_SIZE + 4.0;
/// Height of the filter box (`cboFilterComboBox`).
const FILTER_HEIGHT: f32 = 23.0;

/// The files of a commit in the order they are listed.
pub(crate) type FileList = Vec<ChangedFile>;

/// Which patch is meant.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DiffKey {
    pub(crate) commit: ObjectId,
    pub(crate) path: PathBuf,
    pub(crate) old_path: Option<PathBuf>,
}

/// What the viewer shows for a [`DiffKey`].
pub(crate) enum DiffContent {
    Document(DiffDocument),
    Message(ViewMessage),
}

/// State of the Diff tab.
pub(crate) struct DiffTab {
    /// Text of the file filter.
    filter: String,
    /// The text the filter was last built from, and what it matches with.
    matcher: (String, Option<Regex>),
    /// The file picked last (or shown first); it stays selected in every commit that changes it.
    preferred: Option<PathBuf>,
    pub(crate) files: Recent<ObjectId, Result<Arc<FileList>, String>>,
    pub(crate) contents: Recent<DiffKey, DiffContent>,
    /// Patches above the size limit that the user asked to see.
    forced: HashSet<DiffKey>,
    view: DiffViewState,
    scroll: ListScroll,
    /// What was selected at the last frame, to scroll to a selection that changed by itself.
    shown: Option<(ObjectId, PathBuf)>,
    /// A submodule to open: its path and the commit to show there.
    pub(crate) open_submodule: Option<(PathBuf, Option<ObjectId>)>,
    /// "Add file to .gitignore" (or the exclude file) was asked for; the application takes it.
    pub(crate) ignore: Option<(GitTextFile, PathBuf)>,
}

impl Default for DiffTab {
    fn default() -> Self {
        Self {
            filter: String::new(),
            matcher: (String::new(), None),
            preferred: None,
            files: Recent::new(16),
            contents: Recent::new(8),
            forced: HashSet::new(),
            view: DiffViewState::default(),
            scroll: ListScroll::default(),
            shown: None,
            open_submodule: None,
            ignore: None,
        }
    }
}

impl DiffTab {
    /// Indices of the files that pass the filter: either path matches it as a case-insensitive
    /// regular expression (`FileStatusList.IsFilterMatch`). While it is not one, e.g. half typed,
    /// it is taken as plain text.
    fn visible(&mut self, files: &[ChangedFile]) -> Vec<usize> {
        if self.matcher.0 != self.filter {
            self.matcher = (self.filter.clone(), filter_regex(&self.filter));
        }
        let Some(regex) = &self.matcher.1 else {
            return (0..files.len()).collect();
        };
        let matches = |p: &Path| regex.is_match(&display(p));
        (0..files.len())
            .filter(|&i| {
                matches(&files[i].path) || files[i].old_path.as_deref().is_some_and(matches)
            })
            .collect()
    }

    /// The selected file (index into `files`): the preferred one if this commit has it, otherwise
    /// the first listed.
    fn current(&self, files: &[ChangedFile], visible: &[usize]) -> Option<usize> {
        let find = |want: &Path, old: bool| {
            visible.iter().copied().find(|&i| {
                let path = if old {
                    files[i].old_path.as_deref()
                } else {
                    Some(files[i].path.as_path())
                };
                path == Some(want)
            })
        };
        self.preferred
            .as_deref()
            .and_then(|p| find(p, false).or_else(|| find(p, true)))
            .or_else(|| visible.first().copied())
    }
}

/// What the file filter `text` matches; `None` lets everything through.
pub(crate) fn filter_regex(text: &str) -> Option<Regex> {
    if text.is_empty() {
        return None;
    }
    let build = |pattern: &str| RegexBuilder::new(pattern).case_insensitive(true).build();
    build(text).or_else(|_| build(&regex::escape(text))).ok()
}

/// Draw the tab for the selected commit.
pub(crate) fn show(
    ui: &mut Ui,
    browse: &mut Browse,
    commit: Option<ObjectId>,
    work_tree: Option<&Path>,
) {
    let Some(commit) = commit else {
        note(ui, tr("No revision selected"));
        return;
    };
    let artificial = Artificial::of(commit);
    let files = match artificial {
        Some(which) => browse.artificial_files(which),
        None => browse.diff.files.get(&commit).cloned(),
    };
    if files.is_none() && artificial.is_none() {
        browse.loader.request(Slot::Files, move |runner, cache| {
            Loaded::Files(commit, load_files(runner, cache, commit))
        });
    }
    split_panes(
        ui,
        "diff_file_list",
        browse,
        |ui, browse| {
            let open = file_list(ui, &mut browse.diff, commit, files.as_ref(), work_tree);
            browse.open = open.or(browse.open.take());
        },
        |ui, browse| {
            if let Some(Ok(files)) = &files {
                viewer(ui, browse, commit, files);
            }
        },
    );
}

fn load_files(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: ObjectId,
) -> Result<Arc<FileList>, String> {
    let mut files =
        changed_files(runner, cache, &DiffSpec::new(commit)).map_err(|e| e.to_string())?;
    files.sort_by(|a, b| compare_paths(&a.path, &b.path));
    Ok(Arc::new(files))
}

/// GE's `PathFirstComparer` for a flat list: by directory, a subdirectory before the files next
/// to it (so files in the root come last), then by name.
pub(crate) fn compare_paths(a: &Path, b: &Path) -> Ordering {
    // Case-insensitive, lower case first on a tie.
    let text = |a: &str, b: &str| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| b.cmp(a))
    };
    let split = |p: &Path| {
        let dirs: Vec<String> = p
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .map(|c| display(c.as_os_str()))
            .collect();
        (dirs, p.file_name().map(display).unwrap_or_default())
    };
    let ((dirs_a, name_a), (dirs_b, name_b)) = (split(a), split(b));
    for (x, y) in dirs_a.iter().zip(&dirs_b) {
        let order = text(x, y);
        if order != Ordering::Equal {
            return order;
        }
    }
    dirs_b
        .len()
        .cmp(&dirs_a.len())
        .then_with(|| text(&name_a, &name_b))
}

/// GE's status icon (`FileStatusList.GetItemImageKey`).
pub(crate) fn status_icon(file: &ChangedFile) -> Icon {
    match file.status {
        ChangeStatus::Deleted => Icon::Removed,
        ChangeStatus::Added => Icon::Added,
        ChangeStatus::Unmerged => Icon::Warning,
        _ if file.is_submodule => Icon::Submodules,
        ChangeStatus::Renamed { score: 100 } => Icon::Renamed,
        ChangeStatus::Copied { .. } => Icon::Copied,
        _ => Icon::Modified,
    }
}

/// The text of a file row: `path`, or `new (old)` for a rename or copy.
fn row_label(path: &Path, old_path: Option<&Path>) -> String {
    match old_path {
        Some(old) => format!("{} ({})", display(path), display(old)),
        None => display(path),
    }
}

/// What a file window is asked to show for `file`.
fn open_request(kind: WindowKind, commit: ObjectId, file: &ChangedFile) -> Option<OpenRequest> {
    let path_kind = if file.is_submodule {
        PathKind::Submodule
    } else {
        PathKind::File
    };
    if kind == WindowKind::History && !has_history(commit, file) {
        return None;
    }
    // There is nothing to blame in a file the commit deleted, nor in a submodule.
    if kind == WindowKind::Blame && !can_blame(commit, file) {
        return None;
    }
    // A rename that is not committed: HEAD knows the file by its old name.
    let old_path = file.old_path.as_ref().filter(|_| is_artificial(commit));
    Some(OpenRequest {
        kind,
        commit,
        path: old_path.unwrap_or(&file.path).clone(),
        path_kind,
    })
}

/// For the work tree and the index it is the checked-out commit that is blamed, as in GE, so the
/// file has to be there.
fn can_blame(commit: ObjectId, file: &ChangedFile) -> bool {
    has_history(commit, file) && !file.is_submodule && file.status != ChangeStatus::Deleted
}

/// A new file of the work tree or the index has no history yet.
fn has_history(commit: ObjectId, file: &ChangedFile) -> bool {
    !is_artificial(commit) || file.status != ChangeStatus::Added
}

/// The filter box and the flat list of files. Returns a window the user asked for.
fn file_list(
    ui: &mut Ui,
    tab: &mut DiffTab,
    commit: ObjectId,
    files: Option<&Result<Arc<FileList>, String>>,
    work_tree: Option<&Path>,
) -> Option<OpenRequest> {
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    ui.add_sized(
        vec2(ui.available_width(), FILTER_HEIGHT),
        widgets::text_box(&mut tab.filter).hint_text(
            RichText::new(tr("Filter files using a regular expression..."))
                .family(fonts::bold_family()),
        ),
    )
    .accessible_name(tr("Filter files"));
    let files = match files {
        Some(Ok(files)) if !files.is_empty() => files,
        other => {
            let text = match other {
                None => tr("Loading…"),
                Some(Err(e)) => e,
                Some(Ok(_)) => tr("No changes"),
            };
            note(ui, text);
            return None;
        }
    };
    let visible = tab.visible(files);
    let mut current = tab.current(files, &visible);

    let area = ui.available_rect_before_wrap();
    let list_id = ui.make_persistent_id("diff_file_focus");
    ui.interact(area, list_id, Sense::focusable_noninteractive());
    let mut focused = ui.memory(|m| m.has_focus(list_id));
    let mut open = None;
    if focused && !visible.is_empty() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                list_id,
                EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let at = visible
            .iter()
            .position(|&i| Some(i) == current)
            .unwrap_or(0);
        let last = visible.len() - 1;
        let page = tab.scroll.page(ROW_HEIGHT);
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
            current = Some(visible[row]);
            tab.preferred = Some(files[visible[row]].path.clone());
        }
        // GE's hotkeys of the file list: H for the history, B for the blame.
        let hotkey = ui.input_mut(|i| {
            [(Key::H, WindowKind::History), (Key::B, WindowKind::Blame)]
                .into_iter()
                .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
        });
        if let Some((_, kind)) = hotkey
            && let Some(i) = current
        {
            open = open_request(kind, commit, &files[i]);
        }
    }

    // Like GE, the file shown is followed to the next commit even if it was never clicked.
    if tab.preferred.is_none() {
        tab.preferred = current.map(|i| files[i].path.clone());
    }
    let selection = current.map(|i| (commit, files[i].path.clone()));
    if tab.shown != selection {
        tab.scroll.reveal = visible.iter().position(|&i| Some(i) == current);
        tab.shown = selection;
    }
    let mut clicked = None;
    let mut submodule = None;
    let mut ignore = None;
    let of_work_tree = Artificial::of(commit) == Some(Artificial::WorkTree);
    tab.scroll.show(
        ui,
        "diff_file_scroll",
        ROW_HEIGHT,
        visible.len(),
        |ui, range| {
            for row in range {
                let i = visible[row];
                let selected = current == Some(i);
                let file = &files[i];
                let row = FileRow {
                    path: &file.path,
                    old_path: file.old_path.as_deref(),
                    icon: status_icon(file),
                };
                let response = file_row(ui, list_id, &row, selected, focused);
                // A right click selects too, so the menu acts on what is highlighted.
                if response.clicked() || response.secondary_clicked() {
                    clicked = Some(i);
                    focused = true;
                }
                // GE opens a submodule that is double-clicked.
                if file.is_submodule && response.double_clicked() {
                    submodule = Some(i);
                }
                context_menu(&response, |ui| {
                    if file.is_submodule {
                        let text = tr("Open submodule");
                        if menu_item(ui, Some(Icon::Submodules), text, None, true).clicked() {
                            submodule = Some(i);
                        }
                        menu_separator(ui);
                    }
                    let history = menu_item(
                        ui,
                        Some(Icon::FileHistory),
                        tr("File history"),
                        Some("H"),
                        has_history(commit, file),
                    );
                    if history.clicked() {
                        open = open_request(WindowKind::History, commit, file);
                    }
                    let can_blame = can_blame(commit, file);
                    let blame = menu_item(ui, Some(Icon::Blame), tr("Blame"), Some("B"), can_blame);
                    if blame.clicked() {
                        open = open_request(WindowKind::Blame, commit, file);
                    }
                    menu_separator(ui);
                    if of_work_tree && !file.is_submodule {
                        for (target, text) in IGNORE_ENTRIES {
                            let text = tr(text);
                            if menu_item(ui, None, text, None, true).clicked() {
                                ignore = Some((target, file.path.clone()));
                                ui.ctx().request_repaint();
                            }
                        }
                        menu_separator(ui);
                    }
                    copy_menu::paths_submenu(ui, work_tree, &file.path);
                });
            }
        },
    );
    if let Some(i) = clicked {
        ui.memory_mut(|m| m.request_focus(list_id));
        tab.preferred = Some(files[i].path.clone());
        tab.shown = Some((commit, files[i].path.clone()));
        ui.ctx().request_repaint();
    }
    if let Some(file) = submodule.map(|i| &files[i]) {
        // The commit of the row that was looked at; the work tree and the index have none.
        let commit = file.new_id.filter(|_| !is_artificial(commit));
        tab.open_submodule = Some((file.path.clone(), commit));
    }
    tab.ignore = ignore.or(tab.ignore.take());
    open
}

/// The entries of the file lists' context menus that add a file to an ignore file.
pub(crate) const IGNORE_ENTRIES: [(GitTextFile, &str); 2] = [
    (GitTextFile::GitIgnore, "Add file to .gitignore"),
    (GitTextFile::InfoExclude, "Add file to .git/info/exclude"),
];

/// What a row of a file list shows.
pub(crate) struct FileRow<'a> {
    pub(crate) path: &'a Path,
    pub(crate) old_path: Option<&'a Path>,
    pub(crate) icon: Icon,
}

/// One row, [`ROW_HEIGHT`] high.
pub(crate) fn file_row(
    ui: &mut Ui,
    list: Id,
    file: &FileRow<'_>,
    selected: bool,
    focused: bool,
) -> Response {
    let p = palette();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let label = row_label(file.path, file.old_path);
    let response = ui.interact(rect, list.with(("row", file.path)), Sense::CLICK);
    response.widget_info(|| WidgetInfo::selected(Role::ListItem, true, selected, label.clone()));

    let (mut text, mut decoration) = (p.text, p.text_muted);
    if selected {
        let bg = if focused {
            (text, decoration) = (p.grid_row_selected_text, p.file_selected_decoration);
            p.grid_row_selected
        } else {
            p.tree_selection_inactive_bg
        };
        ui.painter().rect_filled(rect, 0.0, bg);
    }
    let icon = Rect::from_min_size(
        pos2(rect.left() + ICON_X, rect.top() + 1.0),
        vec2(metrics::ICON_SIZE, metrics::ICON_SIZE),
    );
    icons::image(ui.ctx(), file.icon).paint_at(ui, icon);

    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let dir = match file.path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => format!("{}/", display(dir)),
        _ => String::new(),
    };
    let name = file.path.file_name().map(display).unwrap_or_default();
    let old = file.old_path.map(display);
    let job = |dir: &str, old: Option<&str>| {
        let mut job = LayoutJob::default();
        let format = |color| TextFormat::simple(font.clone(), color);
        job.append(dir, 0.0, format(decoration));
        job.append(&name, 0.0, format(text));
        if let Some(old) = old {
            job.append(&format!(" ({old})"), 0.0, format(decoration));
        }
        job
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let max = rect.width() - TEXT_X - 2.0;
    let mut galley = painter.layout_job(job(&dir, old.as_deref()));
    if galley.size().x > max {
        // As GE: shorten the old name first, then the directory; keep the file name.
        let old_len = old.as_deref().map_or(0, |o| o.chars().count());
        let dir_len = dir.chars().count();
        let (mut low, mut high) = (1, old_len + dir_len);
        while low <= high {
            let cut = usize::midpoint(low, high);
            let short_old = old.as_deref().map(|o| cut_start(o, cut.min(old_len)));
            let short_dir = cut_start(&dir, cut.saturating_sub(old_len));
            let shorter = painter.layout_job(job(&short_dir, short_old.as_deref()));
            let fits = shorter.size().x <= max;
            if fits || cut == old_len + dir_len {
                galley = shorter;
            }
            if fits {
                high = cut - 1;
            } else {
                low = cut + 1;
            }
        }
    }
    let y = (rect.center().y - galley.size().y / 2.0).round();
    painter.galley(pos2(rect.left() + TEXT_X, y), galley, text);
    response.on_hover_text(label)
}

/// `text` with its first `count` characters replaced by an ellipsis.
fn cut_start(text: &str, count: usize) -> String {
    if count == 0 {
        return text.to_owned();
    }
    std::iter::once('…')
        .chain(text.chars().skip(count))
        .collect()
}

/// The patch of the selected file.
fn viewer(ui: &mut Ui, browse: &mut Browse, commit: ObjectId, files: &[ChangedFile]) {
    let visible = browse.diff.visible(files);
    let Some(file) = browse.diff.current(files, &visible).map(|i| &files[i]) else {
        return;
    };
    if file.is_binary && !file.is_submodule {
        show_message(ui, &ViewMessage::Binary(display(&file.path)));
        return;
    }
    let key = DiffKey {
        commit,
        path: file.path.clone(),
        old_path: file.old_path.clone(),
    };
    let tab = &mut browse.diff;
    patch_view(
        ui,
        "diff_tab_view",
        &mut browse.loader,
        &mut tab.contents,
        &mut tab.forced,
        &mut tab.view,
        key,
    );
}

/// The patch `key` from the cache, or its read in the background.
pub(crate) fn patch_view(
    ui: &mut Ui,
    id: &str,
    loader: &mut Loader,
    contents: &mut Recent<DiffKey, DiffContent>,
    forced: &mut HashSet<DiffKey>,
    view: &mut DiffViewState,
    key: DiffKey,
) {
    let mut show_anyway = false;
    match contents.get(&key) {
        Some(DiffContent::Document(doc)) => {
            DiffView::new(doc).id_salt(id).show(ui, view);
        }
        Some(DiffContent::Message(message)) => {
            show_anyway =
                show_message(ui, message).clicked() && matches!(message, ViewMessage::TooLarge(_));
        }
        None => {
            note(ui, tr("Loading…"));
            let force = forced.contains(&key);
            loader.request(Slot::Diff, move |runner, cache| {
                let content = load_diff(runner, cache, &key, force);
                Loaded::Diff(key, content)
            });
            return;
        }
    }
    if show_anyway {
        contents.take(&key);
        forced.insert(key);
        ui.ctx().request_repaint();
    }
}

/// Read the patch of one file: of a commit, or of the work tree or the index.
fn read_diff(
    runner: &GitRunner,
    cache: &CommandCache,
    key: &DiffKey,
) -> gitext_git::Result<FileDiff> {
    let options = PatchOptions::default();
    let Some(which) = Artificial::of(key.commit) else {
        return file_diff(
            runner,
            cache,
            &DiffSpec::new(key.commit),
            &key.path,
            key.old_path.as_deref(),
            &options,
        );
    };
    // The entry says how to diff the file; gone from the status, it has no changes.
    match status(runner, &StatusOptions::default())?.entry(&key.path) {
        Some(entry) if which == Artificial::Index && entry.staged.is_some() => {
            staged_diff(runner, entry, &options)
        }
        Some(entry) if which == Artificial::WorkTree && entry.unstaged.is_some() => {
            unstaged_diff(runner, entry, &options)
        }
        _ => Ok(FileDiff::default()),
    }
}

/// Read and lay out one patch (slow for large ones: the changed words are matched here).
fn load_diff(runner: &GitRunner, cache: &CommandCache, key: &DiffKey, force: bool) -> DiffContent {
    let diff = read_diff(runner, cache, key);
    let unstaged = Artificial::of(key.commit) == Some(Artificial::WorkTree);
    if let Ok(diff) = &diff
        && let Some(doc) = submodule_text::document(runner, &key.path, diff, unstaged)
    {
        return DiffContent::Document(doc);
    }
    let size = |d: &FileDiff| d.raw.len() as u64;
    match diff {
        Err(e) => DiffContent::Message(ViewMessage::Text(e.to_string())),
        Ok(diff) if diff.files.is_empty() => DiffContent::Message(ViewMessage::NoChanges),
        Ok(diff) if !force && size(&diff) > SIZE_LIMIT => {
            DiffContent::Message(ViewMessage::TooLarge(size(&diff)))
        }
        Ok(diff) if diff.files.iter().all(|f| f.is_binary) => {
            DiffContent::Message(ViewMessage::Binary(display(&key.path)))
        }
        Ok(diff) => DiffContent::Document(build_document(&diff).0),
    }
}

/// For every line of a [`DiffDocument`], where it came from: `(hunk, line)` of the first file of
/// the patch, which is what staging lines takes. Header lines came from nowhere.
pub(crate) type LineMap = Vec<Option<(usize, usize)>>;

/// The patch as the viewer's lines. Without hunks (a pure rename or a mode change) the header
/// lines are all there is, shown as information.
pub(crate) fn build_document(diff: &FileDiff) -> (DiffDocument, LineMap) {
    let mut builder = DiffBuilder::default();
    // One entry per call to the builder, which adds one line each.
    let mut map = LineMap::new();
    let range = |start: u32, len: u32| match len {
        1 => start.to_string(),
        _ => format!("{start},{len}"),
    };
    for (file, patch) in diff.files.iter().enumerate() {
        for line in &patch.header {
            if patch.hunks.is_empty() {
                builder.info(line.as_str());
            } else {
                builder.file_header(line.as_str());
            }
            map.push(None);
        }
        for (h, hunk) in patch.hunks.iter().enumerate() {
            let parents = hunk.parents.len();
            let mut header = if parents == 0 {
                format!(
                    "@@ -{} +{} @@",
                    range(hunk.old_start, hunk.old_len),
                    range(hunk.new_start, hunk.new_len)
                )
            } else {
                let at = "@".repeat(parents + 1);
                let old: String = hunk
                    .parents
                    .iter()
                    .map(|&(start, len)| format!(" -{}", range(start, len)))
                    .collect();
                format!("{at}{old} +{} {at}", range(hunk.new_start, hunk.new_len))
            };
            if !hunk.section_header.is_empty() {
                header.push(' ');
                header.push_str(hunk.section_header.trim_start());
            }
            builder.hunk(header, hunk.old_start, hunk.new_start);
            map.push(None);
            for (l, line) in hunk.lines.iter().enumerate() {
                let text = line.text.as_str();
                // Lines of a combined diff are not staged one by one.
                map.push((file == 0 && parents == 0).then_some((h, l)));
                if parents > 0 && line.kind != LineKind::NoNewlineMarker {
                    let kind = match line.kind {
                        LineKind::Added => DiffLineKind::Added,
                        LineKind::Removed => DiffLineKind::Removed,
                        _ => DiffLineKind::Context,
                    };
                    builder.combined(parents, kind, text);
                    continue;
                }
                match line.kind {
                    LineKind::Context => builder.context(text),
                    LineKind::Added => builder.added(text),
                    LineKind::Removed => builder.removed(text),
                    LineKind::NoNewlineMarker => builder.no_newline(),
                };
            }
        }
    }
    (builder.build(), map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_sorted_like_ge() {
        let mut paths = [
            "z.txt",
            "src/b.rs",
            "Readme.md",
            "src/ui/a.rs",
            "docs/x.md",
            "src/A.rs",
            "a.txt",
        ];
        paths.sort_by(|a, b| compare_paths(Path::new(a), Path::new(b)));
        assert_eq!(
            paths,
            [
                "docs/x.md",
                "src/ui/a.rs",
                "src/A.rs",
                "src/b.rs",
                "a.txt",
                "Readme.md",
                "z.txt",
            ]
        );
    }

    #[test]
    fn cutting_the_start_of_a_path() {
        assert_eq!(cut_start("src/ui/", 0), "src/ui/");
        assert_eq!(cut_start("src/ui/", 4), "…ui/");
    }

    #[test]
    fn the_file_filter_is_a_case_insensitive_regex_or_else_plain_text() {
        assert!(filter_regex("").is_none());
        let rs = filter_regex(r"\.RS$").unwrap();
        assert!(rs.is_match("src/main.rs"));
        assert!(!rs.is_match("src/main.rs.orig"));
        // Half typed, or a lookahead the engine lacks: the text itself is searched for.
        let open = filter_regex("Copy (").unwrap();
        assert!(open.is_match("docs/copy (2).txt"));
        assert!(!open.is_match("docs/copy.txt"));
        assert!(!filter_regex("^(?!x)").unwrap().is_match("src/main.rs"));
    }
}
