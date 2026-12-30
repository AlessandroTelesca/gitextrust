//! The revision grid: a virtualised, custom-painted list with the graph, message (ref labels and
//! subject), author, date and commit id columns.
//!
//! Column set, order and default widths follow `RevisionGridControl.axaml.cs:368-376` and the
//! column providers (`Columns/*ColumnProvider.cs`): graph, message (star width), author 130,
//! date 130 (relative, author date), commit id 60. What is shown of it is GE's View menu
//! ([`GridPrefs`]). The avatar and notes columns are not shown (avatars need network access;
//! notes are off by default). Typing in the grid searches it (GE's `QuickSearchProvider`).

use gitext_i18n::{tr, trf};
use std::borrow::{Borrow, Cow};
use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CursorIcon, EventFilter, FontFamily, FontId, Key, Modifiers, Painter, Rect,
    Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2,
};
use gitext_git::{GitRef, ObjectId, RefKind as GitRefKind, Revision};
use gitext_graph::{PaintOptions, PaintRow, RevisionGraphDrawStyle};
use gitext_ui::theme::{Palette, RefKind, metrics, palette};
use gitext_ui::widgets;

use crate::Action;
use crate::artificial::{self, Artificial, is_artificial};
use crate::branch_menu::{Picked, revision_menu};
use crate::branch_ops::BranchCommand;
use crate::build_server::BuildColumn;
use crate::build_server::model::{BuildInfo, Builds};
use crate::build_server::report::status_color;
use crate::commit_info::full_message;
use crate::config::GridPrefs;
use crate::fmt;
use crate::graph_paint::{COLUMN_LEFT_MARGIN, cell_metrics, graph_column_width, paint_graph_row};
use crate::remote_ops::RemoteCommand;
use crate::repo::RepoView;
use crate::ui_chrome::{context_menu, menu_item, menu_separator};
use crate::web::open_page;

/// Default width of the author column (`AuthorNameColumnProvider`).
pub const AUTHOR_WIDTH: f32 = 130.0;
/// Default width of the date column (`DateColumnProvider`, relative dates).
pub const DATE_WIDTH: f32 = 130.0;
/// Default width of the commit id column (`CommitIdColumnProvider`).
pub const ID_WIDTH: f32 = 60.0;
/// Smallest width of a resizable column (`minimumWidth: 25`).
pub const MIN_COLUMN_WIDTH: f32 = 25.0;
/// Smallest width of the message column: a ref label and the start of the subject.
const MIN_MESSAGE_WIDTH: f32 = 180.0;
/// The build status column (GE's `BuildStatusColumnProvider`): with a text, and its symbol only.
const BUILD_WIDTH: f32 = 150.0;
const BUILD_ICON_WIDTH: f32 = 16.0 + COLUMN_LEFT_MARGIN;
/// What the author and date columns shrink to first: a name and a relative date still read.
const READABLE_WIDTHS: [f32; 2] = [70.0, 95.0];
/// Seconds the quick search waits for the next key (`RevisionGridQuickSearchTimeout`).
const SEARCH_TIMEOUT: f64 = 4.0;

/// UI state of the grid that is not part of the repository.
#[derive(Clone, Debug)]
pub struct GridState {
    /// Author column width.
    pub author_w: f32,
    /// Date column width.
    pub date_w: f32,
    /// Commit id column width.
    pub id_w: f32,
    /// Build status column width, when it shows a text.
    pub build_w: f32,
    /// The builds of the commits, from the build server.
    pub(crate) builds: Builds,
    /// What the build status column shows; `None` without build server integration.
    pub(crate) build_column: Option<BuildColumn>,
    scroll_offset: f32,
    viewport_h: f32,
    /// Row to bring into view on the next frame.
    reveal: Option<usize>,
    /// Whether the selected row was in view when its place was last known.
    selected_in_view: bool,
    /// The list got lower: the selected row is to be kept in view.
    keep_selected: bool,
    /// Ask for keyboard focus on the next frame.
    pub want_focus: bool,
    /// The columns of the last painted row, for the dividers.
    shown: Option<Columns>,
    /// The column divider being dragged (`author`, `date`, `id` or `build`), if a press began in
    /// its band.
    divider_drag: Option<&'static str>,
    /// Whether the grid had keyboard focus in the last frame.
    pub focused: bool,
    /// What the View menu chose.
    pub view: GridPrefs,
    /// What is being typed to search the list.
    search: QuickSearch,
    /// The revisions picked with Ctrl and Shift, the selected one among them.
    multi: Vec<ObjectId>,
    /// Where a range picked with Shift starts.
    anchor: Option<ObjectId>,
    /// The commit in the first row in view and how far that row is scrolled out.
    top: Option<(ObjectId, f32)>,
}

impl Default for GridState {
    fn default() -> Self {
        Self {
            author_w: AUTHOR_WIDTH,
            date_w: DATE_WIDTH,
            id_w: ID_WIDTH,
            build_w: BUILD_WIDTH,
            builds: Builds::default(),
            build_column: None,
            scroll_offset: 0.0,
            viewport_h: 0.0,
            reveal: None,
            selected_in_view: false,
            keep_selected: false,
            want_focus: true,
            shown: None,
            divider_drag: None,
            focused: false,
            view: GridPrefs::default(),
            search: QuickSearch::default(),
            multi: Vec::new(),
            anchor: None,
            top: None,
        }
    }
}

impl GridState {
    /// Scroll so that `row` is visible on the next frame.
    pub fn reveal_row(&mut self, row: usize) {
        self.reveal = Some(row);
    }

    /// Only the selected revision is selected from now on: something else than a click on a
    /// row chose it.
    pub(crate) fn clear_picked(&mut self) {
        self.multi.clear();
        self.anchor = None;
    }

    /// The revisions selected: those picked together with `selected`, else it alone.
    pub(crate) fn selection(&self, selected: Option<ObjectId>) -> Vec<ObjectId> {
        match selected {
            Some(id) if self.is_picked(selected, id) && self.multi.contains(&id) => {
                self.multi.clone()
            }
            Some(id) => vec![id],
            None => Vec::new(),
        }
    }

    /// Whether `id` is selected, alone or with others.
    fn is_picked(&self, selected: Option<ObjectId>, id: ObjectId) -> bool {
        selected.is_some_and(|s| s == id || (self.multi.contains(&s) && self.multi.contains(&id)))
    }

    /// A click on `row` with the commit `id`: what is selected with it from now on. Returns the
    /// commit and row to make the selected one.
    fn click(
        &mut self,
        view: &mut RepoView,
        id: ObjectId,
        row: usize,
        secondary: bool,
        modifiers: Modifiers,
    ) -> (ObjectId, Option<usize>) {
        let here = (id, Some(row));
        if secondary {
            // The menu of one of several is for all of them.
            if !self.is_picked(view.selected, id) {
                self.multi.clear();
                self.anchor = Some(id);
            }
            return here;
        }
        if modifiers.command {
            if self.multi.is_empty() || !view.selected.is_some_and(|s| self.multi.contains(&s)) {
                self.multi = view.selected.into_iter().collect();
            }
            self.anchor = Some(id);
            let Some(at) = self.multi.iter().position(|&m| m == id) else {
                self.multi.push(id);
                return here;
            };
            self.multi.remove(at);
            return match self.multi.last() {
                Some(&last) => (last, None),
                None => here,
            };
        }
        let anchor = self.anchor.or(view.selected);
        if modifiers.shift
            && let Some(from) = anchor.and_then(|a| view.graph.try_get_row_index(&a))
        {
            self.anchor = anchor;
            self.multi = (from.min(row)..=from.max(row))
                .filter_map(|r| view.graph.id_for_row(r).copied())
                .collect();
            return here;
        }
        self.multi.clear();
        self.anchor = Some(id);
        here
    }
}

/// What was typed to search the list.
#[derive(Clone, Debug, Default)]
pub(crate) struct QuickSearch {
    /// Shown over the grid while it is not empty.
    text: String,
    /// What "Quick search next" and "previous" look for.
    last: String,
    /// When `text` is dropped again, in the time of egui's input.
    until: f64,
    /// Nothing matched.
    missed: bool,
}

/// Whether the quick search for `needle` (lower case) finds `rev`: GE's `GitRevisionTester`.
fn matches(rev: &Revision, needle: &str) -> bool {
    let holds = |text: &str| text.to_lowercase().contains(needle);
    !needle.trim().is_empty()
        && (rev.refs.iter().any(|r| holds(r.short_name()))
            || (needle.len() > 2 && rev.id.to_hex().starts_with(needle))
            || holds(&rev.author)
            || holds(rev.body.as_deref().unwrap_or(&rev.subject)))
}

impl GridState {
    /// The first row from `from` that the search finds, downwards or upwards and around the
    /// end; selected and brought into view.
    fn find_from(
        &mut self,
        view: &mut RepoView,
        needle: &str,
        from: usize,
        down: bool,
        wake: impl Fn() + Send + 'static,
    ) -> bool {
        let total = view.graph.count();
        let needle = needle.to_lowercase();
        for step in 0..total {
            let row = if down {
                (from + step) % total
            } else {
                (from + total - step % total) % total
            };
            let found = view.revision_at_row(row).map(|i| &view.revisions[i]);
            if let Some(rev) = found
                && !is_artificial(rev.id)
                && matches(rev, &needle)
            {
                let id = rev.id;
                view.select(id, Some(row), wake);
                self.clear_picked();
                self.anchor = Some(id);
                self.reveal = Some(row);
                return true;
            }
        }
        false
    }

    /// Search the next or previous commit that what was typed last finds.
    pub(crate) fn search_again(
        &mut self,
        view: &mut RepoView,
        down: bool,
        now: f64,
        wake: impl Fn() + Send + 'static,
    ) {
        let last = self.search.last.clone();
        let total = view.graph.count();
        if last.is_empty() || total == 0 {
            return;
        }
        let from = match view.selected_row() {
            Some(row) if down => (row + 1) % total,
            Some(row) => (row + total - 1) % total,
            None => 0,
        };
        self.search.missed = !self.find_from(view, &last, from, down, wake);
        self.search.text = last;
        self.search.until = now + SEARCH_TIMEOUT;
    }

    /// Take what was typed into the focused grid and select what it finds.
    fn type_search(
        &mut self,
        ui: &mut Ui,
        view: &mut RepoView,
        wake: impl Fn() + Send + 'static,
    ) -> bool {
        let now = ui.input(|i| i.time);
        if !self.search.text.is_empty() && now >= self.search.until {
            self.search.text.clear();
        }
        let searching = !self.search.text.is_empty();
        let changed = ui.input_mut(|i| {
            let mut changed = false;
            for event in &i.events {
                if let egui::Event::Text(typed) = event
                    && !typed.chars().any(char::is_control)
                    && !(self.search.text.is_empty() && typed.trim().is_empty())
                {
                    self.search.text.push_str(typed);
                    changed = true;
                }
            }
            if searching && i.consume_key(Modifiers::NONE, Key::Backspace) {
                self.search.text.pop();
                changed = true;
            }
            if searching && i.consume_key(Modifiers::NONE, Key::Escape) {
                self.search.text.clear();
            }
            changed
        });
        if !changed || self.search.text.is_empty() {
            return false;
        }
        self.search.last = self.search.text.clone();
        self.search.until = now + SEARCH_TIMEOUT;
        let from = view.selected_row().unwrap_or(0);
        let text = self.search.text.clone();
        let found = self.find_from(view, &text, from, true, wake);
        self.search.missed = !found;
        found
    }

    /// "Searching for: x" in the top left corner of `area`.
    fn paint_search(&self, ui: &Ui, area: Rect) {
        if self.search.text.is_empty() {
            return;
        }
        let p = palette();
        let color = if self.search.missed {
            p.tooltip_error
        } else {
            p.tooltip_text
        };
        let text = format!("{}{}", tr("Searching for: "), self.search.text);
        let font = FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional);
        let painter = ui.painter_at(area);
        let galley = painter.layout_no_wrap(text.clone(), font, color);
        let rect = Rect::from_min_size(area.min + vec2(8.0, 8.0), galley.size() + vec2(12.0, 6.0));
        painter.rect(
            rect,
            0.0,
            p.tooltip_bg,
            egui::Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        painter.galley(rect.min + vec2(6.0, 3.0), galley, color);
        let id = ui.scope_id().with("quick_search");
        ui.interact(rect, id, Sense::hover())
            .widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
        // It goes away by itself.
        let left = self.search.until - ui.input(|i| i.time);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.0)));
    }
}

/// The text colour of a row. A selected row of the focused grid reads on the highlight; `grayed`
/// is for a row that is not an ancestor of HEAD, with the setting that grays its text.
fn row_text_color(p: &Palette, highlighted: bool, grayed: bool) -> Color32 {
    if highlighted {
        p.grid_row_selected_text
    } else if grayed {
        p.grid_text_non_relative
    } else {
        p.text
    }
}

/// What the build status column shows of `build`.
fn build_text(column: BuildColumn, build: &BuildInfo) -> String {
    match column {
        BuildColumn { icon: true, text } if text && !build.description.is_empty() => {
            format!("{} {}", build.status.symbol(), build.description)
        }
        BuildColumn { icon: true, .. } => build.status.symbol().to_owned(),
        BuildColumn { .. } => build.description.clone(),
    }
}

/// The entries of a commit's menu that its build adds.
fn build_entries(ui: &mut Ui, build: Option<&BuildInfo>) {
    let Some(build) = build else { return };
    let entries = [
        (tr("Open build report"), &build.url),
        (tr("Open pull request page"), &build.pull_request_url),
    ];
    if entries.iter().all(|(_, url)| url.is_none()) {
        return;
    }
    menu_separator(ui);
    for (text, url) in entries {
        if let Some(url) = url
            && menu_item(ui, None, text, None, true).clicked()
        {
            open_page(ui.ctx(), url);
            ui.close();
        }
    }
}

/// Map a git ref to the label kind of the UI crate.
pub fn label_kind(r: &GitRef) -> RefKind {
    match r.kind {
        GitRefKind::LocalBranch if r.is_checked_out => RefKind::Head,
        GitRefKind::LocalBranch => RefKind::LocalBranch,
        GitRefKind::RemoteBranch => RefKind::RemoteBranch,
        GitRefKind::Tag => RefKind::Tag,
        GitRefKind::Stash => RefKind::Stash,
        GitRefKind::Other => RefKind::Other,
    }
}

/// What the message column draws for the refs of a commit, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RefGroup<'a> {
    /// One label (tags get the `<` point).
    Single(&'a GitRef),
    /// A local branch and the remote branch of the same name at the same commit, drawn as one
    /// nestled label (`MessageColumnProvider.DrawBranchWithNestledRemote`).
    Nestled {
        /// The local branch (`▶` and bold when checked out).
        local: &'a GitRef,
        /// `<remote>/<same name>`, shown as just the remote name.
        remote: &'a GitRef,
    },
}

/// Group the refs of one commit for drawing: `refs/remotes/<remote>/<name>` joins the local branch
/// `<name>` (GE joins the configured upstream; the same name is the common case and is what we
/// know without reading the config), and remote `HEAD`s are dropped. Order follows `refs`, a pair
/// sits where its local branch is.
pub fn group_refs<R: Borrow<GitRef>>(refs: &[R]) -> Vec<RefGroup<'_>> {
    let tracked_by = |local: &GitRef| {
        refs.iter().position(|r| {
            let r: &GitRef = r.borrow();
            !r.is_remote_head()
                && r.kind == GitRefKind::RemoteBranch
                && r.remote()
                    .and_then(|remote| r.short_name().strip_prefix(remote))
                    .and_then(|rest| rest.strip_prefix('/'))
                    == Some(local.short_name())
        })
    };
    let mut paired = vec![false; refs.len()];
    let mut remote_of = vec![None; refs.len()];
    for (i, r) in refs.iter().enumerate() {
        let r: &GitRef = r.borrow();
        if r.kind == GitRefKind::LocalBranch
            && let Some(j) = tracked_by(r)
            && !paired[j]
        {
            paired[j] = true;
            remote_of[i] = Some(j);
        }
    }
    let mut groups = Vec::with_capacity(refs.len());
    for (i, r) in refs.iter().enumerate() {
        let r: &GitRef = r.borrow();
        if r.is_remote_head() || paired[i] {
            continue;
        }
        groups.push(match remote_of[i] {
            Some(j) => RefGroup::Nestled {
                local: r,
                remote: refs[j].borrow(),
            },
            None => RefGroup::Single(r),
        });
    }
    groups
}

/// How many hex characters of the commit id fit into `width` pixels of mono text.
pub fn id_chars_for_width(width: f32, char_width: f32) -> usize {
    let avail = (width - COLUMN_LEFT_MARGIN).max(0.0);
    ((avail / char_width.max(1.0)).floor() as usize).clamp(1, ObjectId::MAX_HEX_LEN)
}

/// Where the columns of a row of width `[left, right]` are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    /// Graph column.
    pub graph: (f32, f32),
    /// Message column.
    pub message: (f32, f32),
    /// Author column.
    pub author: (f32, f32),
    /// Date column.
    pub date: (f32, f32),
    /// Commit id column.
    pub id: (f32, f32),
    /// Build status column.
    pub build: (f32, f32),
}

impl Columns {
    /// Lay out the columns between `left` and `right`; the message column takes the rest. In a
    /// narrow grid the author column gives way first, then the date, so that the message keeps
    /// [`MIN_MESSAGE_WIDTH`], both to [`READABLE_WIDTHS`] before either goes further; nothing
    /// is ever laid over the graph.
    pub fn layout(left: f32, right: f32, graph_w: f32, st: &GridState) -> Columns {
        let msg_left = left + graph_w;
        let width = |shown: bool, width: f32| if shown { width } else { 0.0 };
        let mut widths = [
            width(st.view.show_author_column, st.author_w),
            width(st.view.show_date_column, st.date_w),
            width(st.view.show_id_column, st.id_w),
        ];
        let mut build_w = match st.build_column {
            Some(BuildColumn { text: true, .. }) => st.build_w,
            Some(_) => BUILD_ICON_WIDTH,
            None => 0.0,
        };
        let room = right - msg_left - MIN_MESSAGE_WIDTH;
        let mut over = widths.iter().sum::<f32>() + build_w - room;
        for floors in [READABLE_WIDTHS, [MIN_COLUMN_WIDTH; 2]] {
            for (width, floor) in widths.iter_mut().zip(floors) {
                let cut = over.min(*width - floor).max(0.0);
                *width -= cut;
                over -= cut;
            }
        }
        // Then the build column, down to its symbol.
        build_w -= over.min(build_w - BUILD_ICON_WIDTH).max(0.0);
        let [author_w, date_w, id_w] = widths;
        let msg_right = (right - build_w - id_w - date_w - author_w)
            .max(msg_left + MIN_MESSAGE_WIDTH)
            .min(right)
            .max(msg_left);
        // Where even that does not fit, the columns on the right are cut off.
        let build_left = (right - build_w).max(msg_right);
        let id_left = (right - build_w - id_w).max(msg_right);
        let date_left = (right - build_w - id_w - date_w).max(msg_right);
        let build = (build_left, right.max(build_left));
        let id = (id_left, build_left);
        let date = (date_left, id_left);
        let author = (msg_right, date_left);
        Columns {
            graph: (left, msg_left),
            message: (msg_left, msg_right),
            author,
            date,
            id,
            build,
        }
    }
}

/// The refs that get a label: all but those the View menu hides.
fn shown_labels<'a>(refs: &'a [Arc<GitRef>], view: &GridPrefs) -> Cow<'a, [Arc<GitRef>]> {
    let hidden = |r: &Arc<GitRef>| match r.kind {
        GitRefKind::RemoteBranch => !view.show_remote_branches,
        GitRefKind::Tag => !view.show_tags,
        _ => false,
    };
    if refs.iter().any(hidden) {
        refs.iter().filter(|r| !hidden(r)).cloned().collect()
    } else {
        Cow::Borrowed(refs)
    }
}

/// What the date column says.
fn date_text(rev: &Revision, view: &GridPrefs, now: i64) -> String {
    let time = if view.show_author_date {
        rev.author_time
    } else {
        rev.commit_time
    };
    if view.relative_date {
        fmt::relative_date(now, time)
    } else {
        fmt::full_date(time)
    }
}

pub(crate) fn paint_text(
    painter: &Painter,
    left: f32,
    center_y: f32,
    right: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> f32 {
    let width = (right - left).max(0.0);
    if width < 4.0 || text.is_empty() {
        return 0.0;
    }
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    let w = galley.size().x;
    painter.galley(
        pos2(left, (center_y - galley.size().y / 2.0).round()),
        galley,
        color,
    );
    w
}

/// The message column of one row: ref labels first, then the subject. Returns where the labels
/// are and their names, for accessibility nodes and clicks.
pub(crate) fn paint_message<'a>(
    painter: &Painter,
    cell: Rect,
    refs: &'a [Arc<GitRef>],
    subject: &str,
    font: FontId,
    text_color: Color32,
    row_selected: bool,
) -> Vec<RefNode<'a>> {
    let mut x = cell.left() + COLUMN_LEFT_MARGIN.min(2.0);
    let msg_right = cell.right() - 2.0;
    let opts = widgets::RefLabelOptions {
        row_selected,
        ..Default::default()
    };
    let mut ref_nodes: Vec<RefNode<'_>> = Vec::new();
    for group in group_refs(refs) {
        if x >= msg_right {
            break;
        }
        let label_cell = Rect::from_min_max(pos2(x, cell.top()), pos2(msg_right, cell.bottom()));
        let row_rect = |r: Rect| {
            Rect::from_min_max(pos2(r.left(), cell.top()), pos2(r.right(), cell.bottom()))
        };
        match group {
            RefGroup::Single(r) => {
                let name = r.short_name();
                let paint =
                    widgets::paint_ref_label_at(painter, label_cell, name, label_kind(r), &opts);
                if let Some(capsule) = paint.capsule {
                    ref_nodes.push((row_rect(capsule), name, &r.full_name));
                }
                x += paint.used;
            }
            RefGroup::Nestled { local, remote } => {
                let paint = widgets::paint_nestled_ref_label(
                    painter,
                    label_cell,
                    local.short_name(),
                    label_kind(local),
                    remote.remote().unwrap_or_else(|| remote.short_name()),
                    &opts,
                );
                if let Some(r) = paint.local {
                    ref_nodes.push((row_rect(r), local.short_name(), &local.full_name));
                }
                if let Some(r) = paint.remote {
                    // The accessible name stays the whole name, `origin/main`.
                    ref_nodes.push((row_rect(r), remote.short_name(), &remote.full_name));
                }
                x += paint.used;
            }
        }
    }
    paint_text(
        painter,
        x,
        cell.center().y,
        msg_right,
        subject,
        font,
        text_color,
    );
    ref_nodes
}

/// A painted ref label: where it is, what it reads and the full name of its ref.
type RefNode<'a> = (Rect, &'a str, &'a str);

/// Round `v` (points) to a whole device pixel.
pub(crate) fn snap(v: f32, pixels_per_point: f32) -> f32 {
    (v * pixels_per_point).round() / pixels_per_point
}

struct VisibleRow {
    row: usize,
    rev: Option<usize>,
    relative: bool,
    paint: Option<PaintRow>,
}

enum Nav {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Draw the grid into `ui`. Returns `true` if the selection changed by user action; branch
/// actions of the context menu and hotkeys go to `actions`.
pub(crate) fn show(
    ui: &mut Ui,
    view: &mut RepoView,
    st: &mut GridState,
    actions: &mut Vec<Action>,
) -> bool {
    let mut selection_changed = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        selection_changed = show_inner(ui, view, st, actions);
    });
    selection_changed
}

/// F2 and Delete on the selected commit (GE's `RenameRef` and `DeleteRef`), for a commit with
/// exactly one branch they can act on.
fn ref_hotkeys(ui: &mut Ui, view: &RepoView, actions: &mut Vec<Action>) {
    let Some(revision) = view.selected_revision() else {
        return;
    };
    let only = |deletable: bool| {
        let mut found = revision
            .refs
            .iter()
            .filter(|r| r.kind == GitRefKind::LocalBranch && !(deletable && r.is_checked_out));
        let first = found.next()?;
        found
            .next()
            .is_none()
            .then(|| first.short_name().to_owned())
    };
    // With no local branch at all, the only remote branch of the commit.
    let only_remote = || {
        let has_local = revision
            .refs
            .iter()
            .any(|r| r.kind == GitRefKind::LocalBranch);
        let mut found = revision
            .refs
            .iter()
            .filter(|r| r.kind == GitRefKind::RemoteBranch && !r.is_remote_head());
        let first = found.next()?;
        (!has_local && found.next().is_none()).then(|| first.short_name().to_owned())
    };
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::F2)
            && let Some(name) = only(false)
        {
            actions.push(Action::Branch(BranchCommand::Rename { name }));
        }
        if i.consume_key(Modifiers::NONE, Key::Delete) {
            if let Some(name) = only(true) {
                actions.push(Action::Branch(BranchCommand::Delete { names: vec![name] }));
            } else if let Some(name) = only_remote() {
                actions.push(Action::Remote(RemoteCommand::DeleteBranch { name }));
            }
        }
    });
}

fn show_inner(
    ui: &mut Ui,
    view: &mut RepoView,
    st: &mut GridState,
    actions: &mut Vec<Action>,
) -> bool {
    let p = palette();
    let ctx = ui.ctx().clone();
    let font = FontId::new(metrics::UI_FONT_SIZE, FontFamily::Proportional);
    let mono = FontId::new(metrics::MONO_FONT_SIZE, FontFamily::Monospace);
    let mono_char_w = ui.fonts_mut(|f| f.glyph_width(&mono, '8'));
    // GE sizes rows from the GDI text height (16 px at 12 px), not from egui's row height (14 px).
    let row_h = metrics::grid_row_height(metrics::text_line_height(metrics::UI_FONT_SIZE));
    let cell = cell_metrics(row_h);
    let area = ui.available_rect_before_wrap();

    // Focus: the grid owns the arrow keys while it has keyboard focus.
    let grid_id = ui.make_persistent_id("revision_grid_focus");
    ui.interact(area, grid_id, Sense::focusable_noninteractive());
    if std::mem::take(&mut st.want_focus) {
        ui.memory_mut(|m| m.request_focus(grid_id));
    }
    let has_focus = ui.memory(|m| m.has_focus(grid_id));
    st.focused = has_focus;

    let mut selection_changed = false;
    let wake = {
        let ctx = ctx.clone();
        // The root window, whichever window happens to be drawn when the thread is done.
        move || ctx.request_repaint_of(egui::ViewportId::ROOT)
    };

    if has_focus {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                grid_id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    tab: false,
                    // It ends a quick search before it takes the keyboard from the grid.
                    escape: !st.search.text.is_empty(),
                },
            );
        });
        let nav = ui.input_mut(|i| {
            let mut nav = None;
            for (key, n) in [
                (Key::ArrowUp, Nav::Up),
                (Key::ArrowDown, Nav::Down),
                (Key::PageUp, Nav::PageUp),
                (Key::PageDown, Nav::PageDown),
                (Key::Home, Nav::Home),
                (Key::End, Nav::End),
            ] {
                if i.consume_key(Modifiers::NONE, key) {
                    nav = Some(n);
                }
            }
            nav
        });
        ref_hotkeys(ui, view, actions);
        selection_changed |= st.type_search(ui, view, wake.clone());
        let copy = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy
            && let Some(id) = view.selected
            && !is_artificial(id)
        {
            ctx.copy_text(id.to_hex());
        }
        if let Some(nav) = nav {
            let total = view.graph.count();
            if total > 0 {
                let page = ((st.viewport_h / row_h).floor() as usize)
                    .saturating_sub(1)
                    .max(1);
                let cur = view.selected_row();
                let target = match (nav, cur) {
                    (Nav::Home, _) => 0,
                    (Nav::End, _) => total - 1,
                    (_, None) => 0,
                    (Nav::Up, Some(c)) => c.saturating_sub(1),
                    (Nav::Down, Some(c)) => (c + 1).min(total - 1),
                    (Nav::PageUp, Some(c)) => c.saturating_sub(page),
                    (Nav::PageDown, Some(c)) => (c + page).min(total - 1),
                };
                if let Some(&id) = view.graph.id_for_row(target) {
                    view.select(id, Some(target), wake.clone());
                    st.multi.clear();
                    st.anchor = Some(id);
                    st.reveal = Some(target);
                    selection_changed = true;
                }
            }
        }
    }

    let total = view.graph.count();
    let mut scroll = ScrollArea::vertical()
        .id_salt("revision_grid_scroll")
        .auto_shrink([false, false]);
    // A selected row that was in view stays there when the list gets lower: the bar of an
    // operation in progress appears above it. That may be while the history is read again,
    // before the row is back.
    let height = ui.available_height();
    if height < st.viewport_h - 0.5 {
        st.keep_selected = st.selected_in_view;
    }
    // A list filtered anew shows the selection, wherever it went.
    if st.viewport_h > 0.0
        && view.take_reveal()
        && let Some(row) = view.selected_row()
    {
        st.reveal = Some(row);
    }
    if st.keep_selected
        && st.reveal.is_none()
        && let Some(row) = view.selected_row()
    {
        st.reveal = Some(row);
        st.keep_selected = false;
    }
    // A list read again quietly: what was in view stays there. At the very top, the top
    // stays, where the new commits are.
    let mut anchored = false;
    if view.take_replaced()
        && st.scroll_offset > 0.5
        && let Some((id, into)) = st.top
        && let Some(row) = view.graph.try_get_row_index(&id)
    {
        st.scroll_offset = row as f32 * row_h + into;
        scroll = scroll.vertical_scroll_offset(st.scroll_offset);
        anchored = true;
    }
    if let Some(row) = st.reveal.take()
        && st.viewport_h > 0.0
    {
        let top = row as f32 * row_h;
        let bottom = top + row_h;
        let view_h = st.viewport_h.min(height);
        let mut off = st.scroll_offset;
        if top < off {
            off = top;
        } else if bottom > off + view_h {
            off = bottom - view_h;
        }
        scroll = scroll.vertical_scroll_offset(off.max(0.0));
    }

    let now = fmt::now_unix();
    let rubber_band = ui.spacing().scroll.kinetic.rubber_band;
    // egui takes an offset beyond the old end for an overscroll and springs back from it.
    ui.spacing_mut().scroll.kinetic.rubber_band = rubber_band && !anchored;
    let output = widgets::scroll_area_rows(ui, scroll, row_h, total, |ui, range| {
        if range.is_empty() {
            return;
        }
        let (cached, more) = view.prepare_rows(range.end - 1);
        if more {
            ui.ctx().request_repaint();
        }
        // First pass: layout data of every visible row, to size the graph column.
        let mut rows: Vec<VisibleRow> = Vec::with_capacity(range.len());
        let mut max_lanes = 1;
        for row in range.clone() {
            if row >= cached {
                rows.push(VisibleRow {
                    row,
                    rev: None,
                    relative: true,
                    paint: None,
                });
                continue;
            }
            let rev = view.revision_at_row(row);
            let relative = view.graph.is_row_relative(row);
            let draw_style = if view.highlighted {
                RevisionGraphDrawStyle::HighlightSelected
            } else if st.view.draw_non_relatives_gray {
                RevisionGraphDrawStyle::DrawNonRelativesGray
            } else {
                RevisionGraphDrawStyle::Normal
            };
            let paint = view.graph.paint_row(
                row,
                &PaintOptions {
                    metrics: cell,
                    draw_style,
                    hover_highlighted: None,
                },
            );
            if let Some(pr) = &paint {
                max_lanes = max_lanes.max(pr.lane_count);
            }
            rows.push(VisibleRow {
                row,
                rev,
                relative,
                paint,
            });
        }
        let graph_w = if st.view.show_graph_column {
            graph_column_width(max_lanes, cell.lane_width)
        } else {
            0.0
        };
        let ppp = ui.pixels_per_point();
        let id_chars = id_chars_for_width(st.id_w, mono_char_w);

        for vr in &rows {
            let (slot, resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
            // Snap the painted row to whole device pixels so neighbouring rows (and the graph
            // lines that run through them) join without seams while scrolling.
            let rect = Rect::from_min_max(
                pos2(slot.left(), snap(slot.top(), ppp)),
                pos2(slot.right(), snap(slot.bottom(), ppp)),
            );
            let cols = Columns::layout(rect.left(), rect.right(), graph_w, st);
            st.shown = Some(cols);
            let rev = vr.rev.map(|i| &view.revisions[i]);
            let selected = rev.is_some_and(|r| st.is_picked(view.selected, r.id));
            if !ui.is_rect_visible(slot) {
                continue;
            }
            let bg = if selected {
                if has_focus {
                    p.grid_row_selected
                } else {
                    p.grid_row_selected_inactive
                }
            } else if vr.row % 2 == 0 {
                p.grid_row_alt
            } else {
                p.panel_bg
            };
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, bg);
            let Some(rev) = rev else { continue };

            let text_color = row_text_color(
                p,
                selected && has_focus,
                st.view.draw_non_relatives_text_gray && !vr.relative,
            );
            let cy = rect.center().y;

            if let Some(pr) = &vr.paint
                && st.view.show_graph_column
            {
                let graph_cell = Rect::from_min_max(
                    pos2(cols.graph.0, rect.top()),
                    pos2(cols.graph.1, rect.bottom()),
                );
                paint_graph_row(&painter, graph_cell, pr, cell, p.text);
            }

            let message_cell =
                Rect::from_x_y_ranges(cols.message.0..=cols.message.1, rect.y_range());
            // The artificial rows have a name and the change counts, and nothing in the other
            // columns.
            let which = Artificial::of(rev.id);
            let labels = shown_labels(&rev.refs, &st.view);
            let ref_nodes = if let Some(which) = which {
                artificial::paint_row(
                    ui,
                    &painter,
                    message_cell,
                    which,
                    view.change_counts(which),
                    &artificial::RowText {
                        font: font.clone(),
                        color: text_color,
                        selected: selected && has_focus,
                    },
                );
                Vec::new()
            } else {
                let ref_nodes = paint_message(
                    &painter,
                    message_cell,
                    &labels,
                    &rev.subject,
                    font.clone(),
                    text_color,
                    selected && has_focus,
                );
                paint_text(
                    &painter,
                    cols.author.0 + COLUMN_LEFT_MARGIN,
                    cy,
                    cols.author.1 - 2.0,
                    &rev.author,
                    font.clone(),
                    text_color,
                );
                paint_text(
                    &painter,
                    cols.date.0 + COLUMN_LEFT_MARGIN,
                    cy,
                    cols.date.1 - COLUMN_LEFT_MARGIN,
                    &date_text(rev, &st.view, now),
                    font.clone(),
                    text_color,
                );
                let hex = rev.id.to_hex();
                paint_text(
                    &painter,
                    cols.id.0 + COLUMN_LEFT_MARGIN,
                    cy,
                    cols.id.1,
                    &hex[..id_chars.min(hex.len())],
                    mono.clone(),
                    text_color,
                );
                ref_nodes
            };

            let build = st
                .build_column
                .and_then(|column| Some((column, st.builds.get(&rev.id)?.clone())));
            let build_cell = Rect::from_x_y_ranges(cols.build.0..=cols.build.1, rect.y_range());
            if let Some((column, build)) = &build {
                let highlighted = selected && has_focus;
                paint_text(
                    &painter,
                    cols.build.0 + COLUMN_LEFT_MARGIN.min(4.0),
                    cy,
                    cols.build.1,
                    &build_text(*column, build),
                    font.clone(),
                    status_color(p, build.status, highlighted, text_color),
                );
            }

            // Accessibility nodes (and clicks) for the visible row and its ref labels.
            resp.widget_info(|| {
                WidgetInfo::selected(Role::ListItem, true, selected, rev.subject.clone())
            });
            // A right click selects the commit too, then opens its menu.
            let mut clicked = resp.clicked() || resp.secondary_clicked();
            let mut secondary = resp.secondary_clicked();
            // The tooltip of the message column names the changed files.
            let summary = which
                .and_then(|w| view.change_counts(w))
                .map(artificial::ChangeCounts::summary)
                .filter(|s| !s.is_empty());
            let resp = match summary {
                Some(summary)
                    if resp
                        .hover_pos()
                        .is_some_and(|p| message_cell.x_range().contains(p.x)) =>
                {
                    resp.on_hover_text_at_pointer(summary)
                }
                _ => resp,
            };
            // The list holds the body only for recent commits; a right click loads the rest.
            let message = || full_message(view.detail.full(&rev.id).unwrap_or(rev));
            context_menu(&resp, |ui| match which {
                Some(which) => {
                    // The index row resets everything, the working directory only itself.
                    let can_reset = view.status().is_some_and(|s| {
                        s.entries
                            .iter()
                            .any(|e| which == Artificial::Index || e.unstaged.is_some())
                    });
                    artificial::menu(ui, which, can_reset, actions);
                }
                None => {
                    let selection = st.selection(Some(rev.id));
                    let bisecting = view.bisect().is_some();
                    let picked = Picked {
                        selection: &selection,
                        bisecting,
                    };
                    revision_menu(ui, rev, &message(), None, &picked, actions);
                    build_entries(ui, st.builds.get(&rev.id).map(|b| &**b));
                }
            });
            // The status over its column: a click opens the build's page, as GE's column does.
            if let Some((_, build)) = &build {
                let r = ui.interact(build_cell, resp.id.with("build"), Sense::click());
                r.widget_info(|| {
                    let text = trf("Build status: {0}", &[&build.tooltip_text()]);
                    let role = match build.url {
                        Some(_) => Role::Link,
                        None => Role::Label,
                    };
                    WidgetInfo::labeled(role, true, text)
                });
                let r = match build.url {
                    Some(_) => r.on_hover_cursor(CursorIcon::PointingHand),
                    None => r,
                };
                let r = r.on_hover_text(build.tooltip_text());
                match &build.url {
                    Some(url) => {
                        if r.clicked() {
                            open_page(ui.ctx(), url);
                        }
                    }
                    None => clicked |= r.clicked(),
                }
                clicked |= r.secondary_clicked();
                secondary |= r.secondary_clicked();
                context_menu(&r, |ui| {
                    let selection = st.selection(Some(rev.id));
                    let picked = Picked {
                        selection: &selection,
                        bisecting: view.bisect().is_some(),
                    };
                    revision_menu(ui, rev, &message(), None, &picked, actions);
                    build_entries(ui, Some(build));
                });
            }
            for (i, (node, name, full_name)) in ref_nodes.iter().enumerate() {
                let r = ui.interact(*node, resp.id.with(("ref", i)), Sense::click());
                r.widget_info(|| WidgetInfo::labeled(Role::Label, true, *name));
                clicked |= r.clicked() || r.secondary_clicked();
                secondary |= r.secondary_clicked();
                context_menu(&r, |ui| {
                    let selection = st.selection(Some(rev.id));
                    let picked = Picked {
                        selection: &selection,
                        bisecting: view.bisect().is_some(),
                    };
                    revision_menu(ui, rev, &message(), Some(full_name), &picked, actions);
                    build_entries(ui, st.builds.get(&rev.id).map(|b| &**b));
                });
            }
            if clicked {
                let modifiers = ui.input(|i| i.modifiers);
                let (id, row) = st.click(view, rev.id, vr.row, secondary, modifiers);
                view.select(id, row, wake.clone());
                ui.memory_mut(|m| m.request_focus(grid_id));
                selection_changed = true;
            }
        }
        // Rows below the end while the last rows are still being built are drawn empty.
    });
    ui.spacing_mut().scroll.kinetic.rubber_band = rubber_band;
    st.scroll_offset = output.state.clamped_offset().y;
    st.viewport_h = output.inner_rect.height();
    let first = (st.scroll_offset / row_h).floor();
    st.top = view
        .graph
        .id_for_row(first as usize)
        .map(|&id| (id, st.scroll_offset - first * row_h));
    if let Some(row) = view.selected_row() {
        let top = row as f32 * row_h;
        let end = st.scroll_offset + st.viewport_h;
        st.selected_in_view = top >= st.scroll_offset - 0.5 && top + row_h <= end + 0.5;
    }

    // Placeholder text while there is nothing to show.
    // As GE, a filter that leaves nothing leaves the list empty; the toolbar tells it is there.
    let filtered_away =
        matches!(view.state, crate::repo::LoadState::Finished { .. }) && view.is_filtered();
    if (total == 0 && !filtered_away) || (view.is_loading() && view.graph.cached_count() == 0) {
        let text = match &view.state {
            crate::repo::LoadState::Loading => tr("Loading…").to_owned(),
            crate::repo::LoadState::Finished { .. } => tr("No commits").to_owned(),
            crate::repo::LoadState::Failed(e) => trf("Could not load the history: {0}", &[&e]),
        };
        ui.painter().text(
            area.center_top() + vec2(0.0, 20.0),
            Align2::CENTER_TOP,
            text,
            font.clone(),
            p.text_muted,
        );
    }

    st.paint_search(ui, area);

    // Column dividers: drag the left edge of author, date or id. These are not widgets, so they
    // never swallow a click on a row: a drag only starts when the press lands within a few pixels
    // of the boundary, and a plain click anywhere on a row selects it.
    if let Some(shown) = st.shown {
        let strip = output.inner_rect;
        // A hidden column has no edge to drag.
        let edges: Vec<(&str, f32)> = [
            ("author", shown.author, st.view.show_author_column),
            ("date", shown.date, st.view.show_date_column),
            ("id", shown.id, st.view.show_id_column),
            (
                "build",
                shown.build,
                st.build_column.is_some_and(|c| c.text),
            ),
        ]
        .into_iter()
        .filter(|&(_, _, shown)| shown)
        .map(|(name, column, _)| (name, column.0))
        .collect();
        let (pos, pressed, down, delta) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.delta().x,
            )
        });
        let band = |name: &str| {
            let x = edges.iter().find(|(n, _)| *n == name).map_or(0.0, |e| e.1);
            Rect::from_min_max(pos2(x - 3.0, strip.top()), pos2(x + 3.0, strip.bottom()))
        };
        if !down {
            st.divider_drag = None;
        } else if pressed
            && let Some(p) = pos
            && ui.rect_contains_pointer(strip)
        {
            st.divider_drag = edges.iter().map(|e| e.0).find(|n| band(n).contains(p));
        }
        let hot = st.divider_drag.or_else(|| {
            let p = pos.filter(|_| ui.rect_contains_pointer(strip))?;
            edges.iter().map(|e| e.0).find(|n| band(n).contains(p))
        });
        if hot.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if let Some(name) = st.divider_drag {
            // From the width on screen, which a narrow grid makes less than the chosen one.
            let (w, (left, right)) = match name {
                "author" => (&mut st.author_w, shown.author),
                "date" => (&mut st.date_w, shown.date),
                "build" => (&mut st.build_w, shown.build),
                _ => (&mut st.id_w, shown.id),
            };
            if delta != 0.0 {
                *w = (right - left - delta).max(MIN_COLUMN_WIDTH);
            }
        }
    }
    selection_changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_right_anchored_and_message_takes_the_rest() {
        let st = GridState::default();
        let c = Columns::layout(10.0, 910.0, 22.0, &st);
        assert_eq!(c.id, (850.0, 910.0));
        assert_eq!(c.date, (720.0, 850.0));
        assert_eq!(c.author, (590.0, 720.0));
        assert_eq!(c.graph, (10.0, 32.0));
        assert_eq!(c.message, (32.0, 590.0));
        // A narrow grid keeps a minimum message width: the author gives way, then the date.
        // The grid of a 708 px window: both still read.
        let narrow = Columns::layout(0.0, 430.0, 40.0, &st);
        assert_eq!(narrow.message, (40.0, 220.0));
        assert_eq!(narrow.author, (220.0, 275.0));
        assert_eq!(narrow.date, (275.0, 370.0));
        let narrower = Columns::layout(0.0, 360.0, 40.0, &st);
        assert_eq!(narrower.message, (40.0, 220.0));
        assert_eq!(narrower.author, (220.0, 245.0));
        assert_eq!(narrower.date, (245.0, 300.0));
        // Nothing lies over the graph, however narrow it gets.
        for width in [300.0, 200.0, 100.0, 30.0] {
            let c = Columns::layout(0.0, width, 40.0, &st);
            assert_eq!(c.message.0, 40.0);
            for (from, to) in [c.message, c.author, c.date, c.id] {
                assert!(40.0 <= from && from <= to, "{width}: {c:?}");
            }
        }
    }

    fn git_ref(full_name: &str, kind: GitRefKind, checked_out: bool) -> GitRef {
        GitRef {
            full_name: full_name.to_owned(),
            target: ObjectId::from_bytes([0xab; 20]),
            tag_object: None,
            kind,
            is_checked_out: checked_out,
            qualified: false,
        }
    }

    #[test]
    fn local_branch_and_same_name_remote_nestle() {
        let refs = [
            git_ref("refs/remotes/origin/main", GitRefKind::RemoteBranch, false),
            git_ref("refs/remotes/origin/HEAD", GitRefKind::RemoteBranch, false),
            git_ref("refs/heads/main", GitRefKind::LocalBranch, true),
            git_ref("refs/tags/v1.0", GitRefKind::Tag, false),
            git_ref("refs/heads/feature", GitRefKind::LocalBranch, false),
            git_ref(
                "refs/remotes/upstream/feature",
                GitRefKind::RemoteBranch,
                false,
            ),
            git_ref("refs/remotes/origin/other", GitRefKind::RemoteBranch, false),
        ];
        let groups = group_refs(&refs);
        assert_eq!(
            groups,
            vec![
                RefGroup::Nestled {
                    local: &refs[2],
                    remote: &refs[0]
                },
                RefGroup::Single(&refs[3]),
                RefGroup::Nestled {
                    local: &refs[4],
                    remote: &refs[5]
                },
                RefGroup::Single(&refs[6]),
            ],
            "remote HEAD dropped, pairs sit at the local branch"
        );
    }

    #[test]
    fn remote_with_a_different_branch_name_stays_separate() {
        let refs = [
            git_ref("refs/heads/main", GitRefKind::LocalBranch, false),
            git_ref(
                "refs/remotes/origin/main-old",
                GitRefKind::RemoteBranch,
                false,
            ),
        ];
        assert!(
            group_refs(&refs)
                .iter()
                .all(|g| matches!(g, RefGroup::Single(_)))
        );
    }

    #[test]
    fn rows_that_are_not_ancestors_of_head_keep_the_normal_text_colour_by_default() {
        let p = palette();
        assert!(!GridState::default().view.draw_non_relatives_text_gray);
        assert_eq!(row_text_color(p, false, false), p.text);
        assert_eq!(row_text_color(p, false, true), p.grid_text_non_relative);
        assert_eq!(row_text_color(p, true, true), p.grid_row_selected_text);
    }

    #[test]
    fn a_hidden_column_gives_its_room_to_the_message() {
        let mut st = GridState::default();
        let all = Columns::layout(0.0, 1000.0, 50.0, &st);
        st.view.show_author_column = false;
        st.view.show_id_column = false;
        let some = Columns::layout(0.0, 1000.0, 50.0, &st);
        let width = |(from, to): (f32, f32)| to - from;
        assert_eq!(width(some.author), 0.0);
        assert_eq!(width(some.id), 0.0);
        assert_eq!(width(some.date), width(all.date));
        assert_eq!(
            width(some.message),
            width(all.message) + width(all.author) + width(all.id)
        );
    }

    #[test]
    fn id_column_shows_as_many_chars_as_fit() {
        assert_eq!(id_chars_for_width(60.0, 7.0), 7);
        assert_eq!(id_chars_for_width(10.0, 7.0), 1);
        assert_eq!(id_chars_for_width(10_000.0, 7.0), 64);
    }
}
