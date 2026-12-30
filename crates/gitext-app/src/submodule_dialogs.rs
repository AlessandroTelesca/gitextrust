//! The windows of the submodule actions: "Submodules" (GE's `FormSubmodules`), "Add submodule"
//! (`FormAddSubmodule`) and "Submodule conflict" (`FormMergeSubmodule`, which the conflicts
//! dialog opens).

use gitext_i18n::{tr, tr_in, trf};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use egui::{Align, Context, Layout, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2};
use gitext_git::{
    AddSubmodule, ConflictedFile, GitRunner, ObjectId, Side, SideLabels, Submodule,
    SubmoduleStatus, clone_directory_name, list_submodules, redact_passwords, stage_paths,
    submodule_branches_containing, submodule_head,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::branch_dialogs::{combo_box, combo_box_with_arrow, error_slot, group, labeled};
use crate::branch_ops::{self, BranchCommand, BranchOps};
use crate::config::{ClonePrefs, ConfigDir, Prefs, strip_password};
use crate::dialogs::{self, FolderBrowser, Picked};
use crate::ops::Target;
use crate::stash_ops::error_text;
use crate::submodule_ops::{launch, missing};

/// `FormSubmodules.axaml`: 782 wide, the list 222 (wider here, for the status column).
const WIDTH: f32 = 782.0;
const LIST_WIDTH: f32 = 300.0;
const LIST_HEIGHT: f32 = 230.0;
const ROW_HEIGHT: f32 = 20.0;
const STATUS_WIDTH: f32 = 110.0;
const CAPTION: f32 = 90.0;
const ADD_WIDTH: f32 = 520.0;
const MERGE_WIDTH: f32 = 520.0;
const BROWSE_WIDTH: f32 = 84.0;

/// What the "Submodules" window asks its owner for.
pub(crate) enum ManageRequest {
    Close,
    Add(AddSubmodule),
    Update(PathBuf),
    Synchronize(PathBuf),
    Remove(PathBuf),
    /// "Pull" of the submodule.
    Pull(PathBuf),
    /// The branches of this source, for "Add submodule".
    Branches(String),
}

type List = Result<Vec<Submodule>, String>;

pub(crate) struct ManageWindow {
    list: Option<List>,
    rx: Option<Receiver<List>>,
    selected: Option<PathBuf>,
    /// The URLs cloned before, for "Add submodule".
    sources: Vec<String>,
    add: Option<Box<AddDialog>>,
    /// "Remove" waits for a yes.
    remove: Option<PathBuf>,
}

/// GE's "Not initialized", "Modified" and "Up-to-date".
fn status_name(status: SubmoduleStatus) -> &'static str {
    match status {
        SubmoduleStatus::Conflicted => tr("Conflicted"),
        SubmoduleStatus::NotInitialised => tr("Not initialized"),
        SubmoduleStatus::NewCommits | SubmoduleStatus::Modified => tr("Modified"),
        SubmoduleStatus::UpToDate => tr("Up-to-date"),
    }
}

fn status_text(submodule: &Submodule) -> String {
    let mut what = Vec::new();
    if submodule.new_commits {
        what.push(tr("another commit is checked out"));
    }
    if submodule.modified {
        what.push(tr("changed files"));
    }
    if submodule.untracked {
        what.push(tr("untracked files"));
    }
    let name = status_name(submodule.status);
    if what.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({})", what.join(", "))
    }
}

/// A row of a two column table: `left` and, in the last `STATUS_WIDTH`, `right`.
fn columns(ui: &Ui, rect: egui::Rect, left: &str, right: &str) {
    let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
    let color = palette().text;
    let split = rect.right() - STATUS_WIDTH;
    let clip = egui::Rect::from_min_max(rect.min, pos2(split - 4.0, rect.bottom()));
    ui.painter()
        .with_clip_rect(clip.intersect(ui.clip_rect()))
        .text(
            rect.left_center() + vec2(4.0, 0.0),
            egui::Align2::LEFT_CENTER,
            left,
            font.clone(),
            color,
        );
    ui.painter().text(
        pos2(split + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        right,
        font,
        color,
    );
}

impl ManageWindow {
    pub(crate) fn new(target: &Target, config_dir: Option<&ConfigDir>) -> Self {
        let sources = config_dir.map_or_else(Vec::new, |dir| ClonePrefs::load(dir).sources);
        let mut window = Self {
            list: None,
            rx: None,
            selected: None,
            sources,
            add: None,
            remove: None,
        };
        window.read(target);
        window
    }

    /// Read the list again.
    pub(crate) fn read(&mut self, target: &Target) {
        let (tx, rx) = mpsc::channel();
        let spawned = target.spawn(tx, |runner| list_submodules(runner).map_err(error_text));
        match spawned {
            Ok(()) => self.rx = Some(rx),
            Err(e) => self.list = Some(Err(e)),
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        let list = match rx.try_recv() {
            Ok(list) => list,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(tr("Reading the submodules failed.").to_owned()),
        };
        self.rx = None;
        let kept = self.selected.take().filter(|path| {
            list.as_ref()
                .is_ok_and(|l| l.iter().any(|s| &s.path == path))
        });
        self.selected = kept.or_else(|| Some(list.as_ref().ok()?.first()?.path.clone()));
        self.list = Some(list);
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.rx.is_some()
    }

    /// The submodule was added: its dialog is done.
    pub(crate) fn added(&mut self) {
        self.add = None;
    }

    pub(crate) fn set_branches(&mut self, source: String, branches: Vec<String>) {
        if let Some(add) = &mut self.add {
            add.loading = false;
            add.branches = branches;
            add.branches_of = Some(source);
        }
    }

    /// `covered`: a window of the owner lies over this one. `busy`: git runs.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        covered: bool,
        busy: bool,
        hold: &mut bool,
    ) -> Option<ManageRequest> {
        let under = covered || self.add.is_some() || self.remove.is_some();
        let mut request = None;
        let ((), close) = dialogs::dialog(
            ctx,
            "submodules_dialog",
            tr("Submodules"),
            WIDTH.min(ctx.content_rect().width() - 30.0),
            |ui| {
                if under || busy {
                    ui.disable();
                }
                self.layout(ui, &mut request);
            },
        );
        if close && !under && !busy {
            request = Some(ManageRequest::Close);
        }
        if covered {
            return request;
        }
        if let Some(add) = &mut self.add {
            match add.show(ctx, busy) {
                Some(AddAnswer::Close) => self.add = None,
                Some(AddAnswer::Add(options)) => request = Some(ManageRequest::Add(options)),
                Some(AddAnswer::Branches(source)) => {
                    request = Some(ManageRequest::Branches(source));
                }
                None => {}
            }
            // New in this frame: the process window and its prompts wait for the next one.
            if let Some(add) = &mut self.add
                && !std::mem::replace(&mut add.drawn, true)
            {
                *hold = true;
            }
        } else if let Some(path) = self.remove.clone() {
            let text = trf(
                "Are you sure you want to remove the submodule '{0}'?\n\nIts directory and its \
                 repository stay on the disk. Commit the result.",
                &[&path.display()],
            );
            let answer = dialogs::choose(
                ctx,
                tr("Remove"),
                &text,
                Icon::Information,
                None,
                &[(tr("Yes"), true), (tr("No"), true)],
                1,
            );
            if let Some(answer) = answer {
                self.remove = None;
                if answer == Some(0) {
                    request = Some(ManageRequest::Remove(path));
                }
                ctx.request_repaint();
            }
        }
        request
    }

    fn layout(&mut self, ui: &mut Ui, request: &mut Option<ManageRequest>) {
        let mut add = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_WIDTH);
                self.table(ui);
                ui.add_space(4.0);
                let size = vec2(LIST_WIDTH, metrics::DIALOG_BUTTON_HEIGHT);
                add = ui
                    .add(egui::Button::new(tr("Add submodule")).min_size(size))
                    .clicked();
            });
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                self.details(ui, request);
            });
        });
        ui.add_space(10.0);
        let selected = self.selected.clone();
        let removing = self.remove.clone();
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            let button = |ui: &mut Ui, text: &str| {
                let button = egui::Button::new(text).min_size(size);
                ui.add_enabled(selected.is_some(), button).clicked()
            };
            if button(ui, tr("Synchronize"))
                && let Some(path) = selected.clone()
            {
                *request = Some(ManageRequest::Synchronize(path));
            }
            if button(ui, tr("Update"))
                && let Some(path) = selected.clone()
            {
                *request = Some(ManageRequest::Update(path));
            }
            if button(ui, tr("Remove")) {
                self.remove = selected.clone();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(tr("Close")).min_size(size))
                    .clicked()
                {
                    *request = Some(ManageRequest::Close);
                }
            });
        });
        if add {
            self.add = Some(Box::new(AddDialog::new(self.sources.clone())));
        }
        // What opens over this window is drawn in the next frame.
        if add || (selected.is_some() && self.remove != removing) {
            ui.ctx().request_repaint();
        }
    }

    fn table(&mut self, ui: &mut Ui) {
        let p = palette();
        egui::Frame::NONE
            .fill(p.input_bg)
            .stroke((1.0, p.control_border))
            .show(ui, |ui| {
                ui.set_width(LIST_WIDTH - 2.0);
                let width = ui.available_width();
                let (header, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
                ui.painter().rect_filled(header, 0.0, p.control_bg);
                columns(ui, header, tr("Name"), tr("Status"));
                let size = vec2(width, LIST_HEIGHT);
                ui.allocate_ui(size, |ui| {
                    ui.set_min_size(size);
                    widgets::scroll_area(ui, ScrollArea::vertical(), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.rows(ui);
                    });
                });
            });
    }

    fn rows(&mut self, ui: &mut Ui) {
        let list = match &self.list {
            None => {
                ui.label(tr("Reading…"));
                return;
            }
            Some(Err(e)) => {
                ui.add(egui::Label::new(dialogs::sentence(e.trim())).wrap());
                return;
            }
            Some(Ok(list)) => list,
        };
        if list.is_empty() {
            ui.label(tr("No submodules"));
        }
        for submodule in list {
            let selected = self.selected.as_ref() == Some(&submodule.path);
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
            let name = submodule.name.clone();
            response
                .widget_info(|| WidgetInfo::selected(Role::ListItem, true, selected, name.clone()));
            if selected {
                ui.painter()
                    .rect_filled(rect, 0.0, palette().tree_selection_bg);
            }
            columns(ui, rect, &submodule.name, status_name(submodule.status));
            if response.clicked() {
                self.selected = Some(submodule.path.clone());
                ui.ctx().request_repaint();
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, request: &mut Option<ManageRequest>) {
        let submodule = self.list.as_ref().and_then(|l| {
            let list = l.as_ref().ok()?;
            list.iter()
                .find(|s| Some(&s.path) == self.selected.as_ref())
        });
        group(ui, tr("Details"), |ui| {
            let field = |ui: &mut Ui, caption: &str, value: String| {
                labeled(ui, caption, CAPTION, |ui, label| {
                    ui.add(egui::Label::new(&value).truncate())
                        .labelled_by(label)
                        .on_hover_text(&value);
                });
            };
            let text = |f: &dyn Fn(&Submodule) -> Option<String>| {
                submodule.and_then(f).unwrap_or_default()
            };
            field(ui, tr("Name"), text(&|s| Some(s.name.clone())));
            field(ui, tr("Remote path"), text(&|s| s.url.clone()));
            field(
                ui,
                tr("Local path"),
                text(&|s| Some(s.path.display().to_string())),
            );
            field(
                ui,
                tr_in("FormSubmodules", "Commit"),
                text(&|s| s.commit.map(|c| c.to_hex())),
            );
            labeled(ui, tr("Branch"), CAPTION, |ui, label| {
                let value = text(&|s| s.describe.clone());
                let width = (ui.available_width() - 64.0 - ui.spacing().item_spacing.x).max(0.0);
                ui.allocate_ui_with_layout(
                    vec2(width, metrics::TEXT_BOX_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(width);
                        ui.add(egui::Label::new(&value).truncate())
                            .labelled_by(label);
                    },
                );
                let cloned = submodule.filter(|s| s.head.is_some());
                let button =
                    egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Pull), tr("Pull"));
                if ui.add_enabled(cloned.is_some(), button).clicked()
                    && let Some(submodule) = cloned
                {
                    *request = Some(ManageRequest::Pull(submodule.path.clone()));
                }
            });
            field(
                ui,
                tr("Status"),
                submodule.map(status_text).unwrap_or_default(),
            );
        });
    }
}

enum AddAnswer {
    Close,
    Add(AddSubmodule),
    Branches(String),
}

/// GE's `FormAddSubmodule`.
struct AddDialog {
    sources: Vec<String>,
    url: String,
    path: String,
    /// The user typed the local path: the URL no longer changes it.
    path_edited: bool,
    branch: String,
    branches: Vec<String>,
    /// The source `branches` are of.
    branches_of: Option<String>,
    loading: bool,
    force: bool,
    browsing: bool,
    folders: FolderBrowser,
    error: Option<String>,
    /// The URL has a password: a yes is needed.
    confirm: Option<AddSubmodule>,
    drawn: bool,
}

impl AddDialog {
    fn new(sources: Vec<String>) -> Self {
        Self {
            sources,
            url: String::new(),
            path: String::new(),
            path_edited: false,
            branch: String::new(),
            branches: Vec::new(),
            branches_of: None,
            loading: false,
            force: false,
            browsing: false,
            folders: FolderBrowser::default(),
            error: None,
            confirm: None,
            drawn: false,
        }
    }

    fn url_changed(&mut self) {
        if !self.path_edited {
            let name = clone_directory_name(strip_password(&self.url));
            self.path = name.to_string_lossy().into_owned();
        }
        if self.branches_of.as_ref().is_some_and(|s| *s != self.url) {
            if self.branches.contains(&self.branch) {
                self.branch.clear();
            }
            self.branches.clear();
            self.branches_of = None;
        }
    }

    fn options(&self) -> Result<AddSubmodule, String> {
        let (url, path) = (self.url.trim(), self.path.trim());
        if url.is_empty() || path.is_empty() {
            return Err(tr("A remote path and local path are required").to_owned());
        }
        let branch = self.branch.trim();
        Ok(AddSubmodule {
            url: url.into(),
            path: PathBuf::from(path),
            branch: (!branch.is_empty()).then(|| branch.to_owned()),
            force: self.force,
        })
    }

    fn show(&mut self, ctx: &Context, busy: bool) -> Option<AddAnswer> {
        let asking = self.confirm.is_some();
        let (answer, close) = dialogs::dialog(
            ctx,
            "add_submodule_dialog",
            tr("Add submodule"),
            ADD_WIDTH,
            |ui| {
                if asking || busy {
                    ui.disable();
                }
                self.layout(ui)
            },
        );
        if let Some(options) = &self.confirm {
            let answer = dialogs::choose(
                ctx,
                tr("Add submodule"),
                tr(
                    "The URL contains a password. git writes it into .gitmodules, which gets \
                 committed.\n\nAdd the submodule with it anyway?",
                ),
                Icon::Warning,
                None,
                &[(tr("Yes"), true), (tr("No"), true)],
                1,
            )?;
            ctx.request_repaint();
            let options = options.clone();
            self.confirm = None;
            return (answer == Some(0)).then_some(AddAnswer::Add(options));
        }
        if close && !busy {
            return Some(AddAnswer::Close);
        }
        answer
    }

    fn layout(&mut self, ui: &mut Ui) -> Option<AddAnswer> {
        let mut answer = None;
        labeled(ui, tr("Path to submodule"), 120.0, |ui, label| {
            let width =
                (ui.available_width() - BROWSE_WIDTH - ui.spacing().item_spacing.x).max(0.0);
            let field = combo_box(
                ui,
                &mut self.url,
                "add_submodule_url",
                tr("Sources"),
                label,
                width,
                &self.sources,
            );
            if field.changed() {
                self.url_changed();
            }
            let size = vec2(BROWSE_WIDTH, metrics::TEXT_BOX_HEIGHT);
            if ui
                .add(egui::Button::new(tr("Browse")).min_size(size))
                .clicked()
            {
                self.browsing = !self.browsing;
            }
        });
        if self.browsing {
            let start = if self.url.starts_with('/') {
                self.url.clone()
            } else {
                std::env::var("HOME").unwrap_or_else(|_| "/".to_owned())
            };
            let picked = self
                .folders
                .show(ui, &start, "add_submodule_folders", 140.0);
            match picked {
                Some(Picked::Folder(chosen)) => {
                    let trimmed = chosen.trim_end_matches('/');
                    self.url = if trimmed.is_empty() {
                        chosen
                    } else {
                        trimmed.to_owned()
                    };
                    self.url_changed();
                }
                Some(Picked::Close) => self.browsing = false,
                None => {}
            }
        }
        labeled(ui, tr("Local path"), 120.0, |ui, label| {
            let field = ui
                .add_sized(
                    vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(&mut self.path),
                )
                .labelled_by(label);
            if field.changed() {
                self.path_edited = !self.path.is_empty();
            }
        });
        labeled(ui, tr("Branch"), 120.0, |ui, label| {
            let width = (ui.available_width() - 70.0 - ui.spacing().item_spacing.x).max(0.0);
            let (_, arrow) = combo_box_with_arrow(
                ui,
                &mut self.branch,
                "add_submodule_branch",
                tr("Branches"),
                label,
                width,
                &self.branches,
            );
            if arrow.clicked()
                && !self.loading
                && self.branches_of.is_none()
                && !self.url.trim().is_empty()
            {
                self.loading = true;
                answer = Some(AddAnswer::Branches(self.url.clone()));
            }
            if self.loading {
                ui.spinner();
            }
        });
        ui.checkbox(&mut self.force, tr("Force"));
        error_slot(ui, self.error.as_deref());
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            if ui
                .add(egui::Button::new(tr("Cancel")).min_size(size))
                .clicked()
            {
                answer = Some(AddAnswer::Close);
            }
            if ui
                .add(egui::Button::new(tr("Add")).min_size(size))
                .clicked()
            {
                match self.options() {
                    Ok(options) => {
                        self.error = None;
                        let url = options.url.to_string_lossy();
                        if redact_passwords(&url) == url {
                            answer = Some(AddAnswer::Add(options));
                        } else {
                            self.confirm = Some(options);
                            ui.ctx().request_repaint();
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        });
        answer
    }
}

/// What the "Submodule conflict" window asks of the conflicts dialog after a frame.
#[derive(Default)]
pub(crate) struct MergeAnswer {
    /// It is closed.
    pub(crate) close: bool,
    /// The submodule was staged or its checkout changed: read the conflicts again.
    pub(crate) changed: bool,
    pub(crate) message: Option<(&'static str, String, Icon)>,
}

#[derive(Default)]
struct Read {
    current: Option<ObjectId>,
    /// The branches that contain both sides' commits.
    branches: Vec<String>,
}

enum MergeEvent {
    Read(Read),
    Staged(Result<(), String>),
}

/// GE's `FormMergeSubmodule`: a conflict in a submodule is solved by checking out in it what is
/// to be recorded, and staging that.
pub(crate) struct MergeSubmodule {
    target: Target,
    path: PathBuf,
    /// The commits of the base, ours and theirs, with their captions.
    sides: [(String, Option<ObjectId>); 3],
    events: (Sender<MergeEvent>, Receiver<MergeEvent>),
    read: Option<Read>,
    reading: bool,
    staging: bool,
    /// "Checkout Branch".
    checkout: BranchOps,
    /// The checkout changed something: stage once its windows are gone.
    checked_out: bool,
}

impl MergeSubmodule {
    pub(crate) fn new(target: Target, file: &ConflictedFile, labels: &SideLabels) -> Self {
        let side = |side: Side| (labels.label(side), side.stage(file).id);
        let mut dialog = Self {
            target,
            path: file.path.clone(),
            sides: [side(Side::Base), side(Side::Ours), side(Side::Theirs)],
            events: mpsc::channel(),
            read: None,
            reading: false,
            staging: false,
            checkout: BranchOps::new(None),
            checked_out: false,
        };
        dialog.refresh();
        dialog
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.reading || self.staging || self.checkout.is_busy()
    }

    /// Read the submodule's checkout again.
    fn refresh(&mut self) {
        let path = self.path.clone();
        let commits: Vec<ObjectId> = self.sides[1..].iter().filter_map(|s| s.1).collect();
        let job = move |runner: &GitRunner| {
            let current = submodule_head(runner, &path).ok().flatten();
            let branches = if commits.len() == 2 {
                submodule_branches_containing(runner, &path, &commits).unwrap_or_default()
            } else {
                Vec::new()
            };
            MergeEvent::Read(Read { current, branches })
        };
        self.reading = self.target.spawn(self.events.0.clone(), job).is_ok();
    }

    fn stage(&mut self, out: &mut MergeAnswer) {
        let path = self.path.clone();
        let spawned = self.target.spawn(self.events.0.clone(), move |runner| {
            MergeEvent::Staged(stage_paths(runner, &[path]).map_err(error_text))
        });
        match spawned {
            Ok(()) => self.staging = true,
            Err(e) => out.message = Some((tr("Submodule conflict"), e, Icon::Warning)),
        }
    }

    pub(crate) fn poll(&mut self) -> MergeAnswer {
        let mut out = MergeAnswer::default();
        while let Ok(event) = self.events.1.try_recv() {
            match event {
                MergeEvent::Read(read) => {
                    self.reading = false;
                    self.read = Some(read);
                }
                MergeEvent::Staged(result) => {
                    self.staging = false;
                    out.changed = true;
                    match result {
                        Ok(()) => out.close = true,
                        Err(e) => {
                            let title = tr("Submodule conflict");
                            out.message = Some((title, e, Icon::Warning));
                        }
                    }
                }
            }
        }
        let done = self.checkout.poll();
        self.after_checkout(done, &mut out);
        out
    }

    fn after_checkout(&mut self, done: branch_ops::Outcome, out: &mut MergeAnswer) {
        self.checked_out |= done.reload && done.message.is_none();
        if done.message.is_some() {
            out.message = done.message;
        }
        if let Some((title, text)) = done.resolve {
            out.message = Some((title, text, Icon::Warning));
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> MergeAnswer {
        let mut out = MergeAnswer::default();
        let work_tree = self.target.runner.cwd().join(&self.path);
        let cloned = missing(&work_tree).is_none();
        let under = self.checkout.is_active();
        let busy = self.staging;
        let (mut open, mut checkout, mut stage, mut refresh) = (false, false, false, false);
        let ((), close) = dialogs::dialog(
            ctx,
            "merge_submodule_dialog",
            tr("Submodule conflict"),
            MERGE_WIDTH,
            |ui| {
                if under || busy {
                    ui.disable();
                }
                ui.label(format!(
                    "{}: {}",
                    tr("There is a conflict on the submodule"),
                    self.path.display()
                ));
                ui.add_space(6.0);
                for (caption, id) in &self.sides {
                    let value = id.map_or_else(|| tr("deleted").to_owned(), |id| id.to_hex());
                    commit_row(ui, caption, &value);
                }
                ui.horizontal(|ui| {
                    let read = self.read.as_ref();
                    let current = read.and_then(|r| r.current);
                    let value = current.map_or_else(String::new, |id| id.to_hex());
                    commit_row(ui, tr("Current"), &value);
                    refresh = widgets::toolbar_button(ui, Icon::Refresh, tr("Refresh")).clicked();
                });
                if let Some(read) = &self.read
                    && !read.branches.is_empty()
                {
                    let text = trf(
                        "Branches with both commits: {0}",
                        &[&read.branches.join(", ")],
                    );
                    ui.add(egui::Label::new(text).wrap());
                }
                ui.add_space(8.0);
                ui.spacing_mut().interact_size.y = metrics::DIALOG_BUTTON_HEIGHT;
                ui.horizontal(|ui| {
                    let button = ui.add_enabled(cloned, egui::Button::new(tr("Open submodule")));
                    dialogs::default_focus(ui, &button, "merge_submodule_dialog");
                    open = button.clicked();
                    let both = cloned && self.sides[1..].iter().all(|s| s.1.is_some());
                    checkout = ui
                        .add_enabled(both, egui::Button::new(tr("Checkout Branch")))
                        .clicked();
                    stage = ui
                        .add_enabled(cloned, egui::Button::new(tr("Stage Current")))
                        .clicked();
                });
            },
        );
        if open && let Err(e) = launch(ctx, &work_tree) {
            out.message = Some((tr("Submodule conflict"), e, Icon::Warning));
        }
        if checkout {
            let runner = self.target.runner.in_dir(&work_tree);
            let command = BranchCommand::Checkout {
                branch: None,
                remote: false,
            };
            let done = self
                .checkout
                .run_on(runner, work_tree, self.target.wake.clone(), command);
            self.after_checkout(done, &mut out);
            ctx.request_repaint();
        }
        if stage {
            self.stage(&mut out);
        }
        if refresh {
            self.refresh();
        }
        if under {
            let done = self.checkout.show(ctx, None);
            self.after_checkout(done, &mut out);
        }
        if self.checked_out && !self.checkout.is_active() && !self.staging {
            self.checked_out = false;
            self.stage(&mut out);
        }
        out.close |= close && !under && !busy;
        out
    }
}

fn commit_row(ui: &mut Ui, caption: &str, value: &str) {
    let width = 110.0;
    labeled(ui, caption, width, |ui, label| {
        ui.add(egui::Label::new(egui::RichText::new(value).monospace()))
            .labelled_by(label);
    });
}
