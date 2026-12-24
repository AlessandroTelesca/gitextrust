//! The left panel: GE's `RepoObjectsTree` (`LeftPanel/RepoObjectsTree.axaml`), without
//! worktrees. A 25 px tool strip, a 26 px search row and the tree of branches, remotes, tags,
//! submodules and stashes, every row painted by one routine (indent, chevron, icon, label, label-only
//! selection).
//!
//! Colours and sizes are quoted from `Styles/GitExtensionsVisualParity.axaml`
//! (`TreeView.gitextensions-native-tree` / `gitextensions-explorer-tree`) and the axaml above.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use egui::{
    EventFilter, FontFamily, FontId, Id, Key, Modifiers, Pos2, Rect, Role, ScrollArea, Sense,
    Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use gitext_git::{GitRef, ObjectId, RefKind, Stash};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, fonts, icons, widgets};

use crate::Action;
use crate::branch_menu::tree_menu;
use crate::branch_ops::BranchCommand;
use crate::remote_ops::RemoteCommand;
use crate::remotes_menu;
use crate::remotes_ops::RemotesCommand;
use crate::repo::{RefNode, RemoteNode, RepoView};
use crate::stash_menu;
use crate::stash_ops::{StashCommand, StashStart};
use crate::stash_view::stash_label;
use crate::submodule_ops::SubmoduleCommand;
use crate::submodule_tree::PanelNode;
use crate::tag_menu;
use crate::tag_ops::TagCommand;
use crate::ui_chrome::{context_menu, menu_item, menu_separator};

/// `RowDefinitions="25,26,*"`: the tool strip row.
const STRIP_HEIGHT: f32 = 25.0;
/// The search row (textbox 23 high, search button 26x26).
const SEARCH_ROW_HEIGHT: f32 = 26.0;
const SEARCH_BOX_HEIGHT: f32 = 23.0;
const SEARCH_BUTTON_SIZE: f32 = 26.0;
/// `gitextensions-tree-toolbar` buttons: "16px images in 23x22 item allocations".
const STRIP_BUTTON: Vec2 = vec2(23.0, 22.0);

/// Row height. `TreeViewItem.gitextensions-native-tree` has `MinHeight 18`; the selection border
/// (1 px) around the 16 px icon is exactly 18.
pub(crate) const ROW_HEIGHT: f32 = 18.0;
/// `GitExtensionsTreeViewItemIndent` (WinForms `TreeView.Indent` at 96 DPI).
pub(crate) const INDENT: f32 = 19.0;
/// `PART_ExpandCollapseChevronContainer`: `Width="12"`, margin `GitExtensionsTreeViewChevronMargin` = `4,0`.
pub(crate) const CHEVRON_WIDTH: f32 = 12.0;
pub(crate) const CHEVRON_MARGIN: f32 = 4.0;
/// `RepoObjectsTree.CreateHeader`: icon and text `Spacing = 3`.
pub(crate) const ICON_TEXT_GAP: f32 = 3.0;
/// `PART_NativeSelectionBorder` (explorer tree): `Padding="1,0"`, `BorderThickness="1"`.
pub(crate) const SELECTION_INSET: f32 = 2.0;
const ICON_SIZE: f32 = metrics::ICON_SIZE;

/// `treeMain` has `gitextensions-hide-tree-selection`: without keyboard focus the selection border
/// and fill are transparent (the palette's `tree_selection_inactive_*` colours are only used when
/// this is `false`).
const HIDE_INACTIVE_SELECTION: bool = true;

/// Row key of the "Submodules" header, after the tags, and its toggle in the tool strip.
const SUBMODULES_KEY: &str = "m";
const SUBMODULES_TOGGLE: usize = 4;

/// Row key of the "Stashes" header, the last section, and its toggle in the tool strip.
const STASHES_KEY: &str = "s";
const STASHES_TOGGLE: usize = 5;

/// The sections that hold refs.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Branches,
    Remotes,
    Tags,
}

impl Section {
    const ALL: [Section; 3] = [Section::Branches, Section::Remotes, Section::Tags];

    /// Row key of the section header (also the prefix of the keys below it).
    fn key(self) -> &'static str {
        match self {
            Section::Branches => "b",
            Section::Remotes => "r",
            Section::Tags => "t",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Section::Branches => "Branches",
            Section::Remotes => "Remotes",
            Section::Tags => "Tags",
        }
    }

    /// `Images.BranchLocalRoot` / `BranchRemoteRoot` / `TagHorizontal` (nearest existing icons).
    fn icon(self) -> Icon {
        match self {
            Section::Branches => Icon::BranchLocal,
            Section::Remotes => Icon::Remote,
            Section::Tags => Icon::Tag,
        }
    }

    /// `Images.BranchLocal` / `BranchRemote` / `TagHorizontal`.
    fn leaf_icon(self) -> Icon {
        match self {
            Section::Branches => Icon::BranchLocal,
            Section::Remotes => Icon::BranchRemote,
            Section::Tags => Icon::Tag,
        }
    }

    fn node(self, view: &RepoView) -> &RefNode {
        match self {
            Section::Branches => &view.ref_tree.branches,
            Section::Remotes => &view.ref_tree.remotes,
            Section::Tags => &view.ref_tree.tags,
        }
    }

    /// Index of the section's toggle in the tool strip.
    fn toggle(self) -> usize {
        match self {
            Section::Branches => 0,
            Section::Remotes => 1,
            Section::Tags => 3,
        }
    }
}

/// The toggles of the tool strip, in GE's order after "Collapse all". The flag says whether the
/// tree has the section: it has none for the work trees yet.
const TOGGLES: [(&str, Icon, bool); 6] = [
    ("Branches", Icon::BranchLocal, true),
    ("Remotes", Icon::Remote, true),
    ("Worktrees", Icon::Worktree, false),
    ("Tags", Icon::Tag, true),
    ("Submodules", Icon::Submodules, true),
    ("Stashes", Icon::Stash, true),
];

/// UI state of the tree, kept in egui's temporary memory between frames.
#[derive(Clone, Default)]
struct TreeState {
    /// Work tree of the repository the state belongs to; reset when it changes.
    repo: PathBuf,
    /// Toggle buttons that are switched off (indexed like [`TOGGLES`]).
    hidden: [bool; 6],
    /// Row keys of collapsed folders and sections (all but the stashes are expanded at first).
    collapsed: HashSet<String>,
    /// Row key of the selected node. Kept when the grid selects a commit that is no ref tip.
    selected: Option<String>,
    /// Commit of the selected node, if it is a leaf.
    selected_target: Option<ObjectId>,
    /// Grid selection the tree was last synced to.
    synced: Option<ObjectId>,
    /// Row to bring into view on the next paint.
    scroll_to: Option<String>,
    /// Give the tree keyboard focus on the next frame.
    focus_tree: bool,
    search: String,
    /// The text changed since the matches were computed.
    search_changed: bool,
    /// Matches of the last search, in breadth-first order; rotated on every "next".
    matches: Vec<String>,
    /// The keys of `matches`, painted with the search background.
    marked: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Section,
    Folder,
    Leaf,
}

/// One visible row of the flattened tree.
struct Row<'a> {
    key: String,
    depth: usize,
    kind: Kind,
    name: &'a str,
    icon: Icon,
    expanded: bool,
    has_children: bool,
    leaf: Option<&'a GitRef>,
    stash: Option<&'a Stash>,
    /// The top project or a submodule.
    project: Option<&'a PanelNode>,
}

/// Row key of the folder of the inactive remotes (GE's "Inactive").
const INACTIVE_KEY: &str = "r!";

/// `skip`: row keys that are shown elsewhere (the inactive remotes).
fn push_children<'a>(
    st: &TreeState,
    parent: &'a RefNode,
    prefix: &str,
    depth: usize,
    section: Section,
    skip: &[String],
    out: &mut Vec<Row<'a>>,
) {
    for child in &parent.children {
        let key = format!("{prefix}/{}", child.name);
        if skip.contains(&key) {
            continue;
        }
        match &child.leaf {
            Some(r) => out.push(Row {
                key,
                depth,
                kind: Kind::Leaf,
                name: &child.name,
                icon: section.leaf_icon(),
                expanded: false,
                has_children: false,
                leaf: Some(r),
                stash: None,
                project: None,
            }),
            None => {
                let expanded = !st.collapsed.contains(&key);
                // GE: `Images.BranchFolder` for path nodes, `Images.Remote` for a remote.
                let icon = if section == Section::Remotes && depth == 1 {
                    Icon::Remote
                } else {
                    Icon::FolderClosed
                };
                out.push(Row {
                    key: key.clone(),
                    depth,
                    kind: Kind::Folder,
                    name: &child.name,
                    icon,
                    expanded,
                    has_children: !child.children.is_empty(),
                    leaf: None,
                    stash: None,
                    project: None,
                });
                if expanded {
                    push_children(st, child, &key, depth + 1, section, skip, out);
                }
            }
        }
    }
}

/// The rows that are visible (sections that are switched on, expanded nodes only).
fn flatten<'a>(st: &TreeState, view: &'a RepoView) -> Vec<Row<'a>> {
    let mut out = Vec::new();
    for section in Section::ALL {
        if st.hidden[section.toggle()] {
            continue;
        }
        let node = section.node(view);
        let key = section.key();
        let expanded = !st.collapsed.contains(key);
        let inactive: Vec<&str> = match section {
            Section::Remotes => inactive_remotes(view),
            _ => Vec::new(),
        };
        let skip: Vec<String> = inactive
            .iter()
            .map(|name| format!("{key}/{name}"))
            .collect();
        let empty = match section {
            Section::Remotes => empty_remotes(view),
            _ => Vec::new(),
        };
        out.push(Row {
            key: key.to_owned(),
            depth: 0,
            kind: Kind::Section,
            name: section.title(),
            icon: section.icon(),
            expanded,
            has_children: !node.children.is_empty() || !inactive.is_empty() || !empty.is_empty(),
            leaf: None,
            stash: None,
            project: None,
        });
        if expanded {
            let from = out.len();
            push_children(st, node, key, 1, section, &skip, &mut out);
            push_empty_remotes(key, &empty, from, &mut out);
            push_inactive(st, node, &inactive, &mut out);
        }
    }
    if !st.hidden[SUBMODULES_TOGGLE] {
        push_submodules(st, view, &mut out);
    }
    if !st.hidden[STASHES_TOGGLE] {
        push_stashes(st, view, &mut out);
    }
    out
}

/// The top project of the submodule tree, if there is one.
fn top_project(view: &RepoView) -> Option<&PanelNode> {
    let panel = &view.submodules.loaded()?.panel;
    let none = panel.children.is_empty() && panel.current;
    (!none).then_some(panel)
}

fn push_submodules<'a>(st: &TreeState, view: &'a RepoView, out: &mut Vec<Row<'a>>) {
    let expanded = !st.collapsed.contains(SUBMODULES_KEY);
    let top = top_project(view);
    out.push(Row {
        key: SUBMODULES_KEY.to_owned(),
        depth: 0,
        kind: Kind::Section,
        name: "Submodules",
        icon: Icon::FolderSubmodule,
        expanded,
        has_children: top.is_some(),
        leaf: None,
        stash: None,
        project: None,
    });
    if let Some(top) = top
        && expanded
    {
        push_project(st, top, SUBMODULES_KEY, 1, out);
    }
}

fn push_project<'a>(
    st: &TreeState,
    node: &'a PanelNode,
    prefix: &str,
    depth: usize,
    out: &mut Vec<Row<'a>>,
) {
    let key = format!("{prefix}/{}", node.key);
    let expanded = !st.collapsed.contains(&key);
    let has_children = !node.children.is_empty();
    let is_project = node.work_tree.is_some();
    out.push(Row {
        key: key.clone(),
        depth,
        kind: if has_children {
            Kind::Folder
        } else {
            Kind::Leaf
        },
        name: &node.label,
        icon: if is_project {
            Icon::FolderSubmodule
        } else {
            Icon::FolderClosed
        },
        expanded: expanded && has_children,
        has_children,
        leaf: None,
        stash: None,
        project: is_project.then_some(node),
    });
    if expanded {
        for child in &node.children {
            push_project(st, child, &key, depth + 1, out);
        }
    }
}

/// GE's context menu of a `SubmoduleNode`.
fn submodule_menu(ui: &mut Ui, node: &PanelNode, actions: &mut Vec<Action>) {
    let Some(work_tree) = &node.work_tree else {
        return;
    };
    let mut entry = |ui: &mut Ui, icon: Option<Icon>, text: &str, command: SubmoduleCommand| {
        if menu_item(ui, icon, text, None, true).clicked() {
            actions.push(Action::Submodule(command));
            ui.close();
        }
    };
    if !node.current {
        let open = SubmoduleCommand::Open {
            work_tree: work_tree.clone(),
            select: None,
        };
        entry(ui, Some(Icon::FolderOpen), "Open", open);
    }
    let new = SubmoduleCommand::OpenNew(work_tree.clone());
    entry(ui, None, "Open in a new window", new);
    menu_separator(ui);
    if node.current {
        let icon = Some(Icon::Submodules);
        entry(ui, icon, "Manage...", SubmoduleCommand::Manage);
    }
    if let Some((superproject, path)) = &node.parent {
        let update = SubmoduleCommand::Update {
            superproject: superproject.clone(),
            path: path.clone(),
        };
        entry(ui, Some(Icon::SubmodulesUpdate), "Update", update);
    }
    if node.current {
        let icon = Some(Icon::SubmodulesSync);
        entry(ui, icon, "Synchronize", SubmoduleCommand::SynchronizeAll);
    }
    menu_separator(ui);
    let reset = SubmoduleCommand::Reset(work_tree.clone());
    entry(ui, Some(Icon::ResetWorkingDirChanges), "Reset", reset);
    let stash = SubmoduleCommand::Stash(work_tree.clone());
    entry(ui, Some(Icon::Stash), "Stash", stash);
    let commit = SubmoduleCommand::Commit(work_tree.clone());
    entry(ui, Some(Icon::CommitDirtySubmodules), "Commit", commit);
}

fn inactive_remotes(view: &RepoView) -> Vec<&str> {
    let remotes = view.upstreams.as_ref().map(|u| &u.remote_nodes);
    let remotes = remotes.map(Vec::as_slice).unwrap_or_default();
    remotes
        .iter()
        .filter(|r| r.disabled)
        .map(|r| r.name.as_str())
        .collect()
}

/// The active remotes of which no branch was fetched: there is no ref to make their folder from.
fn empty_remotes(view: &RepoView) -> Vec<&str> {
    let remotes = view.upstreams.as_ref().map(|u| &u.remote_nodes);
    let remotes = remotes.map(Vec::as_slice).unwrap_or_default();
    remotes
        .iter()
        .filter(|r| !r.disabled)
        .map(|r| r.name.as_str())
        // A remote's name may have slashes, which the tree shows as folders.
        .filter(|name| {
            let mut node = Some(&view.ref_tree.remotes);
            for part in name.split('/') {
                node = node.and_then(|n| {
                    n.children
                        .iter()
                        .find(|c| c.leaf.is_none() && c.name == part)
                });
            }
            node.is_none()
        })
        .collect()
}

/// Put the folders of the remotes without branches among those from `from` on, by name, as GE
/// does.
fn push_empty_remotes<'a>(section: &str, names: &[&'a str], from: usize, out: &mut Vec<Row<'a>>) {
    for &name in names {
        let at = out[from..]
            .iter()
            .position(|row| row.depth == 1 && (row.kind != Kind::Folder || row.name > name))
            .map_or(out.len(), |i| from + i);
        out.insert(
            at,
            Row {
                key: format!("{section}/{name}"),
                depth: 1,
                kind: Kind::Folder,
                name,
                icon: Icon::Remote,
                expanded: false,
                has_children: false,
                leaf: None,
                stash: None,
                project: None,
            },
        );
    }
}

/// GE's "Inactive" folder. Unlike GE, a disabled remote keeps its tracking branches, which stay
/// under it here.
fn push_inactive<'a>(
    st: &TreeState,
    remotes: &'a RefNode,
    inactive: &[&'a str],
    out: &mut Vec<Row<'a>>,
) {
    if inactive.is_empty() {
        return;
    }
    let folder = |key: String, depth, name, icon, has_children| Row {
        expanded: !st.collapsed.contains(&key),
        key,
        depth,
        kind: Kind::Folder,
        name,
        icon,
        has_children,
        leaf: None,
        stash: None,
        project: None,
    };
    let row = folder(
        INACTIVE_KEY.to_owned(),
        1,
        "Inactive",
        Icon::EyeClosed,
        true,
    );
    let expanded = row.expanded;
    out.push(row);
    if !expanded {
        return;
    }
    for &name in inactive {
        let node = name.split('/').try_fold(remotes, |node, part| {
            node.children.iter().find(|c| c.name == part)
        });
        let key = format!("{}/{name}", Section::Remotes.key());
        let has_children = node.is_some_and(|n| !n.children.is_empty());
        let row = folder(key.clone(), 2, name, Icon::Remote, has_children);
        let expanded = row.expanded;
        out.push(row);
        if let Some(node) = node
            && expanded
        {
            push_children(st, node, &key, 3, Section::Remotes, &[], out);
        }
    }
}

/// The remote whose node has the row key `key`.
fn remote_of<'a>(view: &'a RepoView, key: &str) -> Option<&'a RemoteNode> {
    let name = key.strip_prefix("r/")?;
    let remotes = &view.upstreams.as_ref()?.remote_nodes;
    remotes.iter().find(|r| r.name == name)
}

/// The row key of a stash: it follows the entry when the list moves.
fn stash_key(stash: &Stash) -> String {
    format!("{STASHES_KEY}/{}", stash.id.to_hex())
}

fn push_stashes<'a>(st: &TreeState, view: &'a RepoView, out: &mut Vec<Row<'a>>) {
    let expanded = !st.collapsed.contains(STASHES_KEY);
    out.push(Row {
        key: STASHES_KEY.to_owned(),
        depth: 0,
        kind: Kind::Section,
        name: "Stashes",
        icon: Icon::Stash,
        expanded,
        has_children: !view.stashes.is_empty(),
        leaf: None,
        stash: None,
        project: None,
    });
    if !expanded {
        return;
    }
    out.extend(view.stashes.iter().map(|stash| Row {
        key: stash_key(stash),
        depth: 1,
        kind: Kind::Leaf,
        name: &stash.subject,
        icon: Icon::Stash,
        expanded: false,
        has_children: false,
        leaf: None,
        stash: Some(stash),
        project: None,
    }));
}

/// Every folder and section key (for "Collapse all").
fn all_folder_keys(view: &RepoView) -> Vec<String> {
    fn walk(node: &RefNode, prefix: &str, out: &mut Vec<String>) {
        for child in &node.children {
            if child.leaf.is_none() {
                let key = format!("{prefix}/{}", child.name);
                out.push(key.clone());
                walk(child, &key, out);
            }
        }
    }
    let mut out = Vec::new();
    for section in Section::ALL {
        out.push(section.key().to_owned());
        walk(section.node(view), section.key(), &mut out);
    }
    fn projects(node: &PanelNode, prefix: &str, out: &mut Vec<String>) {
        if !node.children.is_empty() {
            let key = format!("{prefix}/{}", node.key);
            out.push(key.clone());
            for child in &node.children {
                projects(child, &key, out);
            }
        }
    }
    if let Some(top) = top_project(view) {
        projects(top, SUBMODULES_KEY, &mut out);
    }
    out.push(SUBMODULES_KEY.to_owned());
    out.push(INACTIVE_KEY.to_owned());
    out.push(STASHES_KEY.to_owned());
    out
}

/// Row key of the leaf pointing at `id`, preferring the checked-out branch, then the first in
/// tree order. Only sections that are switched on count.
fn key_of_tip(st: &TreeState, view: &RepoView, id: ObjectId) -> Option<String> {
    fn walk(node: &RefNode, prefix: &str, id: ObjectId, checked_out: bool) -> Option<String> {
        for child in &node.children {
            let key = format!("{prefix}/{}", child.name);
            match &child.leaf {
                Some(r) => {
                    if r.target == id && (!checked_out || r.is_checked_out) {
                        return Some(key);
                    }
                }
                None => {
                    if let Some(k) = walk(child, &key, id, checked_out) {
                        return Some(k);
                    }
                }
            }
        }
        None
    }
    for checked_out in [true, false] {
        for section in Section::ALL {
            if st.hidden[section.toggle()] {
                continue;
            }
            if let Some(k) = walk(section.node(view), section.key(), id, checked_out) {
                return Some(k);
            }
        }
    }
    None
}

/// Remove the collapsed flag of every ancestor of `key` ("b/feature/x" -> "b", "b/feature").
fn expand_ancestors(st: &mut TreeState, key: &str) {
    for (i, _) in key.match_indices('/') {
        st.collapsed.remove(&key[..i]);
    }
}

/// The commit of the leaf with row key `key`, if the key names a leaf.
fn leaf_target(view: &RepoView, key: &str) -> Option<ObjectId> {
    let mut parts = key.split('/');
    let first = parts.next()?;
    let section = Section::ALL.into_iter().find(|s| s.key() == first)?;
    let mut node = section.node(view);
    for part in parts {
        node = node.children.iter().find(|c| c.name == part)?;
    }
    node.leaf.as_ref().map(|r| r.target)
}

/// Breadth-first search for `needle` (case-insensitive) in the text GE searches: the header text
/// of folders and sections, the full path (`short_name`) of leaves.
fn search_matches(st: &TreeState, view: &RepoView, needle: &str) -> Vec<String> {
    let needle = needle.to_lowercase();
    let mut queue: VecDeque<(String, &RefNode)> = VecDeque::new();
    let mut out = Vec::new();
    for section in Section::ALL {
        if st.hidden[section.toggle()] {
            continue;
        }
        if section.title().to_lowercase().contains(&needle) {
            out.push(section.key().to_owned());
        }
        queue.push_back((section.key().to_owned(), section.node(view)));
    }
    while let Some((prefix, node)) = queue.pop_front() {
        for child in &node.children {
            let key = format!("{prefix}/{}", child.name);
            let text = child
                .leaf
                .as_ref()
                .map_or(child.name.as_str(), |r| r.short_name());
            if text.to_lowercase().contains(&needle) {
                out.push(key.clone());
            }
            queue.push_back((key, child));
        }
    }
    if !st.hidden[SUBMODULES_TOGGLE] {
        if "submodules".contains(&needle) {
            out.push(SUBMODULES_KEY.to_owned());
        }
        let top = top_project(view).map(|top| (SUBMODULES_KEY.to_owned(), top));
        let mut projects: VecDeque<(String, &PanelNode)> = top.into_iter().collect();
        while let Some((prefix, node)) = projects.pop_front() {
            let key = format!("{prefix}/{}", node.key);
            if node.label.to_lowercase().contains(&needle) {
                out.push(key.clone());
            }
            projects.extend(node.children.iter().map(|child| (key.clone(), child)));
        }
    }
    if !st.hidden[STASHES_TOGGLE] {
        if "stashes".contains(&needle) {
            out.push(STASHES_KEY.to_owned());
        }
        let found = view
            .stashes
            .iter()
            .filter(|s| stash_label(s).to_lowercase().contains(&needle));
        out.extend(found.map(stash_key));
    }
    out
}

/// GE's `CollapseAll.png` (two stacked frames, the front one with a minus). `gitext-ui` has no
/// such icon, so it is painted.
fn paint_collapse_all(ui: &Ui, rect: Rect) {
    let c = rect.center();
    let stroke = Stroke::new(1.0, palette().collapse_all_fg);
    let back = Rect::from_min_size(pos2(c.x - 3.5, c.y - 5.5).round(), vec2(8.0, 8.0));
    let front = Rect::from_min_size(pos2(c.x - 5.5, c.y - 3.5).round(), vec2(8.0, 8.0));
    let painter = ui.painter();
    // The part of the back frame that the front one does not cover.
    let top_left = back.left_top() + vec2(0.5, 0.5);
    let top_right = back.right_top() + vec2(-0.5, 0.5);
    let bottom_right = back.right_bottom() + vec2(-0.5, -0.5);
    painter.line_segment([top_left, top_right], stroke);
    painter.line_segment([top_right, bottom_right], stroke);
    painter.rect_filled(front, 0.0, palette().control_bg);
    painter.rect_stroke(front, 0.0, stroke, StrokeKind::Inside);
    let y = front.center().y.floor() + 0.5;
    painter.line_segment(
        [pos2(front.left() + 2.0, y), pos2(front.right() - 2.0, y)],
        stroke,
    );
}

/// One 23x22 strip button at slot `index`. Not focusable: clicking it must not take the keyboard
/// focus from the tree (WinForms `ToolStrip` buttons don't).
fn strip_button(
    ui: &mut Ui,
    strip: Rect,
    index: usize,
    tooltip: &str,
    checked: bool,
    paint_icon: impl FnOnce(&Ui, Rect),
) -> egui::Response {
    let p = palette();
    let rect = Rect::from_min_size(
        pos2(
            strip.left() + index as f32 * STRIP_BUTTON.x,
            strip.top() + 1.0,
        ),
        STRIP_BUTTON,
    );
    let id = ui.scope_id().with(("repo_tree_strip", index));
    let resp = ui.interact(rect, id, Sense::CLICK).on_hover_text(tooltip);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tooltip));
    let (bg, border) = if resp.is_pointer_button_down_on() {
        (Some(p.toolbar_pressed_bg), Some(p.toolbar_hover_border))
    } else if checked {
        (Some(p.toolbar_checked_bg), Some(p.toolbar_hover_border))
    } else if resp.hovered() {
        (Some(p.toolbar_hover_bg), Some(p.toolbar_hover_border))
    } else {
        (None, None)
    };
    if let Some(bg) = bg {
        ui.painter().rect_filled(rect, 0.0, bg);
    }
    if let Some(border) = border {
        ui.painter()
            .rect_stroke(rect, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
    }
    let icon_rect = Rect::from_min_size(
        pos2(
            (rect.center().x - ICON_SIZE / 2.0).round(),
            (rect.center().y - ICON_SIZE / 2.0).round(),
        ),
        vec2(ICON_SIZE, ICON_SIZE),
    );
    paint_icon(ui, icon_rect);
    resp
}

/// Row 0: collapse all and the section toggles (`leftPanelToolStrip`, `#F0F0F0`).
fn tool_strip(ui: &mut Ui, st: &mut TreeState, view: &RepoView, tree_id: Id) {
    let (strip, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), STRIP_HEIGHT), Sense::hover());
    ui.painter().rect_filled(strip, 0.0, palette().control_bg);
    let tree_had_focus = ui.memory(|m| m.has_focus(tree_id));

    let collapse = strip_button(ui, strip, 0, "Collapse all", false, paint_collapse_all);
    let mut clicked = collapse.clicked();
    if clicked {
        st.collapsed.extend(all_folder_keys(view));
    }
    for (i, (label, icon, active)) in TOGGLES.iter().enumerate() {
        let tooltip = if *active {
            (*label).to_owned()
        } else {
            format!("{label} (not available yet)")
        };
        let resp = strip_button(ui, strip, i + 1, &tooltip, !st.hidden[i], |ui, r| {
            icons::image(ui.ctx(), *icon).paint_at(ui, r);
        });
        if resp.clicked() {
            clicked = true;
            if *active {
                st.hidden[i] = !st.hidden[i];
            }
        }
    }
    if clicked && tree_had_focus {
        st.focus_tree = true;
    }
}

/// GE's `DoSearch`: compute the matches if there are none, then select the next one. Returns the
/// commit to go to when the match is a leaf.
fn do_search(st: &mut TreeState, view: &RepoView) -> Option<ObjectId> {
    if st.search_changed {
        st.search_changed = false;
        st.matches.clear();
        st.marked.clear();
    }
    if st.search.trim().is_empty() {
        return None;
    }
    if st.matches.is_empty() {
        st.matches = search_matches(st, view, &st.search);
        st.marked = st.matches.iter().cloned().collect();
    }
    if st.matches.is_empty() {
        return None;
    }
    let next = st.matches.remove(0);
    st.matches.push(next.clone());
    expand_ancestors(st, &next);
    let target = leaf_target(view, &next);
    st.selected = Some(next.clone());
    st.selected_target = target;
    st.scroll_to = Some(next);
    st.focus_tree = true;
    target
}

/// Row 1: the search box and its button.
fn search_row(ui: &mut Ui, st: &mut TreeState, view: &RepoView, go: &mut Option<ObjectId>) {
    let p = palette();
    let (row, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), SEARCH_ROW_HEIGHT),
        Sense::hover(),
    );
    ui.painter().rect_filled(row, 0.0, p.control_bg);
    let box_rect = Rect::from_min_size(
        pos2(row.left(), row.top() + 1.0),
        vec2(row.width() - SEARCH_BUTTON_SIZE, SEARCH_BOX_HEIGHT),
    );
    let button_rect = Rect::from_min_size(
        pos2(row.right() - SEARCH_BUTTON_SIZE, row.top()),
        vec2(SEARCH_BUTTON_SIZE, SEARCH_BUTTON_SIZE),
    );

    let edit_id = ui.scope_id().with("repo_tree_search");
    ui.painter().rect_filled(box_rect, 0.0, p.window_bg);
    // `Padding="3,1"`, text centred; the padding must be the frame's inner margin because egui
    // ignores `.margin(..)` once `.frame(..)` is set.
    let edit = widgets::text_box_frameless(&mut st.search)
        .id(edit_id)
        .min_size(box_rect.size());
    // A child ui: `Ui::put` would move the cursor back up to the bottom of the box.
    let mut box_ui = ui.new_child(UiBuilder::new().max_rect(box_rect));
    let resp = box_ui
        .add(edit)
        .accessible_name("Search branches, remotes and tags");
    if resp.changed() {
        st.search_changed = true;
    }
    let border = if resp.has_focus() {
        palette().search_border_focus
    } else if resp.hovered() {
        palette().search_border_hover
    } else {
        palette().search_border
    };
    ui.painter()
        .rect_stroke(box_rect, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let entered = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));

    let button = ui
        .interact(button_rect, edit_id.with("button"), Sense::CLICK)
        .on_hover_text("Search");
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Search"));
    if button.hovered() || button.is_pointer_button_down_on() {
        let bg = if button.is_pointer_button_down_on() {
            p.toolbar_pressed_bg
        } else {
            p.toolbar_hover_bg
        };
        ui.painter().rect_filled(button_rect, 0.0, bg);
        ui.painter().rect_stroke(
            button_rect,
            0.0,
            Stroke::new(1.0, p.toolbar_hover_border),
            StrokeKind::Inside,
        );
    }
    // `Images.Preview` (nearest: the magnifier).
    let icon_rect = Rect::from_center_size(button_rect.center(), vec2(ICON_SIZE, ICON_SIZE));
    icons::image(ui.ctx(), Icon::Search).paint_at(ui, icon_rect);

    if entered || button.clicked() {
        *go = do_search(st, view).or(*go);
    }
}

/// Paint a thin Fluent-style chevron centred at `c`: `>` when collapsed, `v` when expanded.
pub(crate) fn paint_chevron(ui: &Ui, c: Pos2, expanded: bool) {
    let c = pos2(c.x.floor() + 0.5, c.y.floor() + 0.5);
    let points = if expanded {
        vec![
            pos2(c.x - 3.5, c.y - 1.5),
            pos2(c.x, c.y + 2.0),
            pos2(c.x + 3.5, c.y - 1.5),
        ]
    } else {
        vec![
            pos2(c.x - 1.5, c.y - 3.5),
            pos2(c.x + 2.0, c.y),
            pos2(c.x - 1.5, c.y + 3.5),
        ]
    };
    ui.painter().add(Shape::line(
        points,
        Stroke::new(1.0, palette().tree_chevron),
    ));
}

/// Keyboard navigation of the focused tree.
enum Nav {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
}

fn read_nav(ui: &Ui) -> Option<Nav> {
    ui.input_mut(|i| {
        [
            (Key::ArrowUp, Nav::Up),
            (Key::ArrowDown, Nav::Down),
            (Key::ArrowLeft, Nav::Left),
            (Key::ArrowRight, Nav::Right),
            (Key::Home, Nav::Home),
            (Key::End, Nav::End),
        ]
        .into_iter()
        .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
        .map(|(_, nav)| nav)
    })
}

/// Select row `idx`; a leaf also goes to its commit.
fn select_row(st: &mut TreeState, rows: &[Row], idx: usize, go: &mut Option<ObjectId>) {
    let row = &rows[idx];
    st.selected = Some(row.key.clone());
    st.selected_target = row.leaf.map(|r| r.target);
    st.scroll_to = Some(row.key.clone());
    if let Some(r) = row.leaf {
        *go = Some(r.target);
    }
}

fn navigate(st: &mut TreeState, rows: &[Row], nav: Nav, go: &mut Option<ObjectId>) {
    if rows.is_empty() {
        return;
    }
    let cur = st
        .selected
        .as_ref()
        .and_then(|k| rows.iter().position(|r| &r.key == k));
    let last = rows.len() - 1;
    let target = match (nav, cur) {
        (Nav::Home, _) => Some(0),
        (Nav::End, _) => Some(last),
        (Nav::Down, None) => Some(0),
        (Nav::Up, None) => Some(last),
        (Nav::Down, Some(i)) => Some((i + 1).min(last)),
        (Nav::Up, Some(i)) => Some(i.saturating_sub(1)),
        (_, None) => Some(0),
        (Nav::Left, Some(i)) => {
            let row = &rows[i];
            if row.kind != Kind::Leaf && row.expanded && row.has_children {
                st.collapsed.insert(row.key.clone());
                None
            } else if row.depth > 0 {
                rows[..i].iter().rposition(|r| r.depth + 1 == row.depth)
            } else {
                None
            }
        }
        (Nav::Right, Some(i)) => {
            let row = &rows[i];
            if row.kind == Kind::Leaf || !row.has_children {
                None
            } else if !row.expanded {
                st.collapsed.remove(&row.key);
                None
            } else {
                Some(i + 1)
            }
        }
    };
    if let Some(t) = target {
        select_row(st, rows, t, go);
    }
}

/// X offset (from the row's left edge) where the icon and label content of a row starts: the
/// indent, then the 12 px chevron slot with its `4,0` margin.
pub(crate) fn row_content_x(depth: usize) -> f32 {
    depth as f32 * INDENT + CHEVRON_MARGIN + CHEVRON_WIDTH + CHEVRON_MARGIN
}

/// Painted in bold: the branch checked out, and the project shown.
fn is_current(row: &Row) -> bool {
    row.leaf.is_some_and(|r| r.is_checked_out) || row.project.is_some_and(|p| p.current)
}

fn label_font(bold: bool) -> FontId {
    FontId::new(
        metrics::UI_FONT_SIZE,
        if bold {
            fonts::bold_family()
        } else {
            FontFamily::Proportional
        },
    )
}

/// Content width of the tree: measures only the row that is probably the widest, so a frame does
/// not lay out every row.
fn content_width(ui: &Ui, view: &RepoView, rows: &[Row]) -> f32 {
    let text = |r: &Row| r.stash.map_or_else(|| r.name.to_owned(), stash_label);
    let guess = |r: &Row| r.depth as f32 * INDENT + text(r).chars().count() as f32 * 7.0;
    let Some(widest) = rows.iter().max_by(|a, b| guess(a).total_cmp(&guess(b))) else {
        return 0.0;
    };
    let bold = is_current(widest);
    let galley = ui
        .painter()
        .layout_no_wrap(text(widest), label_font(bold), palette().text);
    // Room for the counts, which any row may have.
    let counts = if view
        .upstreams
        .as_ref()
        .is_some_and(|u| !u.branches.is_empty())
    {
        60.0
    } else {
        0.0
    };
    row_content_x(widest.depth)
        + SELECTION_INSET
        + ICON_SIZE
        + ICON_TEXT_GAP
        + galley.size().x.ceil()
        + counts
        + SELECTION_INSET
        + 4.0
}

/// F2 renames and Delete deletes the selected local branch, Delete also a remote branch or a tag
/// (GE's `OnRename`, `OnDelete`).
fn node_hotkeys(ui: &Ui, st: &TreeState, rows: &[Row], actions: &mut Vec<Action>) {
    let Some(r) = st
        .selected
        .as_ref()
        .and_then(|k| rows.iter().find(|row| &row.key == k))
        .and_then(|row| row.leaf)
        .filter(|r| {
            matches!(
                r.kind,
                RefKind::LocalBranch | RefKind::RemoteBranch | RefKind::Tag
            )
        })
    else {
        return;
    };
    ui.input_mut(|i| {
        if r.kind == RefKind::Tag {
            if i.consume_key(Modifiers::NONE, Key::Delete) {
                actions.push(Action::Tag(TagCommand::Delete {
                    names: vec![r.short_name().to_owned()],
                }));
            }
            return;
        }
        if r.kind == RefKind::RemoteBranch {
            if i.consume_key(Modifiers::NONE, Key::Delete) {
                actions.push(Action::Remote(RemoteCommand::DeleteBranch {
                    name: r.short_name().to_owned(),
                }));
            }
            return;
        }
        let name = r.short_name().to_owned();
        if i.consume_key(Modifiers::NONE, Key::F2) {
            actions.push(Action::Branch(BranchCommand::Rename { name }));
        } else if !r.is_checked_out && i.consume_key(Modifiers::NONE, Key::Delete) {
            actions.push(Action::Branch(BranchCommand::Delete { names: vec![name] }));
        }
    });
}

/// Row 2: the scrolling tree. Only the rows in the viewport are laid out and painted.
fn tree(
    ui: &mut Ui,
    st: &mut TreeState,
    view: &RepoView,
    tree_id: Id,
    go: &mut Option<ObjectId>,
    actions: &mut Vec<Action>,
) {
    let p = palette();
    // The tree is one keyboard focus target; clicks on rows move the focus here.
    let area = ui.available_rect_before_wrap();
    ui.interact(area, tree_id, Sense::focusable_noninteractive());
    if std::mem::take(&mut st.focus_tree) {
        ui.memory_mut(|m| m.request_focus(tree_id));
    }
    let mut focused = ui.memory(|m| m.has_focus(tree_id));

    // Sync from the grid. A commit that is no ref tip leaves the tree selection alone (like GE).
    if st.synced != view.selected {
        st.synced = view.selected;
        if let Some(id) = view.selected
            && st.selected_target != Some(id)
            && let Some(key) = key_of_tip(st, view, id)
        {
            expand_ancestors(st, &key);
            st.selected_target = Some(id);
            st.scroll_to = Some(key.clone());
            st.selected = Some(key);
        }
    }

    let mut rows = flatten(st, view);
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                tree_id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    tab: false,
                    escape: false,
                },
            );
        });
        if let Some(nav) = read_nav(ui) {
            navigate(st, &rows, nav, go);
            rows = flatten(st, view);
        }
        node_hotkeys(ui, st, &rows, actions);
    }
    let content_w = content_width(ui, view, &rows);

    let area = ScrollArea::both()
        .id_salt("left_panel_scroll")
        .auto_shrink([false, false]);
    widgets::scroll_area(ui, area, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // The visible part of the content, in screen coordinates.
        let visible = ui.clip_rect();
        let width = content_w.max(visible.width());
        let (content, _) =
            ui.allocate_exact_size(vec2(width, rows.len() as f32 * ROW_HEIGHT), Sense::hover());
        if let Some(key) = st.scroll_to.take()
            && let Some(i) = rows.iter().position(|r| r.key == key)
        {
            let y = content.top() + i as f32 * ROW_HEIGHT;
            ui.scroll_to_rect(
                Rect::from_min_size(pos2(content.left(), y), vec2(width, ROW_HEIGHT)),
                None,
            );
        }
        let first = ((visible.top() - content.top()) / ROW_HEIGHT)
            .floor()
            .max(0.0) as usize;
        let last = (((visible.bottom() - content.top()) / ROW_HEIGHT)
            .ceil()
            .max(0.0) as usize)
            .min(rows.len());
        for (i, row) in rows.iter().enumerate().take(last).skip(first) {
            let top = (content.top() + i as f32 * ROW_HEIGHT).round();
            let rect = Rect::from_min_size(pos2(content.left(), top), vec2(width, ROW_HEIGHT));
            let x0 = rect.left() + row_content_x(row.depth);
            let chevron_rect = Rect::from_min_size(
                pos2(
                    x0 - CHEVRON_MARGIN - CHEVRON_WIDTH - CHEVRON_MARGIN,
                    rect.top(),
                ),
                vec2(CHEVRON_MARGIN + CHEVRON_WIDTH + CHEVRON_MARGIN, ROW_HEIGHT),
            );

            let bold = is_current(row);
            // GE's `BaseBranchLeafNode.DisplayText`: `name (2↑ 1↓)`.
            let counts = row.leaf.and_then(|r| view.ahead_behind_of(r));
            let text = match (&counts, row.stash) {
                (Some(counts), _) => format!("{} ({counts})", row.name),
                (None, Some(stash)) => stash_label(stash),
                (None, None) => row.name.to_owned(),
            };
            let galley = ui.painter().layout_no_wrap(text, label_font(bold), p.text);
            let label_w = SELECTION_INSET
                + ICON_SIZE
                + ICON_TEXT_GAP
                + galley.size().x.ceil()
                + SELECTION_INSET;
            let label_rect = Rect::from_min_size(pos2(x0, rect.top()), vec2(label_w, ROW_HEIGHT));

            // Interaction: the row, and on top of it the chevron of nodes with children.
            let resp = ui.interact(rect, tree_id.with(("row", &row.key)), Sense::CLICK);
            let label = match (row.leaf, row.stash) {
                (Some(r), _) => r.full_name.clone(),
                (None, Some(stash)) => stash_label(stash),
                (None, None) => row.name.to_owned(),
            };
            let selected = st.selected.as_deref() == Some(row.key.as_str());
            resp.widget_info(|| {
                WidgetInfo::selected(Role::TreeItem, true, selected, label.clone())
            });
            let work_tree = row.project.and_then(|p| p.work_tree.as_ref());
            let resp = match (row.leaf, work_tree) {
                (Some(r), _) => resp.on_hover_text(&r.full_name),
                (None, Some(dir)) => resp.on_hover_text(dir.display().to_string()),
                (None, None) => resp,
            };
            // The counts have a node of their own; the row is still named after its ref.
            if let Some(counts) = &counts {
                let node = ui.interact(
                    label_rect,
                    tree_id.with(("counts", &row.key)),
                    Sense::empty(),
                );
                node.widget_info(|| {
                    WidgetInfo::labeled(Role::Label, true, format!("{label} ({counts})"))
                });
            }
            let expandable = row.kind != Kind::Leaf && row.has_children;
            let chevron_clicked = expandable
                && ui
                    .interact(
                        chevron_rect,
                        tree_id.with(("chevron", &row.key)),
                        Sense::CLICK,
                    )
                    .clicked();
            // GE's `RemoteRepoNode.OnDoubleClick` manages the remote instead of expanding it.
            let remote = remote_of(view, &row.key).filter(|_| row.kind == Kind::Folder);
            // A double click on a project opens it.
            let toggles = expandable && remote.is_none() && row.project.is_none();
            let toggled = chevron_clicked || (toggles && resp.double_clicked());
            if toggled {
                if row.expanded {
                    st.collapsed.insert(row.key.clone());
                } else {
                    st.collapsed.remove(&row.key);
                }
            } else if resp.clicked() || resp.secondary_clicked() {
                st.selected = Some(row.key.clone());
                st.selected_target = row.leaf.map(|r| r.target);
                if let Some(r) = row.leaf {
                    *go = Some(r.target);
                }
            }
            // Branches have a menu and are checked out by a double click (`OnDoubleClick`).
            if let Some(r) = row.leaf
                && matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
            {
                if resp.double_clicked() {
                    actions.push(Action::Branch(BranchCommand::Checkout {
                        branch: Some(r.short_name().to_owned()),
                        remote: r.kind == RefKind::RemoteBranch,
                    }));
                }
                context_menu(&resp, |ui| tree_menu(ui, r, actions));
            }
            if let Some(r) = row.leaf
                && r.kind == RefKind::Tag
            {
                // GE's `TagNode.OnDoubleClick`.
                if resp.double_clicked() {
                    actions.push(Action::Branch(BranchCommand::Create {
                        start: Some(r.target),
                    }));
                }
                context_menu(&resp, |ui| tag_menu::node_menu(ui, r, actions));
            }
            if let Some(stash) = row.stash {
                if resp.double_clicked() {
                    let open = StashStart::Stash(stash.id);
                    actions.push(Action::Stash(StashCommand::Window(open)));
                }
                context_menu(&resp, |ui| stash_menu::node_menu(ui, stash, actions));
            }
            if let Some(project) = row.project
                && let Some(work_tree) = &project.work_tree
            {
                // GE's `SubmoduleNode.OnDoubleClick`: the project shown opens a second window.
                if resp.double_clicked() && !chevron_clicked {
                    let work_tree = work_tree.clone();
                    actions.push(Action::Submodule(if project.current {
                        SubmoduleCommand::OpenNew(work_tree)
                    } else {
                        SubmoduleCommand::Open {
                            work_tree,
                            select: None,
                        }
                    }));
                }
                context_menu(&resp, |ui| submodule_menu(ui, project, actions));
            }
            if let Some(remote) = remote {
                if resp.double_clicked() && !chevron_clicked {
                    actions.push(Action::Remotes(RemotesCommand::Manage {
                        remote: Some(remote.name.clone()),
                        then: None,
                    }));
                }
                context_menu(&resp, |ui| remotes_menu::node_menu(ui, remote, actions));
            }
            if row.kind == Kind::Section && row.key == Section::Remotes.key() {
                context_menu(&resp, |ui| remotes_menu::root_menu(ui, actions));
            }
            if row.key == STASHES_KEY {
                context_menu(&resp, |ui| stash_menu::root_menu(ui, actions));
            }
            if chevron_clicked
                || resp.clicked()
                || resp.secondary_clicked()
                || resp.double_clicked()
            {
                ui.memory_mut(|m| m.request_focus(tree_id));
                focused = true;
                ui.ctx().request_repaint();
            }

            // Painting.
            if expandable {
                paint_chevron(ui, chevron_rect.center(), row.expanded);
            }
            let selected = st.selected.as_deref() == Some(row.key.as_str());
            let (fill, border) = if selected && focused {
                (Some(p.tree_selection_bg), Some(p.tree_selection_border))
            } else if st.marked.contains(&row.key) {
                (Some(p.tree_search_bg), None)
            } else if selected && !HIDE_INACTIVE_SELECTION {
                (
                    Some(p.tree_selection_inactive_bg),
                    Some(p.tree_selection_inactive_border),
                )
            } else {
                (None, None)
            };
            if let Some(fill) = fill {
                ui.painter().rect_filled(label_rect, 0.0, fill);
            }
            if let Some(border) = border {
                ui.painter().rect_stroke(
                    label_rect,
                    0.0,
                    Stroke::new(1.0, border),
                    StrokeKind::Inside,
                );
            }
            let icon_rect = Rect::from_min_size(
                pos2(
                    label_rect.left() + SELECTION_INSET,
                    (rect.center().y - ICON_SIZE / 2.0).round(),
                ),
                vec2(ICON_SIZE, ICON_SIZE),
            );
            icons::image(ui.ctx(), row.icon).paint_at(ui, icon_rect);
            let text_pos = pos2(
                icon_rect.right() + ICON_TEXT_GAP,
                (rect.center().y - galley.size().y / 2.0).round(),
            );
            ui.painter().galley(text_pos, galley, p.text);
        }
    });
}

/// Draw the left panel. Returns the commit of a branch or tag the user selected; branch actions
/// go to `actions`.
pub(crate) fn show(ui: &mut Ui, view: &RepoView, actions: &mut Vec<Action>) -> Option<ObjectId> {
    let state_id = ui.make_persistent_id("repo_objects_tree_state");
    let tree_id = ui.make_persistent_id("repo_objects_tree_focus");
    let mut st: TreeState = ui.data_mut(|d| d.get_temp(state_id)).unwrap_or_default();
    if st.repo != view.info.root() {
        st = TreeState {
            repo: view.info.root().to_owned(),
            // As GE shows them the first time.
            collapsed: HashSet::from([STASHES_KEY.to_owned()]),
            ..TreeState::default()
        };
    }
    let mut go = None;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    tool_strip(ui, &mut st, view, tree_id);
    search_row(ui, &mut st, view, &mut go);
    tree(ui, &mut st, view, tree_id, &mut go, actions);
    ui.data_mut(|d| d.insert_temp(state_id, st));
    go
}
