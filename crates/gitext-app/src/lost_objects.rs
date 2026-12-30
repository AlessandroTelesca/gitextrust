//! "Recover lost objects" (GE's `FormVerify`): what `git fsck` finds, filtered and sorted, with
//! the content of the chosen object, and what can be done with it. The owner runs what
//! [`LostWindow::show`] asks for; reading contents happens here, on threads.
//!
//! Where this differs from GE: the content is below the list, not beside it; "Recover selected
//! objects" keeps the `LOST_FOUND_` tags made earlier ("Delete all LOST_FOUND tags" removes
//! them); "Save as..." asks for the path in a text field.

use gitext_i18n::{tr, tr_in, trf};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

use egui::{
    Align, Align2, Context, FontId, Key, Layout, Modifiers, Rect, Role, ScrollArea, Sense, Stroke,
    TextEdit, Ui, UiBuilder, ViewportId, WidgetInfo, pos2, vec2,
};
use gitext_git::{
    GitRunner, LostKind, LostObject, LostOptions, LostState, ObjectId, guess_extension, is_binary,
    lost_file_name, lost_object_content, save_blob,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::branch_dialogs::{default_button_response, error_line};
use crate::dialogs;
use crate::fmt;
use crate::ui_chrome::{context_menu, menu_item, menu_separator};

const TITLE: &str = "Verify database";
const HELP: &str = "By default only unreferenced objects that are older than 2 weeks are removed \
                    when cleaning up the database. All other object are only deleted when you run \
                    \"Remove all dangling objects\".\n\nCheck commits you want to recover and \
                    press Recover button. Context menu for additional operations.\nDouble-click \
                    on a row for quick view.";
const ROW_HEIGHT: f32 = 18.0;
/// Widths of the check box and of the columns but the subject, which takes the rest.
const CHECK: f32 = 24.0;
const DATE: f32 = 100.0;
const TYPE: f32 = 150.0;
const AUTHOR: f32 = 90.0;
const HASH: f32 = 64.0;
/// How much of an object is shown.
const SHOWN_BYTES: usize = 256 * 1024;
/// Of how many blobs the kind of content is guessed.
const GUESSED: usize = 500;

/// What a frame of the window asks of its owner.
pub(crate) enum LostRequest {
    /// Run fsck again.
    Reload(LostOptions),
    /// Tag these.
    Recover(Vec<LostObject>),
    SaveObjects,
    /// `git prune`; confirmed.
    Prune,
    /// Confirmed.
    DeleteTags,
    CreateTag(ObjectId),
    CreateBranch(ObjectId),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Date,
    Type,
    Subject,
    Author,
    Hash,
    Parent,
}

/// A question or box that lies over the window.
enum Ask {
    Prune,
    DeleteTags,
    Message {
        title: &'static str,
        text: String,
        icon: Icon,
        /// The window closes with the box.
        closes: bool,
    },
    /// The path to save the blob to.
    SaveAs(ObjectId, String),
    Overwrite(ObjectId, PathBuf),
    /// GE's quick view.
    View(String, String),
}

/// The content of one object as it is shown.
struct Content {
    id: ObjectId,
    text: String,
    /// The name "Save as..." proposes for a blob.
    file_name: Option<String>,
}

type Read = (ObjectId, LostKind, Result<Vec<u8>, String>);

/// The guessing of blob types, stopped when the window goes.
struct Guessing {
    rx: Receiver<(ObjectId, &'static str)>,
    stop: Arc<AtomicBool>,
}

impl Drop for Guessing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct LostWindow {
    runner: GitRunner,
    /// Where "Save as..." proposes to save.
    save_folder: PathBuf,
    pub(crate) options: LostOptions,
    show_commits: bool,
    show_others: bool,
    objects: Vec<LostObject>,
    /// Indices of the objects that pass the filter, in the order shown.
    visible: Vec<usize>,
    sort: (Column, bool),
    types: HashMap<ObjectId, &'static str>,
    guessing: Option<Guessing>,
    checked: HashSet<ObjectId>,
    current: Option<ObjectId>,
    content: Option<Content>,
    reading: Option<(ObjectId, Receiver<Read>)>,
    /// Why fsck could not be run.
    pub(crate) failed: Option<String>,
    ask: Option<Ask>,
    /// The row to scroll to.
    reveal: Option<usize>,
}

impl LostWindow {
    pub(crate) fn new(runner: GitRunner, save_folder: PathBuf) -> Self {
        Self {
            runner,
            save_folder,
            options: LostOptions::default(),
            show_commits: true,
            show_others: false,
            objects: Vec::new(),
            visible: Vec::new(),
            sort: (Column::Date, false),
            types: HashMap::new(),
            guessing: None,
            checked: HashSet::new(),
            current: None,
            content: None,
            reading: None,
            failed: None,
            ask: None,
            reveal: None,
        }
    }

    /// Take what fsck found.
    pub(crate) fn set_objects(&mut self, objects: Vec<LostObject>) {
        self.objects = objects;
        self.failed = None;
        self.guessing = None;
        let ids: HashSet<ObjectId> = self.objects.iter().map(|o| o.id).collect();
        self.checked.retain(|id| ids.contains(id));
        self.sort = (Column::Date, false);
        self.filter();
    }

    /// Whether a question or a box lies over the window.
    pub(crate) fn is_asking(&self) -> bool {
        self.ask.is_some()
    }

    /// Say `text` in a box over the window.
    fn say(&mut self, title: &'static str, text: String) {
        self.ask = Some(Ask::Message {
            title,
            text,
            icon: Icon::Warning,
            closes: false,
        });
    }

    /// The chosen objects were tagged, or were not. As GE, the window closes if nothing that it
    /// shows was left out.
    pub(crate) fn tagged(&mut self, made: Result<usize, String>) {
        self.ask = Some(match made {
            Ok(count) => Ask::Message {
                title: tr("Tags created"),
                text: trf(
                    "{0} Tags created.\n\nDo not forget to delete these tags when finished.",
                    &[&count],
                ),
                icon: Icon::Information,
                closes: count == self.visible.len(),
            },
            Err(e) => Ask::Message {
                title: tr(TITLE),
                text: e,
                icon: Icon::Warning,
                closes: false,
            },
        });
    }

    fn kind_text(&self, object: &LostObject) -> String {
        let state = match object.state {
            LostState::Dangling => "dangling",
            LostState::Unreachable => "unreachable",
            LostState::Missing => "missing",
        };
        let kind = match object.kind {
            LostKind::Commit => "commit",
            LostKind::Tag => "tag",
            LostKind::Tree => "tree",
            LostKind::Blob => "blob",
        };
        match self.types.get(&object.id) {
            Some(extension) => format!("{state} {kind} ({}: {extension})", tr("seemingly")),
            None => format!("{state} {kind}"),
        }
    }

    fn filter(&mut self) {
        let (commits, others) = (self.show_commits, self.show_others);
        self.visible = (0..self.objects.len())
            .filter(|&i| {
                let commit = matches!(self.objects[i].kind, LostKind::Commit | LostKind::Tag);
                if commit { commits } else { others }
            })
            .collect();
        let (column, ascending) = self.sort;
        let mut visible = std::mem::take(&mut self.visible);
        visible.sort_by(|&a, &b| {
            let (a, b) = (&self.objects[a], &self.objects[b]);
            let order = match column {
                Column::Date => a.date.cmp(&b.date),
                Column::Type => self.kind_text(a).cmp(&self.kind_text(b)),
                Column::Subject => a.subject.cmp(&b.subject),
                Column::Author => a.author.cmp(&b.author),
                Column::Hash => a.id.to_hex().cmp(&b.id.to_hex()),
                Column::Parent => {
                    let hex = |o: &LostObject| o.parent.map(|p| p.to_hex());
                    hex(a).cmp(&hex(b))
                }
            };
            if ascending { order } else { order.reverse() }
        });
        self.visible = visible;
        if self.current.is_some_and(|id| self.row_of(id).is_none()) {
            self.current = None;
        }
    }

    fn row_of(&self, id: ObjectId) -> Option<usize> {
        self.visible.iter().position(|&i| self.objects[i].id == id)
    }

    fn object(&self, id: ObjectId) -> Option<&LostObject> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// Guess what the lost blobs are, once they are shown.
    fn guess_types(&mut self, ctx: &Context) {
        if let Some(guessing) = &self.guessing {
            let mut changed = false;
            while let Ok((id, extension)) = guessing.rx.try_recv() {
                self.types.insert(id, extension);
                changed = true;
            }
            if changed {
                ctx.request_repaint();
            }
            return;
        }
        if !self.show_others {
            return;
        }
        let blobs: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|o| o.kind == LostKind::Blob && o.state != LostState::Missing)
            .map(|o| o.id)
            .filter(|id| !self.types.contains_key(id))
            .take(GUESSED)
            .collect();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (runner, stopped, wake) = (self.runner.clone(), Arc::clone(&stop), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("git-lost-types".into())
            .spawn(move || {
                for id in blobs {
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(content) = lost_object_content(&runner, id, LostKind::Blob)
                        && tx.send((id, guess_extension(&content))).is_ok()
                    {
                        wake.request_repaint_of(ViewportId::ROOT);
                    }
                }
            });
        if spawned.is_ok() {
            self.guessing = Some(Guessing { rx, stop });
        }
    }

    /// Read the content of the current object, one at a time.
    fn read_content(&mut self, ctx: &Context) {
        if let Some((_, rx)) = &self.reading {
            match rx.try_recv() {
                Ok((id, kind, read)) => {
                    self.content = Some(shown(id, kind, read));
                    self.reading = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.reading = None,
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        let Some(object) = self.current.and_then(|id| self.object(id)) else {
            self.content = None;
            return;
        };
        if self.content.as_ref().is_some_and(|c| c.id == object.id) {
            return;
        }
        let (id, kind) = (object.id, object.kind);
        if object.state == LostState::Missing {
            self.content = Some(Content {
                id,
                text: tr("The object is missing.").to_owned(),
                file_name: None,
            });
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (runner, wake) = (self.runner.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("git-lost-content".into())
            .spawn(move || {
                let read = lost_object_content(&runner, id, kind).map_err(|e| e.to_string());
                let _ = tx.send((id, kind, read));
                wake.request_repaint_of(ViewportId::ROOT);
            });
        if spawned.is_ok() {
            self.reading = Some((id, rx));
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> Option<LostRequest> {
        self.guess_types(ctx);
        self.read_content(ctx);
        let screen = ctx.content_rect();
        let width = (screen.width() - 40.0).min(1000.0);
        let height = (screen.height() - 290.0).clamp(160.0, 560.0);
        let covered = self.ask.is_some();
        let mut request = None;
        let mut double = false;
        let ((), closed) = dialogs::dialog(ctx, "lost_objects", tr(TITLE), width, |ui| {
            if covered {
                ui.disable();
            }
            self.header(ui, &mut request);
            if let Some(error) = &self.failed {
                error_line(ui, error);
            }
            let list = (height * 0.55).round();
            double = self.list(ui, list, &mut request);
            ui.add_space(4.0);
            self.viewer(ui, height - list);
            ui.add_space(6.0);
            self.buttons(ui, &mut request);
        });
        if double {
            self.view();
        }
        if closed {
            return Some(LostRequest::Close);
        }
        if request.is_some() {
            ctx.request_repaint();
            return request;
        }
        self.questions(ctx)
    }

    fn header(&mut self, ui: &mut Ui, request: &mut Option<LostRequest>) {
        let mut options = self.options;
        let (mut commits, mut others) = (self.show_commits, self.show_others);
        ui.horizontal_top(|ui| {
            let left = (ui.available_width() * 0.4).round();
            ui.allocate_ui_with_layout(vec2(left, 96.0), Layout::top_down(Align::Min), |ui| {
                ui.add(egui::Label::new(tr(HELP)).wrap());
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.checkbox(&mut commits, tr("Show commits and annotated tags"))
                        .on_hover_text(tr("To recover unreachable commits or annotated tags"));
                    ui.checkbox(&mut others, tr("Show blobs and trees"))
                        .on_hover_text(tr(
                            "To recover contents of files once staged but mistakenly deleted",
                        ));
                });
                ui.checkbox(
                    &mut options.no_reflogs,
                    tr(
                        "Do not consider commits that are referenced only by an entry in a \n\
                         reflog to be reachable.",
                    ),
                );
                ui.checkbox(
                    &mut options.unreachable,
                    tr(
                        "Print out objects that exist but that aren't readable from any of the \
                        reference \nnodes.\n",
                    )
                    .trim_end(),
                );
                ui.checkbox(
                    &mut options.full,
                    tr(
                        "Check not just objects in GIT_OBJECT_DIRECTORY ($GIT_DIR/objects), \n\
                        but also the ones found in alternate object pools.\n",
                    )
                    .trim_end(),
                );
            });
        });
        // As GE: at least one of the two stays on.
        if (commits, others) != (self.show_commits, self.show_others) {
            if !commits && !others {
                commits = !self.show_commits;
                others = !self.show_others;
            }
            (self.show_commits, self.show_others) = (commits, others);
            self.filter();
        }
        if options != self.options {
            self.options = options;
            *request = Some(LostRequest::Reload(options));
        }
    }

    /// The header row and the objects. Returns whether one was double clicked.
    fn list(&mut self, ui: &mut Ui, height: f32, request: &mut Option<LostRequest>) -> bool {
        let p = palette();
        let width = ui.available_width();
        let border = Stroke::new(1.0, p.control_border);
        let (header, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT + 2.0), Sense::hover());
        ui.painter().rect_filled(header, 0.0, p.panel_bg);
        ui.painter()
            .hline(header.x_range(), header.bottom(), border);
        self.header_row(ui, header);

        let size = vec2(width, height - header.height());
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, 0.0, p.window_bg);
        let id = ui.make_persistent_id("lost_list");
        ui.interact(rect, id, Sense::focusable_noninteractive());
        let focused = ui.memory(|m| m.has_focus(id));
        if focused {
            self.keys(ui, id, request);
        }
        let mut double = false;
        let mut clicked = None;
        let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
        inner.spacing_mut().item_spacing.y = 0.0;
        let mut area = ScrollArea::vertical()
            .id_salt("lost_rows")
            .max_height(rect.height())
            .auto_shrink([false, false]);
        if let Some(row) = self.reveal.take() {
            let target = row as f32 * ROW_HEIGHT - rect.height() / 2.0;
            area = area.vertical_scroll_offset(target.max(0.0));
        }
        let total = self.visible.len();
        widgets::scroll_area_rows(&mut inner, area, ROW_HEIGHT, total, |ui, range| {
            for row in range {
                let Some(&index) = self.visible.get(row) else {
                    continue;
                };
                let object = self.objects[index].clone();
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                let text = Rect::from_min_max(pos2(line.left() + CHECK, line.top()), line.max);
                let response = ui.interact(text, id.with(("row", object.id)), Sense::CLICK);
                let selected = self.current == Some(object.id);
                let short = object.id.short(8);
                let kind = self.kind_text(&object);
                let name = format!("{kind} {short} {}", object.subject);
                response.widget_info(|| {
                    WidgetInfo::selected(Role::ListItem, true, selected, name.clone())
                });
                let mut color = p.text;
                if selected {
                    let fill = if focused {
                        color = p.grid_row_selected_text;
                        p.grid_row_selected
                    } else {
                        p.tree_selection_inactive_bg
                    };
                    ui.painter().rect_filled(line, 0.0, fill);
                }
                let mut checked = self.checked.contains(&object.id);
                let check = Rect::from_min_size(line.min, vec2(CHECK, ROW_HEIGHT));
                let mut ui_check = ui.new_child(UiBuilder::new().max_rect(check));
                let tick = ui_check.add(egui::Checkbox::without_text(&mut checked));
                tick.widget_info(|| {
                    let label = trf("Select {0}", &[&short]);
                    WidgetInfo::selected(Role::CheckBox, true, checked, label)
                });
                if tick.changed() {
                    if checked {
                        self.checked.insert(object.id);
                    } else {
                        self.checked.remove(&object.id);
                    }
                }
                let date = object
                    .date
                    .map(|d| fmt::full_date(d).chars().take(16).collect::<String>())
                    .unwrap_or_default();
                let parent = object.parent.map(|p| p.short(8)).unwrap_or_default();
                let cells = [
                    &date,
                    &kind,
                    &object.subject,
                    &object.author,
                    &short,
                    &parent,
                ];
                for ((_, cell), value) in columns(line).iter().zip(cells) {
                    ui.painter()
                        .with_clip_rect(cell.intersect(ui.clip_rect()))
                        .text(
                            pos2(cell.left() + 4.0, cell.center().y),
                            Align2::LEFT_CENTER,
                            value,
                            FontId::proportional(metrics::UI_FONT_SIZE),
                            color,
                        );
                }
                if response.clicked() || response.secondary_clicked() {
                    clicked = Some(object.id);
                }
                double |= response.double_clicked();
                context_menu(&response, |ui| self.menu(ui, &object, request));
            }
        });
        ui.painter()
            .rect_stroke(rect, 0.0, border, egui::StrokeKind::Inside);
        if let Some(object) = clicked {
            self.current = Some(object);
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }
        double
    }

    fn header_row(&mut self, ui: &mut Ui, header: Rect) {
        let all = self.visible.len();
        let checked = self
            .visible
            .iter()
            .filter(|&&i| self.checked.contains(&self.objects[i].id))
            .count();
        let mut on = all > 0 && checked == all;
        let check = Rect::from_min_size(header.min, vec2(CHECK, header.height()));
        let mut ui_check = ui.new_child(UiBuilder::new().max_rect(check));
        let tick = ui_check
            .add(egui::Checkbox::without_text(&mut on).indeterminate(checked > 0 && checked < all));
        tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, tr("Select all")));
        if tick.changed() {
            for &i in &self.visible {
                if on {
                    self.checked.insert(self.objects[i].id);
                } else {
                    self.checked.remove(&self.objects[i].id);
                }
            }
        }
        let names = [
            tr("Date"),
            tr("Type"),
            tr("Subject"),
            tr("Author"),
            tr("Hash"),
            tr("Parent(s)"),
        ];
        let mut sort = None;
        for ((column, cell), name) in columns(header).iter().zip(names) {
            let response = ui.interact(
                *cell,
                ui.make_persistent_id(("lost_column", *column as u8)),
                Sense::click(),
            );
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            let mut text = name.to_owned();
            if self.sort.0 == *column {
                text.push_str(if self.sort.1 {
                    " \u{25b2}"
                } else {
                    " \u{25bc}"
                });
            }
            ui.painter().with_clip_rect(*cell).text(
                pos2(cell.left() + 4.0, cell.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::new(metrics::UI_FONT_SIZE, gitext_ui::fonts::bold_family()),
                palette().text,
            );
            if response.clicked() {
                sort = Some(*column);
            }
        }
        if let Some(column) = sort {
            let ascending = self.sort.0 != column || !self.sort.1;
            self.sort = (column, ascending);
            self.filter();
        }
    }

    fn keys(&mut self, ui: &mut Ui, id: egui::Id, request: &mut Option<LostRequest>) {
        ui.memory_mut(|m| {
            let filter = egui::EventFilter {
                vertical_arrows: true,
                ..Default::default()
            };
            m.set_focus_lock_filter(id, filter);
        });
        let at = self.current.and_then(|id| self.row_of(id));
        let last = self.visible.len().saturating_sub(1);
        let target = ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                Some(at.map_or(0, |at| at.saturating_sub(1)))
            } else if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                Some(at.map_or(0, |at| (at + 1).min(last)))
            } else if i.consume_key(Modifiers::NONE, Key::Home) {
                Some(0)
            } else if i.consume_key(Modifiers::NONE, Key::End) {
                Some(last)
            } else {
                None
            }
        });
        if let Some(row) = target
            && let Some(&index) = self.visible.get(row)
        {
            self.current = Some(self.objects[index].id);
            self.reveal = Some(row);
        }
        let Some(object) = self.current.and_then(|id| self.object(id)).cloned() else {
            return;
        };
        let commit = object.kind == LostKind::Commit && object.state != LostState::Missing;
        ui.input_mut(|i| {
            if commit && i.consume_key(Modifiers::COMMAND, Key::T) {
                *request = Some(LostRequest::CreateTag(object.id));
            }
            if commit && i.consume_key(Modifiers::COMMAND, Key::B) {
                *request = Some(LostRequest::CreateBranch(object.id));
            }
        });
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space))
            && !self.checked.remove(&object.id)
        {
            self.checked.insert(object.id);
        }
        if object.kind == LostKind::Blob
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S))
        {
            self.save_as(object.id);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            self.view();
        }
    }

    fn menu(&mut self, ui: &mut Ui, object: &LostObject, request: &mut Option<LostRequest>) {
        let there = object.state != LostState::Missing;
        let commit = object.kind == LostKind::Commit && there;
        if menu_item(
            ui,
            Some(Icon::ViewFile),
            tr_in("FormVerify", "View"),
            None,
            there,
        )
        .clicked()
        {
            self.current = Some(object.id);
            self.view();
        }
        let tag = Some(Icon::TagCreate);
        if menu_item(ui, tag, tr("Create tag"), Some("Ctrl+T"), commit).clicked() {
            *request = Some(LostRequest::CreateTag(object.id));
        }
        let branch = Some(Icon::BranchCreate);
        if menu_item(ui, branch, tr("Create branch"), Some("Ctrl+B"), commit).clicked() {
            *request = Some(LostRequest::CreateBranch(object.id));
        }
        menu_separator(ui);
        if menu_item(ui, None, tr("Copy object hash"), None, true).clicked() {
            ui.ctx().copy_text(object.id.to_hex());
        }
        let parent = object.parent.filter(|_| object.kind == LostKind::Commit);
        if menu_item(ui, None, tr("Copy parent hash"), None, parent.is_some()).clicked()
            && let Some(parent) = parent
        {
            ui.ctx().copy_text(parent.to_hex());
        }
        let blob = object.kind == LostKind::Blob && there;
        if menu_item(ui, None, tr("Save as..."), Some("Ctrl+S"), blob).clicked() {
            self.current = Some(object.id);
            self.save_as(object.id);
        }
    }

    /// Ask for the path to save the blob `id` to.
    fn save_as(&mut self, id: ObjectId) {
        let name = self
            .content
            .as_ref()
            .filter(|c| c.id == id)
            .and_then(|c| c.file_name.clone())
            .unwrap_or_else(|| {
                let content = lost_object_content(&self.runner, id, LostKind::Blob);
                lost_file_name(id, &content.unwrap_or_default())
            });
        let path = self.save_folder.join(name).display().to_string();
        self.ask = Some(Ask::SaveAs(id, path));
    }

    fn write_blob(&mut self, id: ObjectId, path: &std::path::Path) {
        if let Err(e) = save_blob(&self.runner, id, path) {
            self.say(tr(TITLE), trf("Cannot save the file.\n\n{0}", &[&e]));
        }
    }

    /// The quick view of the current object.
    fn view(&mut self) {
        let Some(object) = self.current.and_then(|id| self.object(id)) else {
            return;
        };
        if object.state == LostState::Missing {
            return;
        }
        let (id, kind) = (object.id, object.kind);
        let title = format!("{} {}", self.kind_text(object), id.short(8));
        let text = match self.content.as_ref().filter(|c| c.id == id) {
            Some(content) => content.text.clone(),
            None => {
                let read = lost_object_content(&self.runner, id, kind).map_err(|e| e.to_string());
                shown(id, kind, read).text
            }
        };
        self.ask = Some(Ask::View(title, text));
    }

    fn viewer(&mut self, ui: &mut Ui, height: f32) {
        let text = match (&self.content, self.current) {
            (_, None) => "",
            (Some(content), Some(id)) if content.id == id => &content.text,
            _ => tr("Loading\u{2026}"),
        };
        read_only(ui, "lost_content", tr("Object content"), text, height);
    }

    fn buttons(&mut self, ui: &mut Ui, request: &mut Option<LostRequest>) {
        let width = ((ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0).max(0.0);
        let size = vec2(width.min(250.0), metrics::DIALOG_BUTTON_HEIGHT);
        let button =
            |ui: &mut Ui, text: &str| ui.add(egui::Button::new(text).min_size(size)).clicked();
        ui.horizontal(|ui| {
            if button(ui, tr("Remove all dangling objects")) {
                self.ask = Some(Ask::Prune);
            }
            if button(ui, tr("Recover selected objects")) {
                let chosen: Vec<LostObject> = self
                    .visible
                    .iter()
                    .map(|&i| &self.objects[i])
                    .filter(|o| o.state != LostState::Missing && self.checked.contains(&o.id))
                    .cloned()
                    .collect();
                if chosen.is_empty() {
                    let text = tr("Select objects to restore.").to_owned();
                    self.say(tr("Restore lost objects"), text);
                } else {
                    *request = Some(LostRequest::Recover(chosen));
                }
            }
            if button(ui, tr("Save objects to .git/lost-found")) {
                *request = Some(LostRequest::SaveObjects);
            }
        });
        ui.horizontal(|ui| {
            if button(ui, tr("Delete all LOST_FOUND tags")) {
                self.ask = Some(Ask::DeleteTags);
            }
            let cancel = vec2(84.0, metrics::DIALOG_BUTTON_HEIGHT);
            ui.add_space((ui.available_width() - cancel.x).max(0.0));
            if ui
                .add(egui::Button::new(tr("Cancel")).min_size(cancel))
                .clicked()
            {
                *request = Some(LostRequest::Close);
            }
        });
    }

    fn questions(&mut self, ctx: &Context) -> Option<LostRequest> {
        let ask = self.ask.take()?;
        let yes_no = [(tr("Yes"), true), (tr("No"), true)];
        match ask {
            Ask::Prune => {
                let text = tr(
                    "Are you sure you want to delete all dangling objects?\n\nThis cannot \
                            be undone.",
                );
                match dialogs::choose(ctx, tr("Remove"), text, Icon::Warning, None, &yes_no, 1) {
                    None => self.ask = Some(Ask::Prune),
                    Some(Some(0)) => return Some(LostRequest::Prune),
                    Some(_) => {}
                }
            }
            Ask::DeleteTags => {
                let text =
                    tr("Delete all LOST_FOUND tags?\n\nWhat only they refer to is lost again.");
                let title = tr("Delete tags");
                match dialogs::choose(ctx, title, text, Icon::Warning, None, &yes_no, 1) {
                    None => self.ask = Some(Ask::DeleteTags),
                    Some(Some(0)) => return Some(LostRequest::DeleteTags),
                    Some(_) => {}
                }
            }
            Ask::Message {
                title,
                text,
                icon,
                closes,
            } => {
                if !dialogs::message(ctx, title, &text, icon) {
                    self.ask = Some(Ask::Message {
                        title,
                        text,
                        icon,
                        closes,
                    });
                } else if closes {
                    return Some(LostRequest::Close);
                }
            }
            Ask::SaveAs(id, mut path) => {
                let mut save = false;
                let ((), close) =
                    dialogs::dialog(ctx, "lost_save_as", tr("Save as"), 520.0, |ui| {
                        let label = ui.label(tr("Save the file as:"));
                        let field = ui
                            .add_sized(
                                vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT),
                                widgets::text_box(&mut path),
                            )
                            .labelled_by(label.id);
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        let enabled = !path.trim().is_empty();
                        let button = default_button_response(ui, None, tr("Save"), 100.0, enabled);
                        save = button.clicked() || (enter && enabled);
                    });
                if save {
                    let target = self.runner.cwd().join(&path);
                    if target.symlink_metadata().is_ok() {
                        self.ask = Some(Ask::Overwrite(id, target));
                    } else {
                        self.write_blob(id, &target);
                    }
                } else if !close {
                    self.ask = Some(Ask::SaveAs(id, path));
                }
            }
            Ask::Overwrite(id, path) => {
                let text = trf("{0} exists. Overwrite it?", &[&path.display()]);
                match dialogs::choose(ctx, tr("Save as"), &text, Icon::Warning, None, &yes_no, 1) {
                    None => self.ask = Some(Ask::Overwrite(id, path)),
                    Some(Some(0)) => self.write_blob(id, &path),
                    Some(_) => {}
                }
            }
            Ask::View(title, text) => {
                let screen = ctx.content_rect();
                let width = (screen.width() - 80.0).min(900.0);
                let height = (screen.height() - 140.0).max(160.0);
                let ((), close) = dialogs::dialog(ctx, "lost_view", &title, width, |ui| {
                    read_only(ui, "lost_view_text", tr("Quick view"), &text, height);
                });
                if !close {
                    self.ask = Some(Ask::View(title, text));
                }
            }
        }
        if self.ask.is_none() {
            ctx.request_repaint();
        }
        None
    }
}

/// The cells of the columns within a row.
fn columns(row: Rect) -> [(Column, Rect); 6] {
    let subject = (row.width() - CHECK - DATE - TYPE - AUTHOR - 2.0 * HASH).max(60.0);
    let mut left = row.left() + CHECK;
    [
        (Column::Date, DATE),
        (Column::Type, TYPE),
        (Column::Subject, subject),
        (Column::Author, AUTHOR),
        (Column::Hash, HASH),
        (Column::Parent, HASH),
    ]
    .map(|(column, width)| {
        let cell = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
        left += width;
        (column, cell.intersect(row))
    })
}

/// A box of text that can be selected and copied, not changed.
fn read_only(ui: &mut Ui, id: &str, name: &str, mut text: &str, height: f32) {
    let area = ScrollArea::both()
        .id_salt(id)
        .max_height(height)
        .auto_shrink([false, false]);
    egui::Frame::NONE
        .fill(palette().window_bg)
        .stroke(Stroke::new(1.0, palette().control_border))
        .show(ui, |ui| {
            widgets::scroll_area(ui, area, |ui| {
                let field = TextEdit::multiline(&mut text)
                    .code_editor()
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                ui.add(field).accessible_name(name);
            });
        });
}

/// What the viewer shows of what was read.
fn shown(id: ObjectId, kind: LostKind, read: Result<Vec<u8>, String>) -> Content {
    let (text, file_name) = match read {
        Err(e) => (
            trf(
                "Object could not be read. It may be corrupted or no longer available.\n\n{0}",
                &[&e],
            ),
            None,
        ),
        Ok(bytes) => {
            let file_name = (kind == LostKind::Blob).then(|| lost_file_name(id, &bytes));
            let text = if kind == LostKind::Blob && is_binary(&bytes) {
                trf("Binary file, {0} bytes.", &[&bytes.len()])
            } else {
                let cut = bytes.len().min(SHOWN_BYTES);
                let mut text = String::from_utf8_lossy(&bytes[..cut]).into_owned();
                if cut < bytes.len() {
                    text.push_str(tr("\n\u{2026} (cut off)"));
                }
                text
            };
            (text, file_name)
        }
    };
    Content {
        id,
        text,
        file_name,
    }
}
