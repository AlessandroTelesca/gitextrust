//! The "File tree" tab: the tree of the selected commit, read directory by directory as folders
//! are opened, and the contents of the selected file, like GE's `RevisionFileTreeControl`.

use gitext_i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{
    EventFilter, FontId, Id, Key, Modifiers, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use gitext_git::{
    CommandCache, EntryKind, GitRunner, ObjectId, TreeEntry, is_binary, list_index, list_tree,
    read_blob,
};
use gitext_ui::diff_view::{DiffViewState, ViewMessage, show_message};
use gitext_ui::text_view::{TextDocument, TextView};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons};

use crate::artificial::{Artificial, is_artificial};
use crate::browse::{
    Browse, ListScroll, Loaded, Loader, Recent, SIZE_LIMIT, Slot, display, note, split_panes,
};
use crate::copy_menu;
use crate::left_panel::{
    CHEVRON_MARGIN, CHEVRON_WIDTH, ICON_TEXT_GAP, ROW_HEIGHT, SELECTION_INSET, paint_chevron,
    row_content_x,
};
use crate::ui_chrome::{context_menu, menu_item, menu_separator};
use crate::windows::{OpenRequest, PathKind, WindowKind};

/// The entries of one directory, folders first.
pub(crate) type Listing = Result<Arc<Vec<TreeEntry>>, String>;

/// What the viewer shows for a path of a commit.
pub(crate) enum FileContent {
    Text(TextDocument),
    Message(ViewMessage),
    /// A folder, or a path this commit does not have.
    Nothing,
}

/// State of the File tree tab. Open folders and the selected path are kept across commits.
pub(crate) struct TreeTab {
    /// Directory listings per commit; the root's key is the empty path.
    pub(crate) listings: Recent<ObjectId, HashMap<PathBuf, Listing>>,
    pub(crate) contents: Recent<(ObjectId, PathBuf), FileContent>,
    expanded: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    /// Files above the size limit that the user asked to see.
    forced: HashSet<(ObjectId, PathBuf)>,
    view: DiffViewState,
    scroll: ListScroll,
}

impl Default for TreeTab {
    fn default() -> Self {
        Self {
            listings: Recent::new(8),
            contents: Recent::new(8),
            expanded: HashSet::new(),
            selected: None,
            forced: HashSet::new(),
            view: DiffViewState::default(),
            scroll: ListScroll::default(),
        }
    }
}

impl TreeTab {
    pub(crate) fn add_listings(&mut self, commit: ObjectId, dirs: Vec<(PathBuf, Listing)>) {
        let mut map = self.listings.take(&commit).unwrap_or_default();
        map.extend(dirs);
        self.listings.insert(commit, map);
    }
}

/// One visible row of the tree.
struct Row {
    path: PathBuf,
    name: String,
    depth: usize,
    kind: EntryKind,
    expanded: bool,
}

/// The rows below `dir` that are visible.
fn flatten(
    listings: &HashMap<PathBuf, Listing>,
    expanded: &HashSet<PathBuf>,
    dir: &Path,
    depth: usize,
    out: &mut Vec<Row>,
) {
    let Some(Ok(entries)) = listings.get(dir) else {
        return;
    };
    for entry in entries.iter() {
        let path = dir.join(&entry.name);
        let open = entry.kind == EntryKind::Tree && expanded.contains(&path);
        out.push(Row {
            path: path.clone(),
            name: display(&entry.name),
            depth,
            kind: entry.kind,
            expanded: open,
        });
        if open {
            flatten(listings, expanded, &path, depth + 1, out);
        }
    }
}

/// The open folders (and the root) that are visible but not listed yet.
fn unlisted(
    listings: &HashMap<PathBuf, Listing>,
    expanded: &HashSet<PathBuf>,
    dir: &Path,
    out: &mut Vec<PathBuf>,
) {
    match listings.get(dir) {
        None => out.push(dir.to_path_buf()),
        Some(Err(_)) => {}
        Some(Ok(entries)) => {
            for entry in entries.iter().filter(|e| e.kind == EntryKind::Tree) {
                let path = dir.join(&entry.name);
                if expanded.contains(&path) {
                    unlisted(listings, expanded, &path, out);
                }
            }
        }
    }
}

/// The entries of `dir`: of a commit's tree, or for the work tree and the index the files of the
/// index, as GE lists both.
fn list_dir(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: ObjectId,
    dir: &Path,
) -> gitext_git::Result<Vec<TreeEntry>> {
    if is_artificial(commit) {
        list_index(runner, dir)
    } else {
        list_tree(runner, cache, &commit, dir)
    }
}

/// List `dirs` and, below them, every folder in `expanded`.
fn load_dirs(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: ObjectId,
    mut dirs: Vec<PathBuf>,
    expanded: &HashSet<PathBuf>,
) -> Vec<(PathBuf, Listing)> {
    let mut out = Vec::new();
    while let Some(dir) = dirs.pop() {
        let listing = list_dir(runner, cache, commit, &dir)
            .map(|mut entries| {
                entries.sort_by_cached_key(|e| {
                    let name = display(&e.name);
                    (e.kind != EntryKind::Tree, name.to_lowercase(), name)
                });
                Arc::new(entries)
            })
            .map_err(|e| e.to_string());
        if let Ok(entries) = &listing {
            dirs.extend(
                entries
                    .iter()
                    .filter(|e| e.kind == EntryKind::Tree)
                    .map(|e| dir.join(&e.name))
                    .filter(|p| expanded.contains(p)),
            );
        }
        out.push((dir, listing));
    }
    out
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
    let tab = &mut browse.tree;
    let mut missing = Vec::new();
    match tab.listings.get(&commit) {
        Some(map) => unlisted(map, &tab.expanded, Path::new(""), &mut missing),
        None => missing.push(PathBuf::new()),
    }
    if !missing.is_empty() {
        let expanded = tab.expanded.clone();
        browse.loader.request(Slot::Dirs, move |runner, cache| {
            Loaded::Dirs(commit, load_dirs(runner, cache, commit, missing, &expanded))
        });
    }
    split_panes(
        ui,
        "file_tree_list",
        browse,
        |ui, browse| {
            let open = tree(ui, &mut browse.tree, commit, work_tree);
            browse.open = open.or(browse.open.take());
        },
        |ui, browse| viewer(ui, browse, commit),
    );
}

/// What the user did in the tree.
enum Command {
    Select(usize),
    Expand(usize),
    Collapse(usize),
}

fn keyboard(ui: &Ui, rows: &[Row], selected: Option<usize>, page: usize) -> Option<Command> {
    let last = rows.len().checked_sub(1)?;
    let key = ui.input_mut(|i| {
        [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
        ]
        .into_iter()
        .find(|&key| i.consume_key(Modifiers::NONE, key))
    })?;
    let Some(at) = selected else {
        return Some(Command::Select(if key == Key::End { last } else { 0 }));
    };
    let row = &rows[at];
    let folder = row.kind == EntryKind::Tree;
    Some(match key {
        Key::ArrowUp => Command::Select(at.saturating_sub(1)),
        Key::ArrowDown => Command::Select((at + 1).min(last)),
        Key::PageUp => Command::Select(at.saturating_sub(page)),
        Key::PageDown => Command::Select((at + page).min(last)),
        Key::Home => Command::Select(0),
        Key::End => Command::Select(last),
        Key::ArrowLeft if row.expanded => Command::Collapse(at),
        Key::ArrowLeft => Command::Select(rows[..at].iter().rposition(|r| r.depth < row.depth)?),
        Key::ArrowRight if folder && !row.expanded => Command::Expand(at),
        Key::ArrowRight if folder => Command::Select((at + 1).min(last)),
        _ => return None,
    })
}

/// What a file window is asked to show for `row`.
fn open_request(kind: WindowKind, commit: ObjectId, row: &Row) -> Option<OpenRequest> {
    let path_kind = match row.kind {
        EntryKind::Tree => PathKind::Folder,
        EntryKind::Commit => PathKind::Submodule,
        EntryKind::Blob | EntryKind::Symlink => PathKind::File,
    };
    if kind == WindowKind::Blame && path_kind != PathKind::File {
        return None;
    }
    Some(OpenRequest {
        kind,
        commit,
        path: row.path.clone(),
        path_kind,
    })
}

/// The tree pane. Returns a window the user asked for.
fn tree(
    ui: &mut Ui,
    tab: &mut TreeTab,
    commit: ObjectId,
    work_tree: Option<&Path>,
) -> Option<OpenRequest> {
    let problem = match tab.listings.get(&commit).and_then(|m| m.get(Path::new(""))) {
        None => Some(tr("Loading…").to_owned()),
        Some(Err(e)) => Some(e.clone()),
        Some(Ok(entries)) if entries.is_empty() => Some(tr("No files").to_owned()),
        Some(Ok(_)) => None,
    };
    if let Some(problem) = problem {
        note(ui, &problem);
        return None;
    }
    let map = tab.listings.get(&commit)?;
    let mut rows = Vec::new();
    flatten(map, &tab.expanded, Path::new(""), 0, &mut rows);

    let area = ui.available_rect_before_wrap();
    let tree_id = ui.make_persistent_id("file_tree_focus");
    ui.interact(area, tree_id, Sense::focusable_noninteractive());
    let mut focused = ui.memory(|m| m.has_focus(tree_id));
    let selected = tab
        .selected
        .as_ref()
        .and_then(|s| rows.iter().position(|r| &r.path == s));
    let mut command = None;
    let mut by_keyboard = false;
    let mut open = None;
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                tree_id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        command = keyboard(ui, &rows, selected, tab.scroll.page(ROW_HEIGHT));
        by_keyboard = command.is_some();
        // GE's hotkeys of the file tree: H for the history, B for the blame.
        let hotkey = ui.input_mut(|i| {
            [(Key::H, WindowKind::History), (Key::B, WindowKind::Blame)]
                .into_iter()
                .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
        });
        if let Some((_, kind)) = hotkey
            && let Some(at) = selected
        {
            open = open_request(kind, commit, &rows[at]);
        }
    }

    tab.scroll.show(
        ui,
        "file_tree_scroll",
        ROW_HEIGHT,
        rows.len(),
        |ui, range| {
            for i in range {
                let row = &rows[i];
                let is_selected = selected == Some(i);
                let (c, response) = tree_row(ui, tree_id, i, row, is_selected, focused);
                if let Some(c) = c {
                    command = Some(c);
                    focused = true;
                    ui.memory_mut(|m| m.request_focus(tree_id));
                }
                context_menu(&response, |ui| {
                    let history = menu_item(
                        ui,
                        Some(Icon::FileHistory),
                        tr("File history"),
                        Some("H"),
                        true,
                    );
                    if history.clicked() {
                        open = open_request(WindowKind::History, commit, row);
                    }
                    let can_blame = matches!(row.kind, EntryKind::Blob | EntryKind::Symlink);
                    let blame = menu_item(ui, Some(Icon::Blame), tr("Blame"), Some("B"), can_blame);
                    if blame.clicked() {
                        open = open_request(WindowKind::Blame, commit, row);
                    }
                    menu_separator(ui);
                    copy_menu::paths_submenu(ui, work_tree, &row.path);
                });
            }
        },
    );

    match command {
        Some(Command::Select(i)) => {
            tab.selected = Some(rows[i].path.clone());
            if by_keyboard {
                tab.scroll.reveal = Some(i);
            }
        }
        Some(Command::Expand(i)) => {
            tab.expanded.insert(rows[i].path.clone());
        }
        Some(Command::Collapse(i)) => {
            tab.expanded.remove(&rows[i].path);
        }
        None => return open,
    }
    ui.ctx().request_repaint();
    open
}

/// One row: chevron, icon and name. A click selects; the chevron or a double click opens and
/// closes folders.
fn tree_row(
    ui: &mut Ui,
    tree: Id,
    index: usize,
    row: &Row,
    selected: bool,
    focused: bool,
) -> (Option<Command>, Response) {
    let p = palette();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let x0 = rect.left() + row_content_x(row.depth);
    let folder = row.kind == EntryKind::Tree;
    let path = display(&row.path);
    let response = ui.interact(rect, tree.with(("row", &row.path)), Sense::CLICK);
    response.widget_info(|| WidgetInfo::selected(Role::TreeItem, true, selected, path.clone()));

    let toggle = || {
        if row.expanded {
            Command::Collapse(index)
        } else {
            Command::Expand(index)
        }
    };
    let mut command = None;
    if folder {
        let width = CHEVRON_MARGIN + CHEVRON_WIDTH + CHEVRON_MARGIN;
        let chevron = Rect::from_min_size(pos2(x0 - width, rect.top()), vec2(width, ROW_HEIGHT));
        let button = ui.interact(chevron, tree.with(("chevron", &row.path)), Sense::CLICK);
        button.widget_info(|| {
            let verb = if row.expanded {
                tr("Collapse")
            } else {
                tr("Expand")
            };
            WidgetInfo::labeled(Role::Button, true, format!("{verb} {path}"))
        });
        if button.clicked() {
            command = Some(toggle());
        }
        paint_chevron(ui, chevron.center(), row.expanded);
    }
    if command.is_none() {
        if folder && response.double_clicked() {
            command = Some(toggle());
        } else if response.clicked() || response.secondary_clicked() {
            command = Some(Command::Select(index));
        }
    }

    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let galley = ui.painter().layout_no_wrap(row.name.clone(), font, p.text);
    let label = Rect::from_min_size(
        pos2(x0, rect.top()),
        vec2(
            SELECTION_INSET * 2.0 + metrics::ICON_SIZE + ICON_TEXT_GAP + galley.size().x.ceil(),
            ROW_HEIGHT,
        ),
    );
    if selected {
        let (fill, border) = if focused {
            (p.tree_selection_bg, p.tree_selection_border)
        } else {
            (
                p.tree_selection_inactive_bg,
                p.tree_selection_inactive_border,
            )
        };
        ui.painter().rect_filled(label, 0.0, fill);
        ui.painter()
            .rect_stroke(label, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
    }
    let icon = Rect::from_min_size(
        pos2(label.left() + SELECTION_INSET, rect.top() + 1.0),
        vec2(metrics::ICON_SIZE, metrics::ICON_SIZE),
    );
    let image = match row.kind {
        EntryKind::Tree => Icon::FolderClosed,
        EntryKind::Commit => Icon::Submodules,
        EntryKind::Blob | EntryKind::Symlink => Icon::File,
    };
    icons::image(ui.ctx(), image).paint_at(ui, icon);
    let y = (rect.center().y - galley.size().y / 2.0).round();
    ui.painter()
        .galley(pos2(icon.right() + ICON_TEXT_GAP, y), galley, p.text);
    (command, response)
}

/// The contents of the selected file.
fn viewer(ui: &mut Ui, browse: &mut Browse, commit: ObjectId) {
    let tab = &mut browse.tree;
    let Some(path) = tab.selected.clone() else {
        return;
    };
    file_view(
        ui,
        "file_tree_view",
        &mut browse.loader,
        &mut tab.contents,
        &mut tab.forced,
        &mut tab.view,
        (commit, path),
    );
}

/// The contents of the file `key` (commit, path) from the cache, or their read in the background.
pub(crate) fn file_view(
    ui: &mut Ui,
    id: &str,
    loader: &mut Loader,
    contents: &mut Recent<(ObjectId, PathBuf), FileContent>,
    forced: &mut HashSet<(ObjectId, PathBuf)>,
    view: &mut DiffViewState,
    key: (ObjectId, PathBuf),
) {
    let mut show_anyway = false;
    match contents.get(&key) {
        Some(FileContent::Text(doc)) => {
            TextView::new(doc).id_salt(id).show(ui, view);
        }
        Some(FileContent::Message(message)) => {
            show_anyway =
                show_message(ui, message).clicked() && matches!(message, ViewMessage::TooLarge(_));
        }
        Some(FileContent::Nothing) => {}
        None => {
            note(ui, tr("Loading…"));
            let force = forced.contains(&key);
            loader.request(Slot::Content, move |runner, cache| {
                let content = load_content(runner, cache, key.0, &key.1, force);
                Loaded::Content(key, content)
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

/// Look `path` up in its directory and read it.
fn load_content(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: ObjectId,
    path: &Path,
    force: bool,
) -> FileContent {
    let parent = path.parent().unwrap_or(Path::new(""));
    // Listing fails when the commit has no such directory.
    let Ok(entries) = list_dir(runner, cache, commit, parent) else {
        return FileContent::Nothing;
    };
    let Some(entry) = entries
        .iter()
        .find(|e| Some(e.name.as_os_str()) == path.file_name())
    else {
        return FileContent::Nothing;
    };
    match entry.kind {
        EntryKind::Tree => return FileContent::Nothing,
        EntryKind::Commit => {
            let line = trf("Subproject commit {0}", &[&entry.id]);
            return FileContent::Text(TextDocument::new(&line));
        }
        EntryKind::Blob | EntryKind::Symlink => {}
    }
    // GE shows the working directory's files as they are on disk.
    if Artificial::of(commit) == Some(Artificial::WorkTree) {
        return load_file(&runner.cwd().join(path), path, force);
    }
    if let Some(size) = entry.size
        && size > SIZE_LIMIT
        && !force
    {
        return FileContent::Message(ViewMessage::TooLarge(size));
    }
    match read_blob(runner, &entry.id) {
        Err(e) => FileContent::Message(ViewMessage::Text(e.to_string())),
        // The index does not know sizes.
        Ok(data) if data.len() as u64 > SIZE_LIMIT && !force => {
            FileContent::Message(ViewMessage::TooLarge(data.len() as u64))
        }
        Ok(data) => content_of(&data, path),
    }
}

fn content_of(data: &[u8], path: &Path) -> FileContent {
    if is_binary(data) {
        FileContent::Message(ViewMessage::Binary(display(path)))
    } else {
        FileContent::Text(TextDocument::new(&String::from_utf8_lossy(data)))
    }
}

/// The contents of `file` on disk (a symbolic link: its target); nothing if it is gone.
fn load_file(file: &Path, path: &Path, force: bool) -> FileContent {
    let Ok(meta) = std::fs::symlink_metadata(file) else {
        return FileContent::Nothing;
    };
    let data = if meta.is_symlink() {
        std::fs::read_link(file).map(|to| to.into_os_string().into_encoded_bytes())
    } else if !meta.is_file() {
        return FileContent::Nothing;
    } else if meta.len() > SIZE_LIMIT && !force {
        return FileContent::Message(ViewMessage::TooLarge(meta.len()));
    } else {
        std::fs::read(file)
    };
    match data {
        Ok(data) => content_of(&data, path),
        Err(e) => FileContent::Message(ViewMessage::Text(e.to_string())),
    }
}
