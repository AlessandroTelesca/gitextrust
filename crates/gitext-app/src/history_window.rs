//! The File history window (GE's `FormFileHistory`): the commits that touched a file, across
//! renames, above the Commit, Diff, View and Blame pages of the selected one.
//!
//! The history streams in from `git log --follow`; closing the window kills git. It opens with
//! the commit it was opened from selected, or else that commit's nearest ancestor that touched the
//! file.
//!
//! GE's filter box over the list keeps the commits that match; like `git log` with `--grep`,
//! `--committer` and `--author`, every checked field has to.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use egui::{
    CentralPanel, EventFilter, FontFamily, FontId, Id, Key, Modifiers, Panel, Popup,
    PopupCloseBehavior, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2,
};
use gitext_git::{
    CancelToken, ChangeStatus, FileHistory, FileRevision, GitRunner, HistoryOptions, ObjectId,
    RefsSnapshot, Revision,
};
use gitext_ui::diff_view::DiffViewState;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};
use regex::Regex;

use crate::blame_view::{BlameCommand, BlameKey, BlameView};
use crate::browse::{ListScroll, Loaded, Loader, Recent, display, note};
use crate::commit_info::{self, full_message};
use crate::copy_menu;
use crate::diff_tab::{DiffContent, DiffKey, filter_regex, patch_view};
use crate::fmt;
use crate::graph_paint::COLUMN_LEFT_MARGIN;
use crate::grid::{Columns, GridState, id_chars_for_width, paint_message, paint_text};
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

/// What the reading thread sends.
enum HistoryEvent {
    /// The next commit; `true` for the one to select when the window opens.
    Revision(Box<FileRevision>, bool),
    Finished(Result<(), String>),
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
    message: bool,
    committer: bool,
    author: bool,
    pattern: Option<Regex>,
    /// The start of a commit id, which passes whatever the fields say.
    hash: Option<String>,
}

impl Default for Filter {
    fn default() -> Self {
        // GE starts with "Commit message" alone checked.
        Self {
            text: String::new(),
            message: true,
            committer: false,
            author: false,
            pattern: None,
            hash: None,
        }
    }
}

impl Filter {
    fn apply(&mut self) {
        let text = self.text.trim();
        self.pattern = filter_regex(text);
        self.hash = (text.len() >= HASH_MIN && text.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| text.to_ascii_lowercase());
    }

    fn passes(&self, rev: &Revision) -> bool {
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
    }
}

/// The state of one File history window.
pub(crate) struct HistoryWindow {
    runner: GitRunner,
    work_tree: PathBuf,
    refs: Option<Arc<RefsSnapshot>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The file as named in [`Self::from`].
    path: PathBuf,
    path_kind: PathKind,
    /// The commit the window was opened from.
    from: ObjectId,

    events: Receiver<HistoryEvent>,
    cancel: CancelToken,
    entries: Vec<FileRevision>,
    /// The entries the filter lets through, in order: the rows of the list.
    shown: Vec<usize>,
    filter: Filter,
    state: State,
    /// An index into [`Self::entries`]; it counts only while the filter shows it.
    selected: Option<usize>,
    /// Commit to select when it arrives, until the user picks one. While it is [`Self::from`],
    /// its nearest ancestor in the history counts too.
    wanted: Option<ObjectId>,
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
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut window = Self {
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
            shown: Vec::new(),
            filter: Filter::default(),
            state: State::Loading,
            selected: None,
            wanted: Some(request.commit),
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
        self.shown.clear();
        self.selected = None;
        self.state = State::Loading;

        let runner = self.runner.clone();
        let token = self.cancel.clone();
        let wake = Arc::clone(&self.wake);
        let path = self.path.clone();
        let from = self.from;
        let follow_renames = self.path_kind != PathKind::Folder;
        // After F5 the selected commit is wanted again, which is in the history itself.
        let mut seek_ancestor = self.wanted == Some(from);
        let spawned = std::thread::Builder::new()
            .name("git-history".into())
            .spawn(move || {
                let options = HistoryOptions {
                    start: history_start(&runner, from, &path),
                    follow_renames,
                    all_bodies: true,
                    ..HistoryOptions::default()
                };
                let mut read = || {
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
                        // The receiver is gone when the window was closed.
                        let event = HistoryEvent::Revision(Box::new(entry), nearest);
                        if tx.send(event).is_err() {
                            break;
                        }
                        wake();
                    }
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
        self.wanted = self.current().map(|e| e.revision.id).or(self.wanted);
        self.diffs.clear();
        self.files.clear();
        self.blame.clear();
        self.start();
    }

    /// Take over the commits read so far.
    pub(crate) fn poll(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                HistoryEvent::Revision(mut entry, nearest) => {
                    if let Some(refs) = &self.refs {
                        entry.revision.refs = refs.refs_at(&entry.revision.id).to_vec();
                    }
                    let index = self.entries.len();
                    let shown = self.filter.passes(&entry.revision);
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
                HistoryEvent::Finished(result) => {
                    self.state = match result {
                        Ok(()) => State::Finished,
                        Err(e) => State::Failed(e),
                    };
                }
            }
        }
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

    /// Filter by what the box holds now.
    fn apply_filter(&mut self) {
        self.filter.apply();
        self.shown = (0..self.entries.len())
            .filter(|&i| self.filter.passes(&self.entries[i].revision))
            .collect();
        if self.current().is_none()
            && let Some(&first) = self.shown.first()
        {
            self.select(first);
        }
        self.scroll.reveal = self.selected.and_then(|i| self.row_of(i));
    }

    /// `File History - <path> (<name at the selected commit>) - <repository>`.
    pub(crate) fn title(&self) -> String {
        let mut title = format!("File History - {}", display(&self.path));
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
        self.scroll.reveal = self.row_of(index);
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, loader: &mut Loader) {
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
        let commit = (HistoryTab::Commit, Icon::CommitSummary, "Commit");
        let diff = (HistoryTab::Diff, Icon::Diff, "Diff");
        let view = (HistoryTab::View, Icon::ViewFile, "View");
        let blame = (HistoryTab::Blame, Icon::Blame, "Blame");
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
            let label = ui.label("Filter:").id;
            let field = ui
                .add_sized(
                    vec2(FILTER_WIDTH, metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(&mut self.filter.text),
                )
                .labelled_by(label);
            apply |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let types = widgets::toolbar_button(ui, Icon::Filter, "Filter type");
            Popup::menu(&types)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .style(popup_style)
                .show(|ui| {
                    let filter = &mut self.filter;
                    for (on, text) in [
                        (&mut filter.message, "Commit message"),
                        (&mut filter.committer, "Committer"),
                        (&mut filter.author, "Author"),
                    ] {
                        apply |= ui.checkbox(on, text).changed();
                    }
                    ui.add_enabled(
                        false,
                        egui::Checkbox::new(&mut false, "Diff contains (SLOW)"),
                    )
                    .on_disabled_hover_text("Not implemented yet");
                });
        });
        if apply {
            self.apply_filter();
            ui.ctx().request_repaint();
        }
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

    /// The revision list: message, author, date and commit id, like the revision grid without
    /// its graph.
    fn list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        if self.shown.is_empty() {
            let text = match &self.state {
                State::Loading => "Loading history…",
                State::Finished => "No commits",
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
        let (entries, shown) = (&self.entries, &self.shown);
        let tabs = self.visible_tabs();
        let mut clicked = None;
        let mut page = None;
        self.scroll.show(
            ui,
            "history_scroll",
            row_height,
            shown.len(),
            |ui, range| {
                for row in range {
                    let i = shown[row];
                    let response = revision_row(
                        ui,
                        list_id,
                        row,
                        &entries[i],
                        selected == Some(i),
                        focused,
                        now,
                    );
                    // A right click selects too, so the menu acts on what is highlighted.
                    if response.clicked() || response.secondary_clicked() {
                        clicked = Some(i);
                    }
                    context_menu(&response, |ui| {
                        row_menu(ui, &entries[i].revision, &tabs, &mut page);
                    });
                }
            },
        );
        if let Some(i) = clicked {
            ui.memory_mut(|m| m.request_focus(list_id));
            self.selected = Some(i);
            self.wanted = None;
            ui.ctx().request_repaint();
        }
        if let Some(page) = page {
            self.tab = page;
            ui.ctx().request_repaint();
        }
    }
}

impl Drop for HistoryWindow {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The context menu of a row (`FileHistoryContextMenu`). The pages of this window show the
/// commit; `tabs` are those the selected one offers.
fn row_menu(
    ui: &mut Ui,
    rev: &Revision,
    tabs: &[(HistoryTab, Icon, &'static str)],
    page: &mut Option<HistoryTab>,
) {
    copy_menu::revision_submenu(ui, rev, &full_message(rev));
    menu_separator(ui);
    for (tab, icon, text) in [
        (HistoryTab::Diff, Icon::Diff, "Diff"),
        (HistoryTab::View, Icon::ViewFile, "View"),
        (HistoryTab::Blame, Icon::Blame, "Blame"),
    ] {
        let offered = tabs.iter().any(|t| t.0 == tab);
        if menu_item(ui, Some(icon), text, None, offered).clicked() {
            *page = Some(tab);
            ui.close();
        }
    }
    menu_separator(ui);
    menu_item(ui, None, "Open with difftool", Some("F3"), false);
}

/// One revision.
fn revision_row(
    ui: &mut Ui,
    list: Id,
    index: usize,
    entry: &FileRevision,
    selected: bool,
    focused: bool,
    now: i64,
) -> egui::Response {
    let p = palette();
    let height = metrics::grid_row_height(metrics::text_line_height(metrics::UI_FONT_SIZE));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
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
    let cols = Columns::layout(rect.left(), rect.right(), COLUMN_LEFT_MARGIN, &widths);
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
        &hex[..chars],
        mono,
        color,
    );
    response.on_hover_text(format!("{}\n{}", rev.subject, hex))
}
